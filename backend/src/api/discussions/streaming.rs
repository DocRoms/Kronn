// The big one: `make_agent_stream` is the SSE-producing handler core
// shared by `send_message` and `run_agent`. It reads the discussion
// state, optionally re-attaches an Isolated worktree, spawns the agent
// process via `runner::start_agent_with_config`, multiplexes its
// stdout into typed `AgentStreamEvent`s, enforces stall + global
// timeouts, intercepts terminal `KRONN:*` signals to break out of
// runaway agents, persists the assistant message, fires the batch
// progress hook, and wraps the SSE in an `sse_limits::bounded`
// envelope so dropped clients don't OOM the server.
//
// Also hosts the lower-level helpers (`run_agent_streaming`,
// `run_agent_collect`) that the `orchestrate` handler calls per round.

use std::convert::Infallible;
use std::time::Duration;

use axum::response::sse::{Event, Sse};
use chrono::Utc;
use futures::StreamExt;
use rusqlite::OptionalExtension;
use uuid::Uuid;

use crate::agents::runner::{self, AgentIo};
use crate::models::*;
use crate::AppState;

use super::orchestration::detect_agent_error_hint;
use super::{
    configured_agent_global_timeout, detect_terminal_signal, truncate_after_signal,
    AgentStreamEvent, SseStream, DEFAULT_STALL_TIMEOUT_MIN, MAX_AGENT_RESPONSE_BYTES,
    NON_STREAMING_STALL_TIMEOUT,
};
use crate::api::disc_helpers::{
    agent_alias, agent_handoff_budget_instruction, agent_handoff_target_is_allowed, auth_mode_for,
    estimate_extra_context_len, extract_agent_handoff_markers,
};
use crate::api::disc_prompts::build_agent_prompt;
use crate::api::lite_llm::agent_http_status;

type QuickPromptSnapshot = (
    std::collections::HashMap<String, String>,
    Vec<crate::core::execution_variables::VariableProvenance>,
);

fn load_quick_prompt_snapshot(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    workflow_run_id: Option<&str>,
    key: &[u8; 32],
) -> anyhow::Result<Option<QuickPromptSnapshot>> {
    let load = |kind, id| -> anyhow::Result<Option<QuickPromptSnapshot>> {
        let Some(values) = crate::db::execution_variable_snapshots::load_values(
            conn,
            kind,
            id,
            key,
            chrono::Utc::now(),
        )?
        else {
            return Ok(None);
        };
        let metadata = crate::db::execution_variable_snapshots::metadata(conn, kind, id)?
            .ok_or_else(|| anyhow::anyhow!("Quick Prompt variable snapshot metadata missing"))?;
        Ok(Some((values, metadata.provenance)))
    };

    for (kind, id) in [
        ("quick_prompt", Some(discussion_id)),
        ("quick_prompt_batch_item", Some(discussion_id)),
        ("quick_prompt_compare", workflow_run_id),
    ] {
        if let Some(id) = id {
            if let Some(snapshot) = load(kind, id)? {
                return Ok(Some(snapshot));
            }
        }
    }
    if let Some(batch_run_id) = workflow_run_id {
        let parent_id: Option<String> = conn
            .query_row(
                "SELECT parent_run_id FROM workflow_runs WHERE id=?1",
                [batch_run_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(parent_id) = parent_id {
            return load("workflow", &parent_id);
        }
    }
    Ok(None)
}

/// Build the native HTTP tool executor from durable discussion lineage.
///
/// The ordinary discussion path and the task-dispatch SSE path both end up in
/// `make_agent_stream_inner`. Resolving the worker scope here prevents those
/// entry points from drifting into different catalogues. A database error is
/// deliberately propagated: silently falling back to the broader principal
/// catalogue would give a worker tools and budgets it must not receive.
pub async fn native_http_tools_for_discussion(
    state: &AppState,
    discussion_id: &str,
    agent_type: &AgentType,
    source_message_id: Option<String>,
    source_dispatch_job_id: Option<String>,
    tool_free_judge: bool,
) -> anyhow::Result<Option<std::sync::Arc<dyn crate::agents::tools::ToolExecutor>>> {
    if tool_free_judge || !runner::is_http_chat_agent(agent_type) {
        return Ok(None);
    }

    let room = discussion_id.to_string();
    let (worker_execution, delivery_only) = state
        .db
        .with_read_conn(move |conn| {
            let exec = crate::db::orchestration::get_execution_for_sub_discussion(conn, &room)?;
            let checked = exec
                .as_ref()
                .map(|task| crate::db::worker_reviews::checked_head(conn, task))
                .transpose()?
                .flatten();
            Ok((exec, checked.is_some()))
        })
        .await?;
    let is_worker_room = worker_execution.is_some();
    tracing::info!(
        discussion_id,
        agent = ?agent_type,
        is_worker_room,
        "Resolved native HTTP tool scope from durable discussion lineage"
    );

    let disc_id = Some(discussion_id.to_string());
    let tools = if is_worker_room {
        crate::api::agent_tools::KronnToolExecutor::worker_tools(
            state.clone(),
            disc_id,
            agent_type.clone(),
            source_message_id,
            source_dispatch_job_id,
            worker_execution
                .filter(|_| !delivery_only)
                .and_then(|execution| execution.worker_scope),
            delivery_only,
        )
    } else {
        crate::api::agent_tools::KronnToolExecutor::arc_for_room(
            state.clone(),
            disc_id,
            agent_type.clone(),
            source_message_id,
            source_dispatch_job_id,
        )
        .await
    };
    Ok(Some(tools))
}

/// Resolve the opaque delivery capability for a CLI-backed `kind=agent`
/// worker. Ordinary discussion turns and exact joined-CLI workers return
/// `None`; a task dispatch must match the durable child room, provider and
/// trigger before any context reaches the spawned process.
async fn cli_task_worker_context(
    state: &AppState,
    discussion_id: &str,
    agent_type: &AgentType,
    dispatch_job_id: Option<&str>,
) -> anyhow::Result<Option<runner::TaskWorkerBridgeContext>> {
    if runner::is_http_chat_agent(agent_type) {
        return Ok(None);
    }
    task_worker_context(state, discussion_id, agent_type, dispatch_job_id).await
}

/// The worker launch a dispatch is, whatever its agent. KT-2118 — an HTTP
/// worker's is recorded too.
async fn task_worker_context(
    state: &AppState,
    discussion_id: &str,
    agent_type: &AgentType,
    dispatch_job_id: Option<&str>,
) -> anyhow::Result<Option<runner::TaskWorkerBridgeContext>> {
    // Whether THIS dispatch is a worker launch, never whether the room happens
    // to host one. The two were conflated, and the room answered for every turn
    // taken in it: open the child room of a delegated task, ask the worker a
    // follow-up question or mention a second agent to review its work, and the
    // message was stored and then refused — "Unable to verify the agent
    // execution scope". The room became write-only the moment the worker
    // launched, for good.
    //
    // A dispatch with no execution behind it is simply not a worker launch, so
    // it gets no delivery capability and runs as the ordinary turn it is. The
    // five exact-match checks below still apply to a dispatch that IS one.
    //
    // Nothing is lost by not failing loudly here: the execution and its
    // `dispatch_job_id` are committed in one transaction
    // (`db::orchestration::attach_execution_dispatch` inside the provisioning
    // `&tx`), so a genuine launch cannot be observed without its lineage. The
    // guard could only ever fire on a turn that was never a launch.
    let Some(dispatch_job_id) = dispatch_job_id else {
        return Ok(None);
    };
    let lineage = state
        .db
        .with_read_conn({
            let dispatch_job_id = dispatch_job_id.to_string();
            move |conn| {
                let execution =
                    crate::db::orchestration::get_execution_for_dispatch(conn, &dispatch_job_id)?;
                let dispatch = crate::db::agent_dispatch::get(conn, &dispatch_job_id)?;
                Ok(execution.zip(dispatch))
            }
        })
        .await?;
    let Some((execution, dispatch)) = lineage else {
        return Ok(None);
    };

    // KT-2118 — an HTTP worker is a `discussion_agent`, a CLI one an `agent`.
    let kind = match runner::is_http_chat_agent(agent_type) {
        true => MessageTargetKind::DiscussionAgent,
        false => MessageTargetKind::Agent,
    };
    anyhow::ensure!(
        execution.worker_target_kind == Some(kind),
        "task dispatch is not owned by a launched discussion agent"
    );
    anyhow::ensure!(
        execution.dispatch_job_id.as_deref() == Some(dispatch_job_id),
        "task dispatch is no longer the execution's current worker dispatch"
    );
    anyhow::ensure!(
        execution.sub_discussion_id.as_deref() == Some(discussion_id),
        "task dispatch child discussion does not match the spawned room"
    );
    anyhow::ensure!(
        dispatch.discussion_id == discussion_id,
        "task dispatch job does not belong to the spawned room"
    );
    let persisted_agent = execution
        .worker_agent_type
        .as_deref()
        .map(crate::db::orchestration::agent_type_from_db)
        .transpose()?;
    anyhow::ensure!(
        persisted_agent.as_ref() == Some(agent_type),
        "task dispatch provider does not match the spawned agent"
    );
    anyhow::ensure!(
        !dispatch.trigger_message_id.trim().is_empty(),
        "task dispatch has no trigger message"
    );

    Ok(Some(runner::TaskWorkerBridgeContext {
        execution_id: execution.id,
        discussion_id: discussion_id.to_string(),
        agent_type: crate::db::orchestration::agent_type_to_db(agent_type),
        dispatch_job_id: dispatch_job_id.to_string(),
        source_message_id: dispatch.trigger_message_id,
    }))
}

/// KT-2021 — a worker launch is recorded before its agent is spawned, under
/// this backend's instance. A failure to record never fails the launch.
async fn record_task_worker_launch(state: &AppState, worker: &runner::TaskWorkerBridgeContext) {
    let (dispatch, execution) = (worker.dispatch_job_id.clone(), worker.execution_id.clone());
    let agent_type = worker.agent_type.clone();
    let recorded = state
        .db
        .with_conn(move |conn| {
            crate::db::worker_processes::record_launch(
                conn,
                &dispatch,
                &execution,
                crate::core::dispatch_reaper::instance_id(),
                &agent_type,
            )
        })
        .await;
    if let Err(error) = recorded {
        tracing::warn!(
            dispatch_job_id = %worker.dispatch_job_id,
            "task worker launch not recorded: {error}"
        );
    }
}

/// KT-2021 — the process group of a worker's spawned agent, with the start
/// stamp of its leader: what a later stop compares before any signal.
async fn record_task_worker_agent(
    state: &AppState,
    worker: &runner::TaskWorkerBridgeContext,
    group: Option<u32>,
) {
    let Some(pid) = group else {
        return;
    };
    let stamp = tokio::task::spawn_blocking(move || crate::core::agent_orphans::start_stamp(pid))
        .await
        .ok()
        .flatten();
    let dispatch = worker.dispatch_job_id.clone();
    let recorded = state
        .db
        .with_conn(move |conn| {
            crate::db::worker_processes::set_agent(
                conn,
                &dispatch,
                i64::from(pid),
                stamp.as_deref(),
            )
        })
        .await;
    if let Err(error) = recorded {
        tracing::warn!(
            dispatch_job_id = %worker.dispatch_job_id,
            "task worker agent group not recorded: {error}"
        );
    }
}

/// The room's own native agent for an ordinary CLI turn, so it can be the
/// principal of `task_exec`. Derived from the running dispatch job only; a
/// worker launch, an HTTP agent or an unverifiable job gets nothing.
async fn cli_room_agent_context(
    state: &AppState,
    discussion_id: &str,
    agent_type: &AgentType,
    dispatch_job_id: Option<&str>,
) -> Option<runner::RoomAgentBridgeContext> {
    if runner::is_http_chat_agent(agent_type) {
        return None;
    }
    let dispatch_job_id = dispatch_job_id?.to_string();
    let lookup = state
        .db
        .with_read_conn({
            let dispatch_job_id = dispatch_job_id.clone();
            move |conn| {
                let execution =
                    crate::db::orchestration::get_execution_for_dispatch(conn, &dispatch_job_id)?;
                let dispatch = crate::db::agent_dispatch::get(conn, &dispatch_job_id)?;
                Ok((execution.is_some(), dispatch))
            }
        })
        .await;
    let (is_worker_dispatch, dispatch) = match lookup {
        Ok((is_worker, Some(dispatch))) => (is_worker, dispatch),
        Ok((_, None)) => return None,
        Err(error) => {
            tracing::warn!(discussion_id, "room agent context unavailable: {error}");
            return None;
        }
    };
    if is_worker_dispatch
        || dispatch.discussion_id != discussion_id
        || dispatch.trigger_message_id.trim().is_empty()
    {
        return None;
    }
    Some(runner::RoomAgentBridgeContext {
        discussion_id: discussion_id.to_string(),
        agent_type: crate::db::orchestration::agent_type_to_db(agent_type),
        dispatch_job_id,
        source_message_id: dispatch.trigger_message_id,
    })
}

#[cfg(all(test, feature = "full-tests"))]
mod native_http_tools_scope_tests {
    use super::{cli_task_worker_context, native_http_tools_for_discussion};
    use crate::agents::tools::ToolRunMode;
    use crate::db::agent_dispatch::NewAgentDispatchJob;
    use crate::models::{
        AgentType, LaunchSingleTaskInput, MessageTargetKind, OrchestrationActor, PlanningActorKind,
        TaskWorkerScope,
    };
    use crate::{AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
    use std::sync::Arc;
    use tokio::sync::RwLock;

    fn test_state() -> AppState {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let config = Arc::new(RwLock::new(crate::core::config::default_config()));
        AppState::new_defaults(config, db, DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    fn backend_actor() -> OrchestrationActor {
        OrchestrationActor {
            kind: PlanningActorKind::Backend,
            id: Some("streaming-scope-test".into()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        }
    }

    #[tokio::test]
    async fn task_dispatch_sse_uses_worker_tools_while_an_ordinary_room_stays_general() {
        let state = test_state();
        state
            .db
            .with_conn(|conn| {
                let now = "2026-08-24T00:00:00Z";
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at)
                     VALUES ('d-parent', 'Parent', ?1, ?1),
                            ('d-worker', 'Worker', ?1, ?1)",
                    [now],
                )?;
                conn.execute(
                    "INSERT INTO planning_tasks
                     (id, task_number, title, created_at, updated_at)
                     VALUES ('t-worker', 1, 'Worker task', ?1, ?1)",
                    [now],
                )?;
                let scope = TaskWorkerScope::PrelocalizedEdit {
                    path: "backend/src/lib.rs".into(),
                    start_line: 40,
                    end_line: 44,
                };
                let mut launch = LaunchSingleTaskInput::new("t-worker", "d-parent");
                launch.worker_scope = Some(scope);
                let execution =
                    crate::db::orchestration::launch_single_task(conn, &launch, &backend_actor())?
                        .execution;
                crate::db::orchestration::set_execution_sub_discussion(
                    conn,
                    &execution.id,
                    "d-worker",
                )?;
                Ok(())
            })
            .await
            .expect("seed execution lineage");

        let worker = native_http_tools_for_discussion(
            &state,
            "d-worker",
            &AgentType::Ollama,
            Some("worker-trigger".into()),
            Some("worker-dispatch".into()),
            false,
        )
        .await
        .expect("resolve worker scope")
        .expect("Ollama receives native tools");
        assert_eq!(worker.run_mode(), ToolRunMode::Worker);
        assert_eq!(
            worker.worker_scope(),
            Some(TaskWorkerScope::PrelocalizedEdit {
                path: "backend/src/lib.rs".into(),
                start_line: 40,
                end_line: 44,
            })
        );
        let worker_names = worker
            .catalogue()
            .into_iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect::<Vec<_>>();
        assert!(worker_names.iter().any(|name| name == "task_exec_deliver"));
        assert!(!worker_names.iter().any(|name| name == "task_list"));

        let principal = native_http_tools_for_discussion(
            &state,
            "d-parent",
            &AgentType::Ollama,
            Some("principal-trigger".into()),
            Some("principal-dispatch".into()),
            false,
        )
        .await
        .expect("resolve principal scope")
        .expect("Ollama receives native tools");
        assert_eq!(principal.run_mode(), ToolRunMode::General);
        assert!(principal.catalogue().iter().any(|tool| {
            tool["function"]["name"]
                .as_str()
                .is_some_and(|name| name == "task_list")
        }));
    }

    #[tokio::test]
    async fn cli_task_worker_context_is_derived_from_exact_dispatch_lineage() {
        let state = test_state();
        let execution_id = state
            .db
            .with_conn(|conn| {
                let now = "2026-08-24T00:00:00Z";
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at)
                     VALUES ('d-parent', 'Parent', ?1, ?1),
                            ('d-worker', 'Worker', ?1, ?1),
                            ('d-foreign', 'Foreign', ?1, ?1)",
                    [now],
                )?;
                conn.execute(
                    "INSERT INTO planning_tasks
                     (id, task_number, title, created_at, updated_at)
                     VALUES ('t-cli-worker', 2, 'CLI worker task', ?1, ?1)",
                    [now],
                )?;
                let mut input = LaunchSingleTaskInput::new("t-cli-worker", "d-parent");
                input.worker_target_kind = Some(MessageTargetKind::Agent);
                input.worker_agent_type = Some(crate::db::orchestration::agent_type_to_db(
                    &AgentType::Codex,
                ));
                let execution =
                    crate::db::orchestration::launch_single_task(conn, &input, &backend_actor())?
                        .execution;
                crate::db::orchestration::set_execution_sub_discussion(
                    conn,
                    &execution.id,
                    "d-worker",
                )?;
                crate::db::discussions::insert_message(
                    conn,
                    "d-worker",
                    &crate::models::DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: Default::default(),
                        model: None,
                        lint_report: None,
                        id: "trigger-a".into(),
                        role: crate::models::MessageRole::User,
                        channel: crate::models::MessageChannel::Main,
                        content: "bounded work".into(),
                        agent_type: None,
                        timestamp: chrono::Utc::now(),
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
                    },
                )?;
                crate::db::agent_dispatch::enqueue(
                    conn,
                    NewAgentDispatchJob {
                        id: "dispatch-a",
                        discussion_id: "d-worker",
                        trigger_message_id: "trigger-a",
                        trigger_sort_order: 1,
                        dedupe_key: "dispatch-a",
                        agent_override: Some(&AgentType::Codex),
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                crate::db::orchestration::attach_execution_dispatch(
                    conn,
                    &execution.id,
                    "dispatch-a",
                )?;
                Ok(execution.id)
            })
            .await
            .expect("seed exact CLI worker lineage");

        let context =
            cli_task_worker_context(&state, "d-worker", &AgentType::Codex, Some("dispatch-a"))
                .await
                .expect("resolve exact lineage")
                .expect("CLI task worker receives a delivery capability");
        assert_eq!(context.execution_id, execution_id);
        assert_eq!(context.discussion_id, "d-worker");
        assert_eq!(context.agent_type, "Codex");
        assert_eq!(context.dispatch_job_id, "dispatch-a");
        assert_eq!(context.source_message_id, "trigger-a");

        assert!(cli_task_worker_context(
            &state,
            "d-foreign",
            &AgentType::Codex,
            Some("dispatch-a"),
        )
        .await
        .is_err());
        assert!(cli_task_worker_context(
            &state,
            "d-worker",
            &AgentType::ClaudeCode,
            Some("dispatch-a"),
        )
        .await
        .is_err());
        assert!(cli_task_worker_context(
            &state,
            "d-worker",
            &AgentType::Ollama,
            Some("dispatch-a"),
        )
        .await
        .expect("HTTP providers do not use the CLI bridge")
        .is_none());
        // These two used to be errors, and that is what made the child room of
        // a delegated task write-only: the question asked was whether the ROOM
        // hosts a worker, so every later turn taken in it — a follow-up to the
        // worker, a second agent asked to review its work — was refused with
        // "Unable to verify the agent execution scope".
        //
        // A dispatch with no execution behind it is not a launch missing its
        // lineage; it is an ordinary turn. It gets no delivery capability and
        // runs as what it is. Nothing is weakened by this: the execution and
        // its `dispatch_job_id` are committed in one transaction
        // (`attach_execution_dispatch` inside the provisioning `&tx`), so a
        // genuine launch cannot be observed without its lineage, and the four
        // exact-match checks above — foreign room, wrong provider — still
        // refuse a dispatch that IS one and does not line up.
        assert!(cli_task_worker_context(
            &state,
            "d-worker",
            &AgentType::Codex,
            Some("unknown-dispatch"),
        )
        .await
        .expect("an unknown dispatch is an ordinary turn, not a broken launch")
        .is_none());
        assert!(
            cli_task_worker_context(&state, "d-worker", &AgentType::Codex, None)
                .await
                .expect("a turn with no dispatch id was never a worker launch")
                .is_none()
        );
    }

    /// KT-2021 — a CLI task worker's launch leaves a row for its dispatch under
    /// this backend's instance, completed with the agent's process group and
    /// start stamp once the agent is spawned.
    #[tokio::test]
    async fn a_task_worker_launch_records_its_dispatch_and_agent() {
        let state = test_state();
        let worker = crate::agents::runner::TaskWorkerBridgeContext {
            execution_id: "exec-recorded".into(),
            discussion_id: "d-worker".into(),
            agent_type: "Codex".into(),
            dispatch_job_id: "dispatch-recorded".into(),
            source_message_id: "trigger-a".into(),
        };
        let row = |state: &AppState| {
            let db = state.db.clone();
            async move {
                db.with_conn(|conn| crate::db::worker_processes::get(conn, "dispatch-recorded"))
                    .await
                    .expect("read the recorded launch")
            }
        };
        assert!(row(&state).await.is_none(), "nothing before the launch");

        super::record_task_worker_launch(&state, &worker).await;

        let launched = row(&state).await.expect("the launch is recorded");
        assert_eq!(launched.execution_id, "exec-recorded");
        assert_eq!(
            launched.instance_id,
            crate::core::dispatch_reaper::instance_id()
        );
        assert_eq!(launched.agent_pgid, None, "no agent before the spawn");
        assert_eq!(launched.stopped_at, None);

        // This test's own process stands in for the agent: it is only read.
        let own = std::process::id();
        super::record_task_worker_agent(&state, &worker, Some(own)).await;

        let spawned = row(&state).await.expect("the launch is recorded");
        assert_eq!(spawned.agent_pgid, Some(i64::from(own)));
        assert_eq!(
            spawned.agent_started_marker,
            crate::core::agent_orphans::start_stamp(own)
        );
        // A runtime that reports no process leaves the record as it is.
        super::record_task_worker_agent(&state, &worker, None).await;
        assert_eq!(row(&state).await, Some(spawned));
    }

    #[tokio::test]
    async fn unreadable_execution_lineage_returns_no_http_executor() {
        let state = test_state();
        state
            .db
            .with_conn(|conn| {
                // Corrupt only this disposable in-memory fixture so the real
                // lookup takes its database-error path rather than the valid
                // "ordinary room" (`Ok(false)`) path.
                conn.execute_batch("PRAGMA foreign_keys=OFF; DROP TABLE task_executions;")?;
                Ok(())
            })
            .await
            .expect("make execution lineage unreadable");

        let result = native_http_tools_for_discussion(
            &state,
            "d-unknown",
            &AgentType::Ollama,
            Some("trigger".into()),
            Some("dispatch".into()),
            false,
        )
        .await;
        assert!(
            result.is_err(),
            "an unreadable lineage must refuse the run, never return General tools"
        );
    }
}

// ── Decoder-loop detector (shared by make_agent_stream + run_agent_streaming) ──
//
// Guards against Claude Opus extended-thinking decoder loops (EW-7189:
// `</thinking>\n` × 6349 in one stream). When the same non-trivial text delta
// arrives `DECODER_LOOP_MAX_REPEATS` times in a row, the caller kills the
// agent. Whitespace / very-short deltas (". ", "\n") can repeat legitimately
// in formatted output, so they're ignored. `strip_thinking_leaks` in the
// parser normally catches the known leak, but the same mechanic could trigger
// on any repeating token — the detector stays kind-agnostic.
pub(super) const DECODER_LOOP_MAX_REPEATS: u32 = 50;
const DECODER_LOOP_MIN_LEN: usize = 3;

/// Stateful repeat detector. Caller owns `last`/`count` across the stream.
/// Returns `true` once the same non-trivial delta has repeated
/// `DECODER_LOOP_MAX_REPEATS` times — the caller then aborts the run.
/// Extracted (0.8.8) so both streaming loops share one implementation
/// instead of two byte-identical copies.
pub(super) fn is_decoder_loop(text: &str, last: &mut String, count: &mut u32) -> bool {
    if text.len() >= DECODER_LOOP_MIN_LEN && !text.trim().is_empty() {
        if text == *last {
            *count += 1;
            if *count >= DECODER_LOOP_MAX_REPEATS {
                return true;
            }
        } else {
            *last = text.to_string();
            *count = 1;
        }
    }
    false
}

/// How long the stall watchdog waits for stdout before killing the agent.
///
/// Streaming agents (Claude `--output-format stream-json`) emit a chunk every
/// few hundred ms, so a long silence genuinely means a hang → use the
/// configured stall. NON-streaming agents (`OutputMode::Text` — Codex `exec`
/// and friends) write their answer ONLY at the very end and are legitimately
/// silent on stdout for the whole run; applying the stall to them killed
/// slow-but-healthy runs and left an empty discussion (2026-06-23: every Codex
/// batch child died this way while the same workflow worked on Claude). For
/// those we apply the configured timeout with a 15-minute safety floor, while
/// the absolute 30-minute global deadline remains the final ceiling. Pure —
/// unit-tested.
pub(super) fn effective_stall_timeout(
    is_stream_json: bool,
    configured: std::time::Duration,
    non_streaming_floor: std::time::Duration,
) -> std::time::Duration {
    if is_stream_json {
        configured
    } else {
        configured.max(non_streaming_floor)
    }
}

/// Select the explicit wall-clock budget for this provider. Keeping the
/// choice pure prevents an Ollama-only multiplier from drifting back into the
/// runtime while Settings continues to display a different number.
fn effective_global_timeout(
    agent_type: &AgentType,
    hosted_minutes: u32,
    local_minutes: u32,
) -> Duration {
    configured_agent_global_timeout(if *agent_type == AgentType::Ollama {
        local_minutes
    } else {
        hosted_minutes
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AgentTimeoutReason {
    Stall(Duration),
    Global(Duration),
}

fn timeout_notice(reason: AgentTimeoutReason) -> String {
    let duration = match reason {
        AgentTimeoutReason::Stall(duration) | AgentTimeoutReason::Global(duration) => duration,
    };
    let minutes = duration.as_secs().div_ceil(60);
    match reason {
        AgentTimeoutReason::Stall(_) => format!(
            "⚠️ **Agent interrupted by Kronn after {minutes} min without output.** \
             Retry the turn, or increase **Settings › Agents and models › Agent inactivity timeout** \
             before retrying. Non-streaming agents keep a 15-minute safety floor."
        ),
        AgentTimeoutReason::Global(_) => format!(
            "⚠️ **Agent interrupted by Kronn after reaching the {minutes}-minute global execution limit.** \
             Retry the turn to resume from the durable discussion context."
        ),
    }
}

/// KT-932 — the notice for a run that the model's own watchdog ended
/// (`agents::idle_watchdog`), as opposed to the stall and global timeouts above,
/// which this consumer enforces itself. The runner writes that reason into the
/// run's stderr; without lifting it, a reply that stalled after some text would
/// end as a failure with no explanation, the partial text hiding the cause.
fn model_stall_notice(stderr: &[String]) -> Option<String> {
    stderr
        .iter()
        .map(|line| line.trim())
        .find(|line| crate::agents::idle_watchdog::is_stall_reason(line))
        .map(|reason| format!("⚠️ **Agent interrupted by Kronn.** {reason}"))
}

/// KT-2107 — which of Kronn's limits stopped the run, and the bound it applied.
/// The run's own watchdog states its bound in its stop line: inside a tool call
/// it is longer than `model_idle`, which is only the fallback.
fn kronn_stop_of(
    reason: Option<&AgentTimeoutReason>,
    stderr: &[String],
    model_idle: Duration,
) -> Option<(crate::api::worker_time_limit::StopKind, Duration)> {
    use crate::api::worker_time_limit::StopKind;
    match reason {
        Some(AgentTimeoutReason::Global(limit)) => Some((StopKind::TimeLimit, *limit)),
        Some(AgentTimeoutReason::Stall(limit)) => Some((StopKind::Inactivity, *limit)),
        None => {
            let line = stderr
                .iter()
                .map(|line| line.trim())
                .find(|line| crate::agents::idle_watchdog::is_stall_reason(line))?;
            let limit = crate::agents::idle_watchdog::stall_limit(line).unwrap_or(model_idle);
            Some((StopKind::Inactivity, limit))
        }
    }
}

/// The text-silence bound the stream consumer applies, or `None` when the run's
/// own activity watchdog owns inactivity (the global deadline still holds).
fn consumer_text_stall(activity_watched: bool, stall: Duration) -> Option<Duration> {
    (!activity_watched).then_some(stall)
}

/// A native ACP prompt that never sent anything: said in the user's language,
/// naming the agent and the delay, instead of the generic stall reason.
fn silent_native_prompt_notice(
    agent_type: &AgentType,
    stderr: &[String],
    response: &str,
    limit: Duration,
    language: &str,
) -> Option<String> {
    let native =
        crate::acp::resolve_acp_route(agent_type) == crate::acp::AcpProductionRoute::NativeAcp;
    let silent = stderr.iter().any(|line| {
        crate::agents::idle_watchdog::is_stall_reason(line.trim())
            && line.contains(crate::agents::idle_watchdog::NO_FIRST_TOKEN)
    });
    (native && silent && response.trim().is_empty()).then(|| {
        format!(
            "⚠️ {}",
            crate::agents::acp_start::silent_prompt_message(agent_type, limit, language)
        )
    })
}

/// Whether a finished child run counts as a SUCCESS for batch accounting.
///
/// A clean process exit with an EMPTY assistant reply is NOT a success — the
/// child produced nothing usable. Counting it as completed is how a batch
/// workflow reported a green "Success" while all its discussions were empty
/// (2026-06-23: Codex children exited 0 but silent → 16 empty discs counted as
/// "16 completed"). Require BOTH a clean exit AND a non-blank response. Pure —
/// unit-tested. Applies uniformly to every agent (an empty Claude reply isn't
/// a successful child either), so it doesn't single out one CLI.
pub(super) fn child_run_counts_as_success(exit_success: bool, response: &str) -> bool {
    exit_success && !response.trim().is_empty()
}

/// Hard byte-cap on a persisted agent message, applied at the persistence
/// boundary so EVERY path is bounded.
///
/// The streaming loop caps stdout at `MAX_AGENT_RESPONSE_BYTES`, but the
/// error/kill path REPLACES the response with the full captured stderr, which
/// is NOT capped — a killed verbose agent (Codex exec, silent-until-end) left a
/// 2.4 MB message that froze then crashed the browser tab on open (2026-06-23).
/// Char-boundary-safe: stderr carries UTF-8 (French errors, emoji from npm), so
/// a naive byte truncate would panic. Pure — unit-tested.
pub(super) fn cap_agent_response(mut content: String, limit: usize) -> String {
    if content.len() <= limit {
        return content;
    }
    let mut cut = limit;
    while cut > 0 && !content.is_char_boundary(cut) {
        cut -= 1;
    }
    content.truncate(cut);
    content.push_str("\n\n[… message tronqué — dépassait la limite de stockage …]");
    content
}

/// A completed tool call, classified into the transcript bucket the UI
/// renders it in. `mcp__kronn-internal__*` calls go to the Kronn-MCP banner ;
/// everything else (Claude-native Read/Bash/Edit, third-party MCP) to the
/// agent-native banner. Pure — extracted (0.8.8) from `make_agent_stream`'s
/// `ToolEnd` arm so the bucketing + arg-formatting is unit-testable.
pub(super) enum ToolRecord {
    Kronn(String),
    Native(String),
}

/// Internal metadata lines carried by the runner's stderr capture. Both the
/// legacy name-only marker and correlated trace updates belong in the tool
/// banners, never in answer text or the live log panel.
pub(super) fn is_acp_tool_marker(line: &str) -> bool {
    line.starts_with(runner::ACP_TOOL_MARKER) || line.starts_with(crate::agents::tool_trace::MARKER)
}

/// Whether a captured stderr line belongs in the live log panel.
///
/// The streaming task and its test call this, so the panel's contract is
/// pinned by the same code the task runs.
pub(super) fn forwards_to_log_panel(trimmed: &str) -> bool {
    !trimmed.is_empty() && !is_acp_tool_marker(trimmed) && !trimmed.starts_with("vibe_tokens:")
}

/// The fixed line announcing that the agent wrote a diagnostic.
pub(super) const STDERR_DIAGNOSTIC_LOG: &str = "⚠ Diagnostic";

/// The panel's line for a batch of new stderr lines: a fixed notice, once per
/// run. Their text can name paths and URLs, so it stays on the server; a failed
/// run's stored error message carries it.
pub(super) fn stderr_log_line(new_lines: &[String], announced: &mut bool) -> Option<String> {
    if *announced
        || !new_lines
            .iter()
            .any(|line| forwards_to_log_panel(line.trim()))
    {
        return None;
    }
    *announced = true;
    Some(STDERR_DIAGNOSTIC_LOG.to_string())
}

/// The log line for a tool call that started. Only its category leaves, as in
/// the run's progress frames: a tool's name or input can carry a path or a secret.
pub(super) fn tool_started_log(tool: &str) -> String {
    format!("→ {}", crate::agents::activity::category_of(tool).as_str())
}

/// The log line for a tool call that ended, reduced like [`tool_started_log`].
pub(super) fn tool_finished_log(tool: &str) -> String {
    format!("✓ {}", crate::agents::activity::category_of(tool).as_str())
}

/// Carry timing alongside the redacted body, including when two calls
/// have exactly the same arguments and status.
#[derive(Debug, PartialEq)]
pub(super) struct ToolTranscript {
    body: String,
    duration_ms: Option<u64>,
}

impl From<String> for ToolTranscript {
    fn from(body: String) -> Self {
        Self {
            body,
            duration_ms: None,
        }
    }
}

fn http_tool_calls(
    lines: &[String],
    inputs: &crate::agents::tools::HttpToolInputs,
) -> Vec<ToolTranscript> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, body)| body.starts_with("[kronn-internal:"))
        .map(|(index, body)| ToolTranscript {
            duration_ms: index
                .checked_sub(1)
                .and_then(|i| runner::http_tool_duration(&lines[i], body)),
            body: inputs.discussion_line(index, body),
        })
        .collect()
}

/// Merge observed native tool metadata into the transcript buckets. Partial
/// updates correlate by call id; missing arguments/status stay explicitly
/// unknown. Detailed records replace legacy entries for the same tool name.
pub(super) fn lift_acp_tool_calls(
    stderr_lines: &[String],
    kronn_tool_calls: &mut Vec<ToolTranscript>,
    native_tool_calls: &mut Vec<ToolTranscript>,
) {
    let traces = crate::agents::tool_trace::collect(stderr_lines);
    let names: std::collections::BTreeSet<&str> = traces
        .iter()
        .filter_map(|trace| trace.name.as_deref())
        .collect();
    // The stream's lifecycle events may already have added a name-only entry.
    // Replace those with correlated records, preserving repeated calls by ID.
    kronn_tool_calls.retain(|record| {
        !names.iter().any(|name| {
            name.strip_prefix("mcp__kronn-internal__")
                .is_some_and(|name| {
                    record
                        .body
                        .starts_with(&format!("[kronn-internal: {name}("))
                })
        })
    });
    native_tool_calls.retain(|record| {
        !names
            .iter()
            .any(|name| record.body.starts_with(&format!("[agent-native: {name}(")))
    });
    for name in stderr_lines
        .iter()
        .filter_map(|line| line.strip_prefix(runner::ACP_TOOL_MARKER))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter(|name| !names.contains(name))
    {
        match classify_tool_call(name, "") {
            ToolRecord::Kronn(record) => kronn_tool_calls.push(record.into()),
            ToolRecord::Native(record) => native_tool_calls.push(record.into()),
        }
    }
    for trace in traces {
        let name = trace.name.as_deref().unwrap_or("unreported_tool");
        let state = trace.status.as_deref().unwrap_or("unknown");
        let args = trace.input.as_deref().unwrap_or("arguments not reported");
        let (bucket, name) = match name.strip_prefix("mcp__kronn-internal__") {
            Some(name) => (&mut *kronn_tool_calls, format!("kronn-internal: {name}")),
            None => (&mut *native_tool_calls, format!("agent-native: {name}")),
        };
        // KT-1975 — a failed plugin call shows its own diagnostic as its result.
        let body = match trace.error.as_deref().filter(|_| state == "failed") {
            Some(error) => format!("[{name}(status={state}; {args}) → {error}]"),
            None => format!("[{name}(status={state}; {args})]"),
        };
        bucket.push(ToolTranscript {
            body,
            duration_ms: trace.duration_ms,
        });
    }
}

pub(super) fn classify_tool_call(tool: &str, input: &str) -> ToolRecord {
    let input = crate::agents::tool_trace::safe_input(input);
    if let Some(name) = tool.strip_prefix("mcp__kronn-internal__") {
        let pretty_args = pretty_kronn_args(name, &input);
        ToolRecord::Kronn(format!(
            "[kronn-internal: {}(status=unknown; {})]",
            name, pretty_args
        ))
    } else {
        let args = if input.is_empty() {
            "arguments not reported".to_string()
        } else {
            truncate_tool_args(&input, 120)
        };
        ToolRecord::Native(format!(
            "[agent-native: {}(status=unknown; {})]",
            tool, args
        ))
    }
}

pub use crate::workflows::batch_step::broadcast_batch_progress;

/// What one stream-json line says about the run's progress (the CLI
/// transport's counterpart of the ACP host's events).
fn stream_json_progress(
    run_progress: &crate::agents::run_progress::RunProgress,
    line: &str,
    parsed: &runner::StreamJsonEvent,
) {
    match parsed {
        runner::StreamJsonEvent::Text(_) => run_progress.text(),
        runner::StreamJsonEvent::ToolStart(name) => run_progress.tool(
            &crate::agents::activity::ToolActivityUpdate::named(None, name),
        ),
        runner::StreamJsonEvent::SessionId(_) => run_progress.phase(AgentRunPhase::WaitingModel),
        _ if crate::agents::activity::is_reasoning_frame(line) => run_progress.thought(),
        _ => run_progress.beat(),
    }
}

/// KT-1108 — a run's live progress, published on the local WebSocket as
/// coalesced frames until its stop, and readable meanwhile through the
/// discussion's `run-progress` snapshot. Never relayed to a peer.
fn start_run_progress(
    state: &AppState,
    discussion_id: &str,
    dispatch_id: Option<&str>,
    trigger_message_id: Option<&str>,
    agent_type: &AgentType,
) -> crate::agents::run_progress::RunProgress {
    let progress = crate::agents::run_progress::RunProgress::new();
    let identity = crate::agents::run_progress::RunIdentity {
        discussion_id: discussion_id.to_owned(),
        dispatch_id: dispatch_id.map(str::to_owned),
        trigger_message_id: trigger_message_id.map(str::to_owned),
        agent_type: agent_type.clone(),
        run_id: Uuid::new_v4().to_string(),
        started_at: Utc::now(),
    };
    let ws = state.ws_broadcast.clone();
    let liveness = dispatch_id.map(|id| DispatchLiveness::new(state.db.clone(), id));
    tokio::spawn(crate::agents::run_progress::publish_registered(
        state.live_runs.clone(),
        identity,
        progress.clone(),
        move |frame| {
            if let (Some(liveness), crate::models::WsMessage::AgentRunProgress { progress, .. }) =
                (liveness.as_ref(), &frame)
            {
                liveness.record(progress.phase == crate::models::AgentRunPhase::Tool);
            }
            let _ = ws.send(frame);
        },
    ));
    progress
}

/// KT-1247 — every transport's live progress (ACP, stream-json, HTTP) reaches
/// the dispatch row, so a task worker busy in its own tools is never taken for
/// silent. A phase change is written at once, a sign of life at most every
/// [`DISPATCH_LIVENESS_GAP`].
const DISPATCH_LIVENESS_GAP: std::time::Duration = std::time::Duration::from_secs(30);

struct DispatchLiveness {
    db: std::sync::Arc<crate::db::Database>,
    dispatch_id: String,
    last: std::sync::Mutex<Option<(std::time::Instant, bool)>>,
}

impl DispatchLiveness {
    fn new(db: std::sync::Arc<crate::db::Database>, dispatch_id: &str) -> Self {
        Self {
            db,
            dispatch_id: dispatch_id.to_owned(),
            last: std::sync::Mutex::new(None),
        }
    }

    fn record(&self, in_tool: bool) {
        let now = std::time::Instant::now();
        let due = {
            let Ok(mut last) = self.last.lock() else {
                return;
            };
            let due = match *last {
                Some((at, was_tool)) => was_tool != in_tool || now - at >= DISPATCH_LIVENESS_GAP,
                None => true,
            };
            if due {
                *last = Some((now, in_tool));
            }
            due
        };
        if !due {
            return;
        }
        let (db, id) = (self.db.clone(), self.dispatch_id.clone());
        tokio::spawn(async move {
            let phase = if in_tool {
                "tool_activity"
            } else {
                "upstream_wait"
            };
            if let Err(error) = db
                .with_conn(move |conn| {
                    crate::db::agent_dispatch::mark_progress(conn, &id, phase, Some("run_progress"))
                        .map(|_| ())
                })
                .await
            {
                tracing::warn!("Unable to persist run liveness: {error}");
            }
        });
    }
}

#[cfg(test)]
mod dispatch_liveness_tests {
    use super::DispatchLiveness;

    async fn seed(db: &crate::db::Database) {
        db.with_conn(|conn| {
            conn.execute_batch(
                "INSERT INTO discussions (id, title, created_at, updated_at) \
                     VALUES ('d-live', 'live', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
                     VALUES ('m-live', 'd-live', 'User', 'go', '2026-01-01T00:00:00Z', 1);
                 INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
                     trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, available_at, \
                     created_at, updated_at) VALUES ('job-live', 'd-live', 'm-live', 1, \
                     'live', '[]', 'Running', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', \
                     '2026-01-01T00:00:00Z');",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn progress(db: &crate::db::Database) -> (Option<String>, Option<String>) {
        db.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT progress_phase, last_progress_at FROM agent_dispatch_jobs WHERE id = 'job-live'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap()
    }

    /// End to end: a task worker whose silent-worker deadline has passed, whose
    /// transport reports a tool call only to the run's progress (as the Claude
    /// ACP adapter does), is no longer due for interruption.
    #[tokio::test]
    async fn a_worker_tool_call_reported_only_to_run_progress_keeps_the_execution_alive() {
        use crate::models::{
            AgentType, ExecutionTimeoutKind, LaunchSingleTaskInput, MessageTargetKind,
            OrchestrationActor, PlanningActorKind, TaskExecutionStatus,
        };
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state =
            crate::AppState::new_defaults(config, db.clone(), crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let execution_id = db
            .with_conn(|conn| {
                let actor = OrchestrationActor {
                    kind: PlanningActorKind::Backend,
                    id: Some("liveness-test".into()),
                    session_id: None,
                    source_message_id: None, token_declared: false, };
                let now = "2026-01-01T00:00:00Z";
                conn.execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at) \
                     VALUES ('d-parent', 'Parent', ?1, ?1), ('d-worker', 'Worker', ?1, ?1)",
                    [now],
                )?;
                conn.execute(
                    "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at) \
                     VALUES ('t-live', 7, 'Live', ?1, ?1)",
                    [now],
                )?;
                let mut input = LaunchSingleTaskInput::new("t-live", "d-parent");
                input.worker_target_kind = Some(MessageTargetKind::Agent);
                input.worker_agent_type = Some(crate::db::orchestration::agent_type_to_db(
                    &AgentType::ClaudeCode,
                ));
                let execution =
                    crate::db::orchestration::launch_single_task(conn, &input, &actor)?.execution;
                for to in [TaskExecutionStatus::Provisioning, TaskExecutionStatus::Working] {
                    crate::db::orchestration::transition_execution(
                        conn,
                        &execution.id,
                        to,
                        &actor,
                        serde_json::json!({}),
                    )?;
                }
                crate::db::orchestration::set_execution_sub_discussion(
                    conn,
                    &execution.id,
                    "d-worker",
                )?;
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
                     VALUES ('m-live', 'd-worker', 'User', 'work', ?1, 1)",
                    [now],
                )?;
                conn.execute(
                    "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
                         trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, \
                         available_at, created_at, updated_at) VALUES ('job-e2e', 'd-worker', \
                         'm-live', 1, 'e2e', '[]', 'Running', ?1, ?1, ?1)",
                    [now],
                )?;
                crate::db::orchestration::attach_execution_dispatch(conn, &execution.id, "job-e2e")?;
                let past = (chrono::Utc::now() - chrono::Duration::minutes(30)).to_rfc3339();
                conn.execute(
                    "UPDATE task_execution_recovery SET activity_deadline_at = ?2 \
                     WHERE task_execution_id = ?1",
                    rusqlite::params![execution.id, past],
                )?;
                Ok(execution.id)
            })
            .await
            .unwrap();
        let due = || {
            let db = db.clone();
            let id = execution_id.clone();
            async move {
                db.with_conn(move |conn| {
                    Ok(crate::db::orchestration::expired_execution_timeouts(
                        conn,
                        chrono::Utc::now(),
                    )?
                    .into_iter()
                    .any(|(exec, kind)| exec == id && kind == ExecutionTimeoutKind::Activity))
                })
                .await
                .unwrap()
            }
        };
        assert!(
            due().await,
            "precondition: the worker is due for interruption"
        );

        let progress = super::start_run_progress(
            &state,
            "d-worker",
            Some("job-e2e"),
            Some("m-live"),
            &AgentType::ClaudeCode,
        );
        progress.tool(&crate::agents::activity::ToolActivityUpdate::named(
            Some("call-1".into()),
            "Bash",
        ));
        let mut alive = false;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if !due().await {
                alive = true;
                break;
            }
        }
        progress.stop(crate::models::AgentRunStop::Finished);
        assert!(
            alive,
            "a tool call seen by the run's progress must keep the worker alive"
        );
        assert_eq!(
            progress_of(&db, "job-e2e").await.0.as_deref(),
            Some("tool_activity")
        );
    }

    /// The CLI stream-json transport reports a tool call to the run's progress,
    /// so a Claude worker on that transport reaches the dispatch row too.
    #[test]
    fn a_stream_json_tool_use_line_puts_the_run_in_its_tool_phase() {
        let progress = crate::agents::run_progress::RunProgress::new();
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"Bash","input":{}}}}"#;
        let parsed = crate::agents::runner::parse_claude_stream_line(line);
        assert!(
            matches!(parsed, crate::agents::runner::StreamJsonEvent::ToolStart(_)),
            "fixture must be a tool start: {parsed:?}"
        );
        super::stream_json_progress(&progress, line, &parsed);
        let snapshot = progress.snapshot();
        assert_eq!(snapshot.phase, crate::models::AgentRunPhase::Tool);
        assert_eq!(snapshot.tool_calls, 1);
    }

    async fn progress_of(db: &crate::db::Database, id: &str) -> (Option<String>, Option<String>) {
        let id = id.to_owned();
        db.with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT progress_phase, last_progress_at FROM agent_dispatch_jobs WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap()
    }

    /// A worker busy in its own tools (ACP reports them only to the run's
    /// progress) still reaches the dispatch row the silent-worker clock reads.
    #[tokio::test]
    async fn run_progress_reaches_the_dispatch_row_throttled_but_never_late_on_a_phase_change() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        seed(&db).await;
        let liveness = DispatchLiveness::new(db.clone(), "job-live");

        liveness.record(true);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let (phase, first_at) = progress(&db).await;
        assert_eq!(phase.as_deref(), Some("tool_activity"));
        assert!(first_at.is_some());

        // The same phase again within the gap writes nothing new.
        liveness.record(true);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(progress(&db).await.1, first_at);

        // A phase change is written at once.
        liveness.record(false);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let (phase, at) = progress(&db).await;
        assert_eq!(phase.as_deref(), Some("upstream_wait"));
        assert_ne!(at, first_at);
    }
}

/// KT-2209 — the `base_branch` an Isolated discussion's batch run was launched
/// with, if any; its first worktree starts there, else from the project's
/// default branch.
/// An error (the run cannot be read, or its value is no branch name) refuses
/// the run rather than starting from another commit.
async fn requested_worktree_base(
    state: &AppState,
    disc: &Discussion,
) -> Result<Option<String>, String> {
    let Some(run_id) = disc.workflow_run_id.clone() else {
        return Ok(None);
    };
    state
        .db
        .with_read_conn(move |conn| crate::db::workflows::batch_base_branch(conn, &run_id))
        .await
        .map_err(|e| e.to_string())
}

/// What the person reads when an Isolated discussion's worktree cannot be made.
fn isolated_worktree_refusal(base: &str, error: &str) -> String {
    format!(
        "Unable to create this discussion's worktree from `{base}`: {error}. Kronn does not \
         run an Isolated discussion in the project's main checkout."
    )
}

/// What the person reads when an Isolated discussion was deleted while its
/// dispatch was making its worktree, and that worktree was removed.
const DELETED_WHILE_PROVISIONING: &str = "This discussion was deleted while its worktree was \
     being made: that worktree was removed, and no agent runs.";

/// [`DELETED_WHILE_PROVISIONING`], when the worktree was one this dispatch
/// found, not made, or its removal failed: it stays.
fn deleted_while_provisioning_kept(path: &str) -> String {
    format!(
        "This discussion was deleted while its worktree was being made: the worktree at {path} \
         stays, and no agent runs."
    )
}

/// What the person reads when an Isolated discussion was deleted before its
/// dispatch made any worktree.
const DELETED_BEFORE_PROVISIONING: &str = "This discussion was deleted before its worktree was \
     made: no worktree was made, and no agent runs.";

#[cfg(test)]
pub(crate) use crate::core::worktree::provisioning_lock_users;
pub(crate) use crate::core::worktree::ProvisioningLock;

/// KT-2209 — the worktree a dispatch made or re-attached for an Isolated
/// discussion, until it is recorded on the discussion's row.
struct DispatchWorktree {
    info: crate::core::worktree::WorktreeInfo,
    repo: std::path::PathBuf,
    /// This dispatch ran `git worktree add`: the checkout is its own.
    fresh: bool,
    /// Its branch too (`git worktree add -b`).
    new_branch: bool,
}

/// Make (no `branch` yet) or re-attach (`branch` recorded) an Isolated
/// discussion's worktree. Runs git: blocking.
fn provision_dispatch_worktree(
    project_path: &str,
    project_name: &str,
    title: &str,
    discussion_id: &str,
    branch: Option<String>,
    requested_base: Result<Option<String>, String>,
) -> Result<DispatchWorktree, String> {
    let repo = crate::core::scanner::resolve_host_path(project_path);
    // What git itself did decides what a rollback removes: never a checkout
    // or a branch this dispatch found.
    let made = match branch {
        Some(branch) => {
            let slug = crate::core::worktree::discussion_worktree_slug(title, Some(&branch));
            crate::core::worktree::reattach_worktree_made(&repo, project_name, &slug, &branch)
                .map_err(|e| {
                    tracing::warn!("Auto re-lock failed for '{}': {}", title, e);
                    if e.contains("currently checked out") {
                        e
                    } else {
                        format!("Failed to re-create worktree: {}", e)
                    }
                })?
        }
        None => {
            let base = match requested_base {
                Ok(Some(base)) => base,
                Ok(None) => crate::core::worktree::default_worktree_base(&repo),
                Err(error) => return Err(isolated_worktree_refusal("its batch's base", &error)),
            };
            let slug = crate::core::worktree::dispatch_worktree_slug(title, discussion_id);
            crate::core::worktree::create_discussion_worktree_made(
                &repo,
                project_name,
                &slug,
                &base,
            )
            .map_err(|e| {
                tracing::warn!(
                    "Worktree creation failed for Isolated discussion '{}': {}",
                    title,
                    e
                );
                isolated_worktree_refusal(&base, &e)
            })?
        }
    };
    Ok(DispatchWorktree {
        info: made.info,
        repo,
        fresh: made.added,
        new_branch: made.added && made.branch_created,
    })
}

/// Remove what this dispatch added: a checkout it found registered, or a
/// branch it did not make, is not its to remove. Runs git: blocking.
/// Whether the checkout is gone.
fn roll_back_dispatch_worktree(made: &DispatchWorktree) -> bool {
    if !made.fresh {
        return false;
    }
    let branch = made.new_branch.then_some(made.info.branch.as_str());
    match crate::core::worktree::remove_discussion_worktree(&made.repo, &made.info.path, branch) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(
                "the worktree {} made for a discussion that cannot use it stays: {error}",
                made.info.path
            );
            false
        }
    }
}

/// Record `made` on discussion `id`. A row gone (the discussion, or its batch,
/// was deleted meanwhile) or a failed write removes what this dispatch made:
/// no worktree is left locked for a discussion nobody can see, and no agent
/// runs.
async fn record_dispatch_worktree(
    state: &AppState,
    id: &str,
    made: DispatchWorktree,
) -> Result<DispatchWorktree, String> {
    let (did, wp, wb) = (
        id.to_string(),
        made.info.path.clone(),
        made.info.branch.clone(),
    );
    let recorded = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::update_discussion_workspace(conn, &did, &wp, &wb)
        })
        .await;
    let error = match recorded {
        Ok(true) => return Ok(made),
        Ok(false) => None,
        Err(error) => Some(error.to_string()),
    };
    let path = made.info.path.clone();
    let removed = tokio::task::spawn_blocking(move || roll_back_dispatch_worktree(&made))
        .await
        .unwrap_or(false);
    Err(match (error, removed) {
        (None, true) => DELETED_WHILE_PROVISIONING.to_string(),
        (None, false) => deleted_while_provisioning_kept(&path),
        (Some(error), true) => format!(
            "The worktree of this discussion could not be recorded ({error}): it was removed, \
             and no agent runs."
        ),
        (Some(error), false) => format!(
            "The worktree of this discussion could not be recorded ({error}): the worktree at \
             {path} stays, and no agent runs."
        ),
    })
}

/// KT-2209 — give the Isolated discussion `disc` its worktree, under its
/// provisioning lock: read back one another dispatch recorded meanwhile, else
/// make (or re-attach) it, then record it on the row or roll it back. Spawned
/// by the dispatch, so that it runs to its end even when the dispatch is
/// dropped, and the lock is held for as long as git runs.
async fn attach_isolated_worktree(
    state: AppState,
    disc: Discussion,
    project_path: String,
    project_name: String,
) -> Result<crate::core::worktree::WorktreeInfo, String> {
    let _provisioning = ProvisioningLock::acquire(&disc.id).await;
    match recorded_workspace(&state, &disc.id).await {
        Ok(None) => Err(DELETED_BEFORE_PROVISIONING.to_string()),
        Err(error) => Err(format!(
            "this discussion's worktree cannot be read: {error}"
        )),
        // Another dispatch made it while this one waited.
        Ok(Some((Some(path), branch))) => Ok(crate::core::worktree::WorktreeInfo {
            path,
            branch: branch.unwrap_or_default(),
            is_main_repo: false,
        }),
        Ok(Some((None, branch))) => {
            let requested_base = match branch {
                Some(_) => Ok(None),
                None => requested_worktree_base(&state, &disc).await,
            };
            // git runs on a blocking thread, never on the async runtime
            // (KT-2084): a batch dispatches one per child.
            let (title, id) = (disc.title.clone(), disc.id.clone());
            let made = tokio::task::spawn_blocking(move || {
                provision_dispatch_worktree(
                    &project_path,
                    &project_name,
                    &title,
                    &id,
                    branch,
                    requested_base,
                )
            })
            .await
            .unwrap_or_else(|error| Err(format!("the worktree task failed: {error}")));
            #[cfg(test)]
            if made.is_ok() {
                run_test_hook(&AFTER_WORKTREE_MADE, &disc.id).await;
            }
            match made {
                Ok(made) => record_dispatch_worktree(&state, &disc.id, made)
                    .await
                    .map(|made| made.info),
                Err(error) => Err(error),
            }
        }
    }
}

/// The worktree a discussion's row names now (path, branch); `None`: the row
/// is gone.
async fn recorded_workspace(
    state: &AppState,
    id: &str,
) -> Result<Option<(Option<String>, Option<String>)>, String> {
    let id = id.to_string();
    state
        .db
        .with_read_conn(move |conn| {
            Ok(conn
                .query_row(
                    "SELECT workspace_path, worktree_branch FROM discussions WHERE id = ?1",
                    [&id],
                    |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<String>>(1)?,
                        ))
                    },
                )
                .optional()?)
        })
        .await
        .map(|row| {
            row.map(|(path, branch)| {
                (
                    path.filter(|path| !path.is_empty()),
                    branch.filter(|branch| !branch.is_empty()),
                )
            })
        })
        .map_err(|error| error.to_string())
}

/// KT-2209 — test hook run once the dispatch of discussion `id` has made its
/// worktree, before recording it: a delete can be raced into that window.
#[cfg(test)]
pub(crate) type AfterWorktreeMade =
    Box<dyn FnOnce() -> futures::future::BoxFuture<'static, ()> + Send>;
#[cfg(test)]
pub(crate) static AFTER_WORKTREE_MADE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, AfterWorktreeMade>>,
> = std::sync::LazyLock::new(Default::default);

/// KT-2209 — test hook run once the dispatch of discussion `id` has registered
/// its cancel token, before its last check: a stop or a delete can be raced
/// into that window.
#[cfg(test)]
pub(crate) static BEFORE_START_CHECK: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, AfterWorktreeMade>>,
> = std::sync::LazyLock::new(Default::default);

/// KT-2209 — test hook run once the dispatch of discussion `id` has made its
/// last check (passed or refused), before it acts on it.
#[cfg(test)]
pub(crate) static AFTER_START_CHECK: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, AfterWorktreeMade>>,
> = std::sync::LazyLock::new(Default::default);

/// KT-2209 — the discussions whose next start check fails to read its row (tests).
#[cfg(test)]
pub(crate) static START_CHECK_FAILS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<String>>,
> = std::sync::LazyLock::new(Default::default);

/// Run and drop the test hook `hooks` holds for `id`, if any.
#[cfg(test)]
pub(crate) async fn run_test_hook(
    hooks: &std::sync::Mutex<std::collections::HashMap<String, AfterWorktreeMade>>,
    id: &str,
) {
    let hook = hooks
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(id);
    if let Some(hook) = hook {
        hook().await;
    }
}

/// Shared SSE stream builder.
///
/// 0.8.6 phase 4 — visibility bumped to `pub(crate)` so the MCP-remote
/// route `qp_run` can fire-and-forget the agent in a background
/// `tokio::spawn`. The spawned task drops the returned `Sse` handle ;
/// the internal channel's senders use `let _ = tx.send(...)` so a
/// dropped receiver does NOT cancel the agent — the message still
/// gets persisted to DB.
pub async fn make_agent_stream(
    state: AppState,
    discussion_id: String,
    agent_override: Option<AgentType>,
) -> Sse<SseStream> {
    make_agent_stream_inner(state, discussion_id, agent_override, None, None, None, None).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentExecutionOutcome {
    Finished {
        success: bool,
    },
    /// `refused`: the launch typed it a refusal the next try meets again
    /// (KT-2261), which moves a fallback task worker on to its next link.
    PreflightFailed {
        diagnostic: String,
        refused: bool,
    },
    RuntimeUnavailable {
        reason: String,
    },
}

fn agent_start_failure_outcome(agent_type: &AgentType, error: &str) -> AgentExecutionOutcome {
    let non_retryable_http_status = agent_http_status(error)
        .is_some_and(|status| (400..500).contains(&status) && !matches!(status, 408 | 425 | 429));
    // A NUL byte in the command line is settled before anything runs, so
    // deferring it is pure repetition: issue 201 logged the same refusal 282
    // times, once every 30 s, and diagnosed nothing. Both wordings are matched
    // — Kronn's own pre-spawn check, and the OS message if one slips past it.
    let deterministic_nul_byte =
        error.contains("contains a NUL byte") || error.contains("nul byte found in provided data");
    if matches!(
        agent_type,
        AgentType::LiteLlm | AgentType::Nvidia | AgentType::Ollama | AgentType::Custom
    ) || error.starts_with("Project path not found:")
        || error.starts_with("Copilot task worker cannot start:")
        // KT-1758 — the launch path refuses this agent as a task worker (a
        // native ACP agent): waiting never changes that. It was deferred every
        // 30 s for 1h35 as if the runtime were about to come back.
        || error.starts_with(crate::agents::runner::TASK_WORKER_REFUSED_PREFIX)
        || error.starts_with(crate::agents::acp_start::ACP_START_FAILED)
        || non_retryable_http_status
        || deterministic_nul_byte
    {
        AgentExecutionOutcome::PreflightFailed {
            // Keep the reason. It used to be replaced by "agent execution
            // preflight failed" for everything except Copilot and a NUL byte,
            // and that sentence tells an operator nothing they can act on: two
            // agents vanished from a room twenty seconds after being mentioned,
            // and finding out why took reading the database.
            //
            // The generic wording protected nothing either — the sibling
            // branch below already surfaces this very string as
            // `RuntimeUnavailable { reason }`. The only thing it withheld was
            // the diagnosis. Kronn's own pre-spawn checks word these messages
            // (`Project path not found: …`, `Copilot task worker cannot
            // start: …`), and the carrier rule still holds: they name what
            // offends, never its value.
            diagnostic: error.to_string(),
            refused: false,
        }
    } else {
        AgentExecutionOutcome::RuntimeUnavailable {
            reason: error.to_string(),
        }
    }
}

pub(super) fn persist_agent_start_error(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    message: &DiscussionMessage,
    dispatch_id: Option<&str>,
    tracked_dispatch: bool,
) -> anyhow::Result<()> {
    // Still clear the untracked obligation if inserting the diagnostic fails.
    let inserted = insert_failure_message(conn, discussion_id, message, dispatch_id);
    let cleared = clear_awaiting_after_terminal(conn, discussion_id, tracked_dispatch);
    inserted.map(|_| ()).and(cleared)
}

fn insert_failure_message(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    message: &DiscussionMessage,
    dispatch_id: Option<&str>,
) -> anyhow::Result<i64> {
    let order = crate::db::discussions::insert_message(conn, discussion_id, message)?;
    if let Some(job_id) = dispatch_id {
        conn.execute(
            "UPDATE messages SET agent_dispatch_job_id = ?2 WHERE id = ?1",
            rusqlite::params![message.id, job_id],
        )?;
    }
    Ok(order)
}

/// KT-1607 — whether an HTTP agent failure is the model refusing the prompt as
/// too large, as opposed to refusing the model or being unreachable. A 413 always
/// is; a 400/422 is when the provider's own words name the context window or the
/// size, which is how OpenAI-wire proxies phrase it. Ollama has no status: Kronn's
/// own pre-send refusal (`prompt is about N tokens but the context window is M`)
/// is matched on its fixed wording only, so a timeout that says "too long" is not.
fn is_prompt_size_refusal(status: Option<u16>, error: &str) -> bool {
    const PROVIDER_MARKERS: [&str; 10] = [
        "context length",
        "context_length",
        "context window",
        "maximum context",
        "too long",
        "too large",
        "token limit",
        "maximum number of tokens",
        "input token count",
        "reduce the length",
    ];
    match status {
        Some(413) => true,
        Some(400 | 422) => {
            let lowered = error.to_ascii_lowercase();
            PROVIDER_MARKERS
                .iter()
                .any(|marker| lowered.contains(marker))
        }
        Some(_) => false,
        None => error.contains("Sending it would make Ollama silently drop"),
    }
}

/// The sentence a LiteLLM user reads when the proxy lists a model it cannot
/// serve (KT-941): which model, what the proxy answered, and where to change
/// it. The proxy's raw JSON — nested and escaped — stays in the collapsible
/// details. `status` is `None` when the refusal comes from the catalogue's
/// memory of an earlier failure rather than from a fresh call.
fn lite_llm_model_unreachable_summary(language: &str, model: &str, status: Option<u16>) -> String {
    let code = |separator: &str| {
        status
            .map(|status| format!("HTTP {status}{separator}"))
            .unwrap_or_default()
    };
    match language {
        "fr" => format!(
            "Le modèle « {model} » n'est pas accessible via ce proxy ({}introuvable ou accès refusé). Choisissez un autre modèle dans Réglages › Agents et modèles › LiteLLM.",
            code(" : ")
        ),
        "es" => format!(
            "El modelo «{model}» no es accesible a través de este proxy ({}no encontrado o acceso denegado). Elige otro modelo en Ajustes › Agentes y modelos › LiteLLM.",
            code(": ")
        ),
        "zh" => format!(
            "此代理无法访问模型“{model}”（{}未找到或访问被拒绝）。请在 设置 › 代理与模型 › LiteLLM 中选择其他模型。",
            code("：")
        ),
        _ => format!(
            "Model “{model}” is not accessible through this proxy ({}not found or access denied). Choose another model in Settings › Agents and models › LiteLLM.",
            code(": ")
        ),
    }
}

/// KT-2318 — the sentence an Ollama user reads when the tier's model is not
/// pulled: the command that fixes it, or the setting that picks another.
fn ollama_model_not_pulled_summary(language: &str, model: &str) -> String {
    match language {
        "fr" => format!(
            "Ollama n'a pas le modèle « {model} ». Lancez `ollama pull {model}`, ou choisissez un modèle installé dans Réglages › Agents et modèles › Ollama."
        ),
        "es" => format!(
            "Ollama no tiene el modelo «{model}». Ejecuta `ollama pull {model}` o elige un modelo instalado en Ajustes › Agentes y modelos › Ollama."
        ),
        "zh" => format!(
            "Ollama 没有模型“{model}”。请运行 `ollama pull {model}`，或在 设置 › 代理与模型 › Ollama 中选择已安装的模型。"
        ),
        _ => format!(
            "Ollama does not have model “{model}”. Run `ollama pull {model}`, or choose an installed model in Settings › Agents and models › Ollama."
        ),
    }
}

/// A model-routing failure is useful to operators in full, but dumping a
/// nested LiteLLM/Vertex JSON body into the transcript makes the discussion
/// unreadable. Keep the raw diagnostic in a machine-readable System event so
/// the UI can collapse it, while exposing the HTTP code, attempted model and
/// reasoning tier for a one-click settings shortcut.
fn agent_start_error_content(
    agent_type: &AgentType,
    model: Option<&str>,
    tier: crate::models::ModelTier,
    language: &str,
    error: &str,
    retry_dispatch_id: Option<&str>,
) -> Option<String> {
    let backend = crate::agents::runner::agent_settings_label(agent_type);
    let status = agent_http_status(error);
    // A LiteLLM refusal that names the model — 404, or a 401/403 from the
    // proxy's own allow-list — is a verdict on the model, not on the request.
    let unreachable_lite_llm_model = (*agent_type == AgentType::LiteLlm)
        .then_some(model)
        .flatten()
        .filter(|_| {
            status.is_some_and(|code| {
                crate::api::lite_llm::classify_model_failure(code, error).is_some()
            })
        });
    let is_model_error = unreachable_lite_llm_model.is_some()
        || (status.is_some_and(|code| matches!(code, 400 | 404 | 422)) && model.is_some());
    if !is_model_error && !crate::agents::runner::is_http_chat_agent(agent_type) {
        return None;
    }
    let missing_ollama_model = (*agent_type == AgentType::Ollama
        && status == Some(404)
        && error.contains(crate::agents::runner::OLLAMA_NOT_PULLED))
    .then_some(model)
    .flatten();
    let summary = if let Some(model) = unreachable_lite_llm_model {
        lite_llm_model_unreachable_summary(language, model, status)
    } else if let Some(model) = missing_ollama_model {
        ollama_model_not_pulled_summary(language, model)
    } else if is_model_error {
        let status = status.expect("model error has an HTTP status");
        let model = model.expect("model error has an attempted model");
        match language {
            "fr" => format!(
                "{backend} a répondu HTTP {status} : le modèle « {model} » est introuvable, indisponible dans cette région ou non autorisé."
            ),
            "es" => format!(
                "{backend} respondió HTTP {status}: el modelo «{model}» no existe, no está disponible en esta región o no está autorizado."
            ),
            "zh" => format!(
                "{backend} 返回 HTTP {status}：模型“{model}”不存在、在此区域不可用或未获授权。"
            ),
            _ => format!(
                "{backend} returned HTTP {status}: model “{model}” was not found, is unavailable in this region, or is not authorized."
            ),
        }
    } else if let Some(status) = status {
        match language {
            "fr" => format!(
                "{backend} a répondu avec le code HTTP {status}. Consultez le détail du fournisseur avant de réessayer."
            ),
            "es" => format!(
                "{backend} respondió con el código HTTP {status}. Consulta el detalle del proveedor antes de volver a intentarlo."
            ),
            "zh" => format!(
                "{backend} 返回 HTTP {status}。请先查看服务提供商的错误详情，再决定是否重试。"
            ),
            _ => format!(
                "{backend} returned HTTP {status}. Check the provider details before retrying."
            ),
        }
    } else if error.contains(crate::agents::runner::UNANSWERED_REQUEST) {
        // KT-2462 — the server took the connection: sending the reader to the
        // network would hide what the detail names (a timeout, a reset…).
        match language {
            "fr" => format!(
                "{backend} a accepté la connexion, puis la requête s'est terminée sans réponse. Le détail indique ce qui l'a interrompue et au bout de combien de temps ; relancez uniquement cet agent."
            ),
            "es" => format!(
                "{backend} aceptó la conexión, pero la solicitud terminó sin respuesta. El detalle indica qué la interrumpió y al cabo de cuánto tiempo; vuelve a ejecutar solo este agente."
            ),
            "zh" => format!(
                "{backend} 已接受连接，但请求未获应答便已结束。详情说明了中断原因和等待时长；请仅重试此智能体。"
            ),
            _ => format!(
                "{backend} accepted the connection, then the request ended without an answer. The detail says what ended it and after how long; retry only this agent."
            ),
        }
    } else {
        match language {
            "fr" => format!(
                "{backend} est momentanément inaccessible. Vérifiez la connexion, le VPN ou le service, puis relancez uniquement cet agent."
            ),
            "es" => format!(
                "{backend} no está disponible temporalmente. Comprueba la conexión, la VPN o el servicio y vuelve a ejecutar solo este agente."
            ),
            "zh" => format!(
                "{backend} 暂时无法访问。请检查网络、VPN 或服务，然后仅重试此智能体。"
            ),
            _ => format!(
                "{backend} is temporarily unreachable. Check the connection, VPN or service, then retry only this agent."
            ),
        }
    };
    let tier = match tier {
        crate::models::ModelTier::Economy => "economy",
        crate::models::ModelTier::Default => "default",
        crate::models::ModelTier::Reasoning => "reasoning",
    };
    let payload = serde_json::json!({
        "kind": if is_model_error { "model_error" } else { "agent_error" },
        "status": status,
        "summary": summary,
        "detail": error,
        "tier": tier,
        "retry_dispatch_id": retry_dispatch_id,
        "retried": false,
    });
    Some(format!("[kronn:agent-error]\n{payload}"))
}

/// A provider failure after startup is a stopped reply, never a spawn
/// refusal. Only the runner's typed diagnostic may produce this card.
fn http_turn_error_content(
    agent: &AgentType,
    failure: &runner::HttpTurnFailure,
    language: &str,
    tier: &str,
    tokens: u64,
    partial: bool,
    retry_dispatch_id: Option<&str>,
) -> String {
    let provider = runner::agent_settings_label(agent);
    let status = failure
        .status
        .map(|code| format!(" HTTP {code}"))
        .unwrap_or_default();
    let attempts = failure.attempts;
    let rounds = failure.tool_rounds;
    let timing = failure
        .retry_after
        .map(|d| format!(" · Retry-After {} s", d.as_secs()))
        .unwrap_or_default();
    let summary = match language {
        "fr" => {
            let result = if partial {
                "Réponse partielle"
            } else {
                "Réponse interrompue"
            };
            let attempt = if attempts == 1 {
                "tentative"
            } else {
                "tentatives"
            };
            format!(
                "{result} · {provider}{status} · {attempts} {attempt} · {tokens} jetons{timing}"
            )
        }
        "es" => {
            let result = if partial {
                "Respuesta parcial"
            } else {
                "Respuesta interrumpida"
            };
            let attempt = if attempts == 1 { "intento" } else { "intentos" };
            format!(
                "{result} · {provider}{status} · {attempts} {attempt} · {tokens} tokens{timing}"
            )
        }
        "zh" => {
            let result = if partial {
                "部分回答"
            } else {
                "回答已中断"
            };
            format!("{result} · {provider}{status} · 尝试 {attempts} 次 · {tokens} 个令牌{timing}")
        }
        _ => {
            let result = if partial {
                "Partial answer"
            } else {
                "Answer interrupted"
            };
            let attempt = if attempts == 1 { "attempt" } else { "attempts" };
            format!(
                "{result} · {provider}{status} · {attempts} {attempt} · {tokens} tokens{timing}"
            )
        }
    };
    let payload = serde_json::json!({
        "kind": "agent_error",
        "status": failure.status,
        "summary": summary,
        "detail": failure.detail,
        "tier": tier,
        "tokens_used": tokens,
        "attempts": attempts,
        "tool_rounds": rounds,
        "model_change": false,
        "retry_dispatch_id": retry_dispatch_id,
        "retried": false,
    });
    format!("[kronn:agent-error]\n{payload}")
}

/// Settle a tracked run that never reached the agent, saying why.
///
/// The reason used to be hard-coded to "agent execution preflight failed",
/// which is how a refusal reached `agent_dispatch_jobs.last_error` carrying
/// nothing an operator could act on — 76 rows of it in one instance. Each
/// caller names the condition it just detected instead.
pub fn finish_tracked_preflight(
    completion_tx: &mut Option<tokio::sync::oneshot::Sender<AgentExecutionOutcome>>,
    diagnostic: &str,
) {
    if let Some(sender) = completion_tx.take() {
        let _ = sender.send(AgentExecutionOutcome::PreflightFailed {
            diagnostic: diagnostic.to_string(),
            refused: false,
        });
    }
}

/// A run refused before its agent started: the person reads why in the
/// discussion, and the enqueue-time awaiting marker is cleared. A row that is
/// gone takes neither; nothing else is in the way.
async fn persist_start_refusal(
    state: &AppState,
    discussion_id: &str,
    reason: &str,
    reply_to_message_id: Option<String>,
    tracked_dispatch: bool,
) {
    let persisted_err = DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Failure,
        model: None,
        lint_report: None,
        id: Uuid::new_v4().to_string(),
        role: MessageRole::System,
        channel: MessageChannel::Main,
        content: format!("Erreur: {reason}"),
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
        reply_to_message_id,
    };
    let did = discussion_id.to_string();
    if let Err(db_err) = state
        .db
        .with_conn(move |conn| {
            let present = conn
                .query_row(
                    "SELECT 1 FROM discussions WHERE id = ?1",
                    [&did],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            if !present {
                return Ok(());
            }
            // Both ops even if the insert fails.
            let inserted = crate::db::discussions::insert_message(conn, &did, &persisted_err);
            let cleared = clear_awaiting_after_terminal(conn, &did, tracked_dispatch);
            inserted.and(cleared)
        })
        .await
    {
        tracing::error!("Failed to persist a refused agent start: {db_err}");
    }
}

fn clear_awaiting_after_terminal(
    conn: &rusqlite::Connection,
    discussion_id: &str,
    tracked_dispatch: bool,
) -> anyhow::Result<()> {
    if tracked_dispatch
        || crate::db::agent_dispatch::has_active_for_discussion(conn, discussion_id)?
    {
        // A plural turn may still have Pending jobs after this model replies.
        // The dispatch settlement transaction computes the authoritative value
        // once the current job becomes terminal; clearing here creates a false
        // idle window in which the remaining model placeholder disappears.
        return Ok(());
    }
    crate::db::discussions::set_awaiting_agent(conn, discussion_id, false)?;
    // retention=0 means run-lifetime only. Once the final dispatch for this
    // discussion is terminal, irreversibly discard any QP child ciphertext.
    crate::db::execution_variable_snapshots::purge_run_lifetime_snapshot(
        conn,
        "quick_prompt",
        discussion_id,
        Utc::now(),
    )?;
    crate::db::execution_variable_snapshots::purge_run_lifetime_snapshot(
        conn,
        "quick_prompt_batch_item",
        discussion_id,
        Utc::now(),
    )?;
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod awaiting_terminal_tests {
    use super::clear_awaiting_after_terminal;

    #[test]
    fn tracked_reply_does_not_clear_a_plural_turn_before_dispatch_settlement() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at, awaiting_agent)
             VALUES ('d-plural', 'Plural', ?1, ?1, 1)",
            [&now],
        )
        .unwrap();

        clear_awaiting_after_terminal(&conn, "d-plural", true).unwrap();
        let still_awaiting: bool = conn
            .query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'd-plural'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(still_awaiting);

        clear_awaiting_after_terminal(&conn, "d-plural", false).unwrap();
        let cleared: bool = conn
            .query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'd-plural'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!cleared);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod dispatch_prompt_snapshot_tests {
    use super::{
        discussion_at_dispatch_trigger, excerpt_naming, independent_sibling_notice,
        load_quick_prompt_snapshot, parallel_turn_notice, root_user_message, ParallelTurnRole,
        MAX_THREAD_DESCENDANTS,
    };
    use crate::models::AgentType;
    use crate::{
        core::execution_variables::VariableProvenance,
        models::{Discussion, PromptVariableSource},
    };

    fn discussion_with_turns() -> Discussion {
        serde_json::from_value(serde_json::json!({
            "id": "d-plural",
            "project_id": null,
            "title": "Independent answers",
            "agent": "Codex",
            "language": "fr",
            "participants": ["Codex", "ClaudeCode"],
            "messages": [
                {
                    "id": "u1",
                    "role": "User",
                    "content": "Répondez séparément",
                    "agent_type": null,
                    "timestamp": "2026-08-11T08:00:00Z"
                },
                {
                    "id": "a-codex",
                    "role": "Agent",
                    "content": "Première réponse",
                    "agent_type": "Codex",
                    "timestamp": "2026-08-11T08:00:01Z",
                    "reply_to_message_id": "u1"
                },
                {
                    "id": "u2",
                    "role": "User",
                    "content": "Question suivante",
                    "agent_type": null,
                    "timestamp": "2026-08-11T08:00:02Z"
                }
            ],
            "message_count": 3,
            "non_system_message_count": 3,
            "summary_cache": "Résumé calculé après la première réponse",
            "summary_up_to_msg_idx": 1,
            "created_at": "2026-08-11T08:00:00Z",
            "updated_at": "2026-08-11T08:00:02Z"
        }))
        .expect("valid discussion fixture")
    }

    #[test]
    fn plural_responder_sees_completed_siblings_but_not_later_user_turns() {
        let snapshot = discussion_at_dispatch_trigger(&discussion_with_turns(), Some("u1"));

        assert_eq!(snapshot.messages.len(), 2);
        assert_eq!(snapshot.messages[0].id, "u1");
        assert_eq!(snapshot.messages[1].id, "a-codex");
        assert!(!snapshot.messages.iter().any(|message| message.id == "u2"));
        assert_eq!(snapshot.message_count, 2);
        assert_eq!(snapshot.non_system_message_count, 2);
        assert_eq!(snapshot.summary_cache, None);
        assert_eq!(snapshot.summary_up_to_msg_idx, None);
    }

    #[test]
    fn missing_trigger_keeps_the_full_conversation() {
        let disc = discussion_with_turns();
        let snapshot = discussion_at_dispatch_trigger(&disc, Some("missing"));

        assert_eq!(snapshot.messages.len(), 3);
        assert_eq!(snapshot.summary_cache, disc.summary_cache);
    }

    #[test]
    fn agent_handoff_trigger_still_excludes_later_turns() {
        let snapshot = discussion_at_dispatch_trigger(&discussion_with_turns(), Some("a-codex"));

        assert_eq!(snapshot.messages.len(), 2);
        assert_eq!(snapshot.messages[0].id, "u1");
        assert_eq!(snapshot.messages[1].id, "a-codex");
        assert!(!snapshot.messages.iter().any(|message| message.id == "u2"));
    }

    #[test]
    fn sibling_notice_encourages_complement_without_relaunch() {
        let role = ParallelTurnRole {
            own: "@codex",
            principal: "@claude",
            excerpt: None,
        };
        let notice = independent_sibling_notice("fr", "@claude, @ollama", &role);

        assert!(notice.contains("complétez utilement"));
        assert!(notice.contains("ne le relancez pas"));
        assert!(notice.contains("@claude, @ollama"));
        assert!(independent_sibling_notice("fr", "", &role).is_empty());
    }

    /// The room of discussion cd317e4b: the human names a judge and two
    /// contestants in one message, and each agent is launched in parallel.
    fn joke_contest_room() -> super::Discussion {
        serde_json::from_value(serde_json::json!({
            "id": "d-jokes",
            "project_id": null,
            "title": "Joke contest",
            "agent": "OpenCode",
            "language": "fr",
            "participants": ["OpenCode", "Codex", "LiteLlm"],
            "messages": [{
                "id": "u1",
                "role": "User",
                "content": "Bonjour à tous. @opencode vous êtes juge des blagues de @codex et @litellm. Soyez drôles !",
                "agent_type": null,
                "timestamp": "2026-10-10T12:25:43Z"
            }],
            "message_count": 1,
            "non_system_message_count": 1,
            "created_at": "2026-10-10T12:25:43Z",
            "updated_at": "2026-10-10T12:25:43Z"
        }))
        .expect("valid discussion fixture")
    }

    #[test]
    fn a_parallel_contestant_knows_its_alias_the_addressee_and_its_role() {
        let room = joke_contest_room();
        let scheduled = [AgentType::OpenCode, AgentType::Codex, AgentType::LiteLlm];
        let notice = parallel_turn_notice(&room, Some("u1"), &AgentType::Codex, &scheduled);

        assert!(notice.contains("Vous êtes @codex dans cette room."));
        assert!(notice.contains("vise d'abord @opencode"), "{notice}");
        assert!(
            notice.contains(
                "Passage qui vous nomme : « @opencode vous êtes juge des blagues de @codex et @litellm. »"
            ),
            "{notice}"
        );
        assert!(notice.contains("sans prendre celui de @opencode ni parler en son nom"));
        assert!(notice.contains(": @opencode, @litellm."), "{notice}");
        assert!(!notice.contains("Répondez directement à l'utilisateur"));
        assert!(!notice.contains("Bonjour à tous"));
    }

    #[test]
    fn the_principal_is_told_it_is_the_main_addressee() {
        let room = joke_contest_room();
        let scheduled = [AgentType::OpenCode, AgentType::Codex, AgentType::LiteLlm];
        let notice = parallel_turn_notice(&room, Some("u1"), &AgentType::OpenCode, &scheduled);

        assert!(notice.contains("Vous êtes @opencode dans cette room, destinataire principal"));
        assert!(!notice.contains("sans prendre celui de"));
        assert!(notice.contains(": @codex, @litellm."), "{notice}");
    }

    #[test]
    fn a_punctual_agent_is_told_it_is_not_the_joined_cli_of_its_provider() {
        // KT-1201 — the punctual Claude spoke as @claude-cli-2, the lane lead.
        let notice =
            super::punctual_identity_notice("fr", "@claude", "@litellm", &["@claude-cli-2".into()]);
        assert!(notice.contains("Vous êtes @claude, un agent ponctuel lancé pour ce seul tour"));
        assert!(notice.contains("l'agent de la discussion est @litellm"));
        assert!(notice.contains("Vous n'êtes PAS la session CLI jointe @claude-cli-2"));
        assert!(notice.contains("ne présentez pas comme décidé ce qui n'est que proposé"));

        let alone = super::punctual_identity_notice("en", "@codex", "@litellm", &[]);
        assert!(alone.contains("You are @codex, a one-off agent launched for this turn only"));
        assert!(!alone.contains("joined CLI session"));
    }

    #[test]
    fn an_agent_alone_on_the_turn_gets_no_parallel_notice() {
        let room = joke_contest_room();
        let notice =
            parallel_turn_notice(&room, Some("u1"), &AgentType::Codex, &[AgentType::Codex]);
        assert!(notice.is_empty());
    }

    #[test]
    fn an_agent_added_without_a_mention_is_told_so() {
        let room = joke_contest_room();
        let scheduled = [AgentType::OpenCode, AgentType::Ollama];
        let notice = parallel_turn_notice(&room, Some("u1"), &AgentType::Ollama, &scheduled);
        assert!(notice.contains("Votre alias n'y figure pas"), "{notice}");

        let english = independent_sibling_notice(
            "en",
            "@opencode",
            &ParallelTurnRole {
                own: "@codex",
                principal: "@opencode",
                excerpt: Some("judge @codex"),
            },
        );
        assert!(english.contains("You are @codex in this room."));
        assert!(english.contains("addressed first to @opencode"));
        assert!(english.contains("Passage naming you: \"judge @codex\""));
        assert!(english.contains("without taking over @opencode's role"));
        assert!(!english.contains("Reply directly to the user"));
    }

    #[test]
    fn naming_excerpt_matches_whole_aliases_and_stays_bounded() {
        assert_eq!(
            excerpt_naming("Salut.\n@Codex, relisez ceci ! Merci", "@codex").as_deref(),
            Some("@Codex, relisez ceci !")
        );
        assert_eq!(excerpt_naming("@codexbis et me@codex", "@codex"), None);
        assert_eq!(
            excerpt_naming("@codex d'abord. Puis rien. Enfin @codex.", "@codex").as_deref(),
            Some("@codex d'abord. … Enfin @codex.")
        );
        let long = format!("@codex {}", "é".repeat(500));
        let excerpt = excerpt_naming(&long, "@codex").expect("named");
        assert_eq!(excerpt.chars().count(), 301);
        assert!(excerpt.ends_with('…'));
    }

    #[test]
    fn a_handoff_trigger_finds_the_user_message_it_descends_from() {
        let mut room = joke_contest_room();
        room.messages.push(
            serde_json::from_value(serde_json::json!({
                "id": "a-judge",
                "role": "Agent",
                "content": "@codex, à vous.",
                "agent_type": "OpenCode",
                "timestamp": "2026-10-10T12:26:00Z",
                "reply_to_message_id": "u1"
            }))
            .expect("valid message"),
        );
        let root = root_user_message(&room, Some("a-judge")).expect("root");
        assert_eq!(root.id, "u1");
        assert!(root_user_message(&room, Some("missing")).is_none());
    }

    fn message(id: &str, role: &str, reply_to: Option<&str>) -> crate::models::DiscussionMessage {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "role": role,
            "content": format!("contenu {id}"),
            "agent_type": if role == "User" { None } else { Some("Codex") },
            "timestamp": "2026-10-10T12:00:00Z",
            "reply_to_message_id": reply_to
        }))
        .expect("valid message")
    }

    #[test]
    fn frozen_view_keeps_the_whole_thread_under_the_trigger() {
        let mut room = joke_contest_room();
        room.messages = vec![
            message("u0", "User", None),
            message("a-old", "Agent", Some("u0")),
            message("u1", "User", None),
            message("a-judge", "Agent", Some("u1")),
            message("a-joke", "Agent", Some("a-judge")),
            message("trace", "System", Some("a-judge")),
            message("a-verdict", "Agent", Some("a-joke")),
            message("a-elsewhere", "Agent", Some("a-old")),
            message("orphan", "Agent", None),
            message("u2", "User", None),
            message("a-later", "Agent", Some("u2")),
        ];
        let snapshot = discussion_at_dispatch_trigger(&room, Some("u1"));
        let ids = snapshot
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(
            ids,
            ["u0", "a-old", "u1", "a-judge", "a-joke", "a-verdict"],
            "descendants of the trigger only, in transcript order"
        );
        assert_eq!(snapshot.message_count, 6);
    }

    #[test]
    fn frozen_view_bounds_deep_replies_but_keeps_every_direct_one() {
        let mut room = joke_contest_room();
        let mut messages = vec![
            message("u1", "User", None),
            message("a-direct", "Agent", Some("u1")),
        ];
        let mut parent = "a-direct".to_string();
        for depth in 0..MAX_THREAD_DESCENDANTS + 6 {
            let id = format!("a-deep-{depth}");
            messages.push(message(&id, "Agent", Some(&parent)));
            parent = id;
        }
        messages.push(message("a-direct-2", "Agent", Some("u1")));
        room.messages = messages;

        let snapshot = discussion_at_dispatch_trigger(&room, Some("u1"));
        let ids = snapshot
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(ids.len(), 1 + 2 + MAX_THREAD_DESCENDANTS);
        assert!(ids.contains(&"a-direct") && ids.contains(&"a-direct-2"));
        assert!(
            !ids.contains(&"a-deep-5"),
            "oldest deep replies are dropped"
        );
        assert!(ids.contains(&"a-deep-6"));
        assert!(ids.contains(&format!("a-deep-{}", MAX_THREAD_DESCENDANTS + 5).as_str()));

        // A single oversized deep reply stops the deeper part, not the direct ones.
        let last = room.messages.len() - 2;
        room.messages[last].content = "x".repeat(super::MAX_THREAD_DESCENDANT_BYTES + 1);
        let snapshot = discussion_at_dispatch_trigger(&room, Some("u1"));
        let ids = snapshot
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["u1", "a-direct", "a-direct-2"]);
    }

    #[test]
    fn quick_prompt_dispatch_uses_snapshot_provenance_after_prompt_mutation_and_deletion() {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory database");
        crate::db::migrations::run(&conn).expect("schema");
        let key = [7_u8; 32];
        let now = chrono::Utc::now().to_rfc3339();
        let launch_variables = serde_json::json!([{
            "name": "__kronn_template_env__API_TOKEN",
            "label": "ordinary",
            "placeholder": "",
            "required": true,
            "source": "UserInput",
            "allow_manual_override": false
        }])
        .to_string();
        conn.execute(
            "INSERT INTO quick_prompts
             (id, name, icon, prompt_template, variables_json, agent, created_at, updated_at)
             VALUES ('qp-before-mutation', 'Before mutation', 'x', 'unused', ?1, 'Codex', ?2, ?2)",
            rusqlite::params![launch_variables, now],
        )
        .expect("Quick Prompt at launch");
        let values = std::collections::HashMap::from([
            (
                "__kronn_template_env__API_TOKEN".to_string(),
                "ordinary".to_string(),
            ),
            (
                "__kronn_template_env__API_TOKEN#2".to_string(),
                "environment".to_string(),
            ),
        ]);
        let provenance = vec![
            VariableProvenance {
                name: "__kronn_template_env__API_TOKEN".to_string(),
                source: PromptVariableSource::UserInput,
                source_ref: None,
                effective_source_ref: "user_input".to_string(),
                overridden: false,
            },
            VariableProvenance {
                name: "__kronn_template_env__API_TOKEN#2".to_string(),
                source: PromptVariableSource::ProjectEnv,
                source_ref: Some("<env.API_TOKEN>".to_string()),
                effective_source_ref: "mcp_config:cfg:<env.API_TOKEN>".to_string(),
                overridden: false,
            },
        ];
        crate::db::execution_variable_snapshots::insert(
            &conn,
            crate::db::execution_variable_snapshots::NewSnapshot {
                run_kind: "quick_prompt",
                run_id: "discussion-after-delete",
                project_id: None,
                environment_ref: "project_mcp_configs",
                resolved_at: chrono::Utc::now(),
                retention_days: 30,
                expires_at: None,
                values: &values,
                provenance: &provenance,
            },
            &key,
        )
        .expect("launch-time snapshot");
        // The launch declaration made the synthetic name end in `#2`.  A later
        // edit removes that declaration, so reading this mutable QP at dispatch
        // would instead look for the unsuffixed value and leave env placeholders.
        conn.execute(
            "UPDATE quick_prompts SET variables_json='[]' WHERE id='qp-before-mutation'",
            [],
        )
        .expect("mutate Quick Prompt after launch");

        let (values, provenance) =
            load_quick_prompt_snapshot(&conn, "discussion-after-delete", None, &key)
                .expect("load snapshot after mutation")
                .expect("snapshot remains after the Quick Prompt is edited");
        assert_eq!(
            crate::models::render_quick_prompt_template_from_snapshot(
                "{{__kronn_template_env__API_TOKEN}} {{env.API_TOKEN}} <env.API_TOKEN>",
                &values,
                &provenance,
            ),
            "ordinary environment environment"
        );

        crate::db::quick_prompts::delete_quick_prompt(&conn, "qp-before-mutation")
            .expect("delete Quick Prompt after launch");

        let (values, provenance) =
            load_quick_prompt_snapshot(&conn, "discussion-after-delete", None, &key)
                .expect("load snapshot")
                .expect("snapshot remains after the Quick Prompt is deleted");
        assert_eq!(
            crate::models::render_quick_prompt_template_from_snapshot(
                "{{__kronn_template_env__API_TOKEN}} {{env.API_TOKEN}} <env.API_TOKEN>",
                &values,
                &provenance,
            ),
            "ordinary environment environment"
        );
    }

    #[test]
    fn quick_prompt_snapshot_lookup_keeps_batch_compare_and_workflow_parent_paths() {
        let conn = rusqlite::Connection::open_in_memory().expect("in-memory database");
        crate::db::migrations::run(&conn).expect("schema");
        let key = [8_u8; 32];
        let insert_snapshot = |kind: &str, run_id: &str, value: &str| {
            let values =
                std::collections::HashMap::from([("source".to_string(), value.to_string())]);
            crate::db::execution_variable_snapshots::insert(
                &conn,
                crate::db::execution_variable_snapshots::NewSnapshot {
                    run_kind: kind,
                    run_id,
                    project_id: None,
                    environment_ref: "project_mcp_configs",
                    resolved_at: chrono::Utc::now(),
                    retention_days: 30,
                    expires_at: None,
                    values: &values,
                    provenance: &[],
                },
                &key,
            )
            .expect("snapshot");
        };

        insert_snapshot("quick_prompt_batch_item", "batch-discussion", "batch");
        let (values, _) = load_quick_prompt_snapshot(&conn, "batch-discussion", None, &key)
            .expect("load batch snapshot")
            .expect("batch snapshot");
        assert_eq!(values.get("source"), Some(&"batch".to_string()));

        insert_snapshot("quick_prompt_compare", "compare-run", "compare");
        let (values, _) =
            load_quick_prompt_snapshot(&conn, "compare-discussion", Some("compare-run"), &key)
                .expect("load comparison snapshot")
                .expect("comparison snapshot");
        assert_eq!(values.get("source"), Some(&"compare".to_string()));

        let now = chrono::Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO workflows
             (id, name, trigger_json, steps_json, actions_json, safety_json, enabled, created_at, updated_at)
             VALUES ('workflow-for-snapshot', 'Workflow', '{}', '[]', '[]', '{}', 1, ?1, ?1)",
            [&now],
        )
        .expect("workflow");
        conn.execute(
            "INSERT INTO workflow_runs
             (id, workflow_id, status, step_results_json, started_at)
             VALUES ('workflow-parent', 'workflow-for-snapshot', 'Running', '[]', ?1)",
            [&now],
        )
        .expect("parent run");
        conn.execute(
            "INSERT INTO workflow_runs
             (id, workflow_id, status, step_results_json, started_at, parent_run_id)
             VALUES ('workflow-child', 'workflow-for-snapshot', 'Running', '[]', ?1, 'workflow-parent')",
            [&now],
        )
        .expect("child run");
        insert_snapshot("workflow", "workflow-parent", "parent");

        let (values, _) =
            load_quick_prompt_snapshot(&conn, "child-discussion", Some("workflow-child"), &key)
                .expect("load parent workflow snapshot")
                .expect("parent workflow snapshot");
        assert_eq!(values.get("source"), Some(&"parent".to_string()));
    }
}

pub(crate) async fn make_agent_stream_tracked(
    state: AppState,
    discussion_id: String,
    agent_override: Option<AgentType>,
    tier_override: Option<crate::models::ModelTier>,
    dispatch_job_id: String,
) -> (
    Sse<SseStream>,
    tokio::sync::oneshot::Receiver<AgentExecutionOutcome>,
) {
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let stream = make_agent_stream_inner(
        state,
        discussion_id,
        agent_override,
        tier_override,
        Some(dispatch_job_id),
        None,
        Some(completion_tx),
    )
    .await;
    (stream, completion_rx)
}

pub(crate) async fn make_agent_stream_tracked_with_initial_event(
    state: AppState,
    discussion_id: String,
    agent_override: Option<AgentType>,
    tier_override: Option<crate::models::ModelTier>,
    dispatch_job_id: String,
    initial_event: Event,
) -> (
    Sse<SseStream>,
    tokio::sync::oneshot::Receiver<AgentExecutionOutcome>,
) {
    let (completion_tx, completion_rx) = tokio::sync::oneshot::channel();
    let stream = make_agent_stream_inner(
        state,
        discussion_id,
        agent_override,
        tier_override,
        Some(dispatch_job_id),
        Some(initial_event),
        Some(completion_tx),
    )
    .await;
    (stream, completion_rx)
}

fn prepend_initial_event(stream: SseStream, initial_event: Option<Event>) -> SseStream {
    match initial_event {
        Some(event) => {
            Box::pin(futures::stream::once(async move { Ok::<_, Infallible>(event) }).chain(stream))
        }
        None => stream,
    }
}

/// KT-2012 — whether a turn runs on the discussion's own agent and connection,
/// the only target the discussion's exact model belongs to. A mention or a
/// second participant runs on another agent; a mentioned connection is named by
/// the dispatch and differs from the discussion's. A turn that only inherits the
/// discussion's connection (`dispatch_connection_id` absent) is its own.
pub(crate) fn turn_runs_on_discussion_target(
    discussion_agent: &AgentType,
    discussion_connection_id: Option<&str>,
    turn_agent: &AgentType,
    dispatch_connection_id: Option<&str>,
) -> bool {
    turn_agent == discussion_agent
        && dispatch_connection_id
            .is_none_or(|connection| Some(connection) == discussion_connection_id)
}

/// KT-1993 — the exact model a turn runs on, before the connection's tier map
/// (which applies only when this returns `None`). Highest first: a fallback pin
/// (a turn continued on a fallback runs on the link's own model, KT-1518); a
/// per-message tier override, which drops the discussion's exact model; the
/// discussion's exact model, only for a turn of the discussion's own agent and
/// connection (`own_turn`, KT-2012); otherwise `None`, so the tier decides.
pub(crate) fn turn_exact_model(
    discussion_model: Option<&str>,
    own_turn: bool,
    tier_override: Option<ModelTier>,
    fallback_pin: Option<&crate::core::agent_fallback::Pin>,
) -> Option<String> {
    match fallback_pin {
        Some(pin) => pin.model.clone(),
        None if tier_override.is_some() || !own_turn => None,
        None => discussion_model.map(str::to_string),
    }
}

/// KT-2012 — the model a turn is asked to run, before the CLI's own tier map:
/// [`turn_exact_model`], else the model the turn's own connection maps to its
/// mode (the per-message mode, else the discussion's).
pub(crate) fn resolve_turn_model(
    disc: &Discussion,
    turn_agent: &AgentType,
    dispatch_connection_id: Option<&str>,
    turn_connection: Option<&ExternalApiConnection>,
    tier_override: Option<ModelTier>,
    fallback_pin: Option<&crate::core::agent_fallback::Pin>,
) -> Option<String> {
    let own_turn = turn_runs_on_discussion_target(
        &disc.agent,
        disc.connection_id.as_deref(),
        turn_agent,
        dispatch_connection_id,
    );
    let tier = tier_override.unwrap_or(disc.tier);
    turn_exact_model(disc.model.as_deref(), own_turn, tier_override, fallback_pin).or_else(|| {
        turn_connection
            .and_then(|connection| crate::http_transport::connection_tier_model(connection, tier))
    })
}

/// Freeze the conversational view at the message that owns this dispatch.
///
/// Plural targets are executed one at a time inside a discussion so their
/// file operations cannot race. A responder sees the completed agent thread
/// under the trigger (direct replies and their descendants) so it can
/// complement it, but never later User turns or unrelated branches. The
/// durable transcript itself remains untouched.
pub(crate) fn discussion_at_dispatch_trigger(
    disc: &Discussion,
    trigger_message_id: Option<&str>,
) -> Discussion {
    let Some(trigger_message_id) = trigger_message_id else {
        return disc.clone();
    };
    let Some(trigger_index) = disc
        .messages
        .iter()
        .position(|message| message.id == trigger_message_id)
    else {
        return disc.clone();
    };
    if trigger_index + 1 >= disc.messages.len() {
        return disc.clone();
    }

    let mut snapshot = disc.clone();
    let trigger = &disc.messages[trigger_index];
    snapshot.messages = if matches!(trigger.role, MessageRole::User) {
        let later = &disc.messages[trigger_index + 1..];
        let keep = thread_under_trigger(later, trigger_message_id);
        disc.messages[..=trigger_index]
            .iter()
            .chain(
                later
                    .iter()
                    .zip(keep)
                    .filter_map(|(message, kept)| kept.then_some(message)),
            )
            .cloned()
            .collect()
    } else {
        disc.messages[..=trigger_index].to_vec()
    };
    snapshot.message_count = snapshot.messages.len() as u32;
    snapshot.non_system_message_count = snapshot
        .messages
        .iter()
        .filter(|message| message.counts_as_unread())
        .count() as u32;
    // A summary may have been refreshed after this dispatch was accepted.
    // Keeping it could leak sibling/later turns even though the raw messages
    // were truncated, so the bounded prompt uses raw pre-trigger history.
    snapshot.summary_cache = None;
    snapshot.summary_up_to_msg_idx = None;
    snapshot
}

/// Bounds on the replies deeper than the trigger's direct ones; direct replies
/// are always kept, as there is at most one per scheduled agent.
const MAX_THREAD_DESCENDANTS: usize = 24;
const MAX_THREAD_DESCENDANT_BYTES: usize = 24_000;

/// Which of `later` belong to the agent thread under the trigger. Later User
/// turns and unrelated branches stay out; deeper replies are kept newest first
/// within the bounds.
fn thread_under_trigger(later: &[DiscussionMessage], trigger_message_id: &str) -> Vec<bool> {
    let mut thread_ids = std::collections::HashSet::from([trigger_message_id]);
    let mut keep = vec![false; later.len()];
    let mut deeper = Vec::new();
    for (index, message) in later.iter().enumerate() {
        if !matches!(message.role, MessageRole::Agent)
            || !matches!(message.channel, MessageChannel::Main)
        {
            continue;
        }
        let Some(parent) = message.reply_to_message_id.as_deref() else {
            continue;
        };
        if !thread_ids.contains(parent) {
            continue;
        }
        thread_ids.insert(message.id.as_str());
        if parent == trigger_message_id {
            keep[index] = true;
        } else {
            deeper.push(index);
        }
    }
    let mut bytes = 0;
    for index in deeper.into_iter().rev().take(MAX_THREAD_DESCENDANTS) {
        bytes += later[index].content.len();
        if bytes > MAX_THREAD_DESCENDANT_BYTES {
            break;
        }
        keep[index] = true;
    }
    keep
}

/// Who a parallel responder is in the room and what the human asked of it.
struct ParallelTurnRole<'a> {
    own: &'a str,
    principal: &'a str,
    /// The passage of the user message that names `own`, if any.
    excerpt: Option<&'a str>,
}

fn independent_sibling_notice(language: &str, aliases: &str, role: &ParallelTurnRole) -> String {
    if aliases.is_empty() {
        return String::new();
    }
    let ParallelTurnRole {
        own,
        principal,
        excerpt,
    } = *role;
    let is_principal = own == principal;
    match language {
        "fr" => {
            let identity = if is_principal {
                format!("Vous êtes {own} dans cette room, destinataire principal de ce message.")
            } else {
                format!("Vous êtes {own} dans cette room. Ce message vise d'abord {principal}.")
            };
            let named = match excerpt {
                Some(excerpt) => format!(" Passage qui vous nomme : « {excerpt} »."),
                None => " Votre alias n'y figure pas : on vous a ajouté comme destinataire.".into(),
            };
            let own_role = if is_principal {
                String::new()
            } else {
                format!(", sans prendre celui de {principal} ni parler en son nom")
            };
            format!(
                "--- Réponses multi-agents complémentaires ---\n\
                 {identity}{named}\n\
                 Les agents suivants ont chacun un tour déjà programmé pour ce même message : {aliases}. \
                 Les réponses déjà terminées sont visibles dans le contexte. Répondez dans votre propre \
                 rôle, tel que le message le définit pour vous{own_role}, et complétez utilement les \
                 autres réponses sans lancer de débat automatique. Vous pouvez répondre brièvement à une \
                 demande concrète d'un autre agent, mais ne le relancez pas.\n\n"
            )
        }
        "es" => {
            let identity = if is_principal {
                format!("Eres {own} en esta sala, destinatario principal de este mensaje.")
            } else {
                format!("Eres {own} en esta sala. Este mensaje se dirige ante todo a {principal}.")
            };
            let named = match excerpt {
                Some(excerpt) => format!(" Pasaje que te nombra: «{excerpt}»."),
                None => " Tu alias no aparece: se te añadió como destinatario.".into(),
            };
            let own_role = if is_principal {
                String::new()
            } else {
                format!(", sin asumir el de {principal} ni hablar en su nombre")
            };
            format!(
                "--- Respuestas multiagente complementarias ---\n\
                 {identity}{named}\n\
                 Cada uno de estos agentes ya tiene un turno programado para el mismo mensaje: {aliases}. \
                 Las respuestas ya terminadas aparecen en el contexto. Responde en tu propio papel, tal \
                 como el mensaje lo define para ti{own_role}, y complementa de forma útil las demás \
                 respuestas sin iniciar un debate automático. Puedes responder brevemente a una \
                 petición concreta de otro agente, pero no vuelvas a iniciarlo.\n\n"
            )
        }
        "zh" => {
            let identity = if is_principal {
                format!("你在此讨论室中是 {own}，也是这条消息的主要对象。")
            } else {
                format!("你在此讨论室中是 {own}。这条消息首先是发给 {principal} 的。")
            };
            let named = match excerpt {
                Some(excerpt) => format!("提到你的段落：「{excerpt}」。"),
                None => "消息中没有你的别名：你是被添加为接收者的。".into(),
            };
            let own_role = if is_principal {
                String::new()
            } else {
                format!("，不要承担 {principal} 的角色，也不要代其发言")
            };
            format!(
                "--- 多智能体互补回复 ---\n\
                 {identity}{named}\n\
                 以下智能体都已为同一条消息安排了一次回复：{aliases}。已完成的回复会显示在上下文中。\
                 请按消息为你设定的角色作答{own_role}，为其他回复提供有价值的补充，不要自动展开辩论。\
                 你可以简短回应另一个智能体的具体请求，但不要再次启动它。\n\n"
            )
        }
        _ => {
            let identity = if is_principal {
                format!("You are {own} in this room, the main addressee of this message.")
            } else {
                format!(
                    "You are {own} in this room. This message is addressed first to {principal}."
                )
            };
            let named = match excerpt {
                Some(excerpt) => format!(" Passage naming you: \"{excerpt}\"."),
                None => " Your alias does not appear in it: you were added as a recipient.".into(),
            };
            let own_role = if is_principal {
                String::new()
            } else {
                format!(", without taking over {principal}'s role or speaking for it")
            };
            format!(
                "--- Complementary multi-agent replies ---\n\
                 {identity}{named}\n\
                 Each of these agents already has one turn scheduled for the same message: {aliases}. \
                 Completed replies are visible in the context. Answer in your own role, as the message \
                 defines it for you{own_role}, and add useful complementary points without starting \
                 an automatic debate. You may briefly answer a concrete request from another agent, \
                 but do not launch it again.\n\n"
            )
        }
    }
}

/// The notice for an agent sharing this root User turn with others: who it is,
/// who the message is addressed to first (the first target), and the passage
/// that names it. Empty when the agent answers alone.
fn parallel_turn_notice(
    disc: &Discussion,
    trigger_message_id: Option<&str>,
    agent_type: &AgentType,
    scheduled_agents: &[AgentType],
) -> String {
    let sibling_aliases = scheduled_agents
        .iter()
        .filter(|agent| *agent != agent_type)
        .filter_map(agent_alias)
        .collect::<Vec<_>>()
        .join(", ");
    if sibling_aliases.is_empty() {
        return String::new();
    }
    let own = room_handle(agent_type);
    let principal = room_handle(scheduled_agents.first().unwrap_or(agent_type));
    let excerpt = root_user_message(disc, trigger_message_id)
        .and_then(|root| excerpt_naming(&root.content, &own));
    independent_sibling_notice(
        &disc.language,
        &sibling_aliases,
        &ParallelTurnRole {
            own: &own,
            principal: &principal,
            excerpt: excerpt.as_deref(),
        },
    )
}

/// KT-1201 — a punctual agent spawned in a room where a CLI of its provider is
/// joined read that session's turns as its own and spoke as the lane lead.
/// State that it is a one-off agent, distinct from those sessions.
fn punctual_identity_notice(
    language: &str,
    own: &str,
    principal: &str,
    same_provider_cli: &[String],
) -> String {
    let aliases = same_provider_cli.join(", ");
    match language {
        "fr" => {
            let cli = if aliases.is_empty() {
                String::new()
            } else {
                format!(
                    "Vous n'êtes PAS la session CLI jointe {aliases}, même si elle a le même fournisseur que vous : ses messages, étiquetés à son alias, ne sont pas les vôtres. "
                )
            };
            format!(
                "--- Votre identité ---\nVous êtes {own}, un agent ponctuel lancé pour ce seul tour ; l'agent de la discussion est {principal}. {cli}Parlez uniquement en votre nom : ne reprenez ni le rôle, ni le plan, ni les engagements d'un autre participant, et ne présentez pas comme décidé ce qui n'est que proposé.\n\n"
            )
        }
        "es" => {
            let cli = if aliases.is_empty() {
                String::new()
            } else {
                format!(
                    "NO eres la sesión CLI unida {aliases}, aunque tenga tu mismo proveedor: sus mensajes, etiquetados con su alias, no son tuyos. "
                )
            };
            format!(
                "--- Tu identidad ---\nEres {own}, un agente puntual lanzado solo para este turno; el agente de la conversación es {principal}. {cli}Habla solo en tu nombre: no asumas el rol, el plan ni los compromisos de otro participante, y no presentes como decidido lo que solo está propuesto.\n\n"
            )
        }
        _ => {
            let cli = if aliases.is_empty() {
                String::new()
            } else {
                format!(
                    "You are NOT the joined CLI session {aliases}, even though it shares your provider: its turns, labelled with its alias, are not yours. "
                )
            };
            format!(
                "--- Your identity ---\nYou are {own}, a one-off agent launched for this turn only; the discussion agent is {principal}. {cli}Speak only for yourself: do not take over another participant's role, plan or commitments, and do not present a proposal as a confirmed decision.\n\n"
            )
        }
    }
}

/// The agent's handle in the room: its `@alias`, or its display name when it
/// has none.
fn room_handle(agent: &AgentType) -> String {
    agent_alias(agent)
        .map(str::to_string)
        .unwrap_or_else(|| crate::api::disc_helpers::agent_display_name(agent))
}

/// The User message a dispatch descends from: the trigger itself, or the end of
/// its reply chain, or else the latest User message before it.
fn root_user_message<'a>(
    disc: &'a Discussion,
    trigger_message_id: Option<&str>,
) -> Option<&'a DiscussionMessage> {
    let trigger_index = disc
        .messages
        .iter()
        .position(|message| Some(message.id.as_str()) == trigger_message_id)?;
    let mut current = &disc.messages[trigger_index];
    for _ in 0..disc.messages.len() {
        if matches!(current.role, MessageRole::User) {
            return Some(current);
        }
        let Some(parent) = current
            .reply_to_message_id
            .as_deref()
            .and_then(|parent| disc.messages.iter().find(|message| message.id == parent))
        else {
            break;
        };
        current = parent;
    }
    disc.messages[..trigger_index]
        .iter()
        .rev()
        .find(|message| matches!(message.role, MessageRole::User))
}

const MAX_NAMING_EXCERPT_CHARS: usize = 300;

/// The sentences of `content` that mention `alias`, joined and bounded.
fn excerpt_naming(content: &str, alias: &str) -> Option<String> {
    let mut sentences = Vec::new();
    for line in content.lines() {
        let mut start = 0;
        let mut chars = line.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            let ends_sentence = matches!(ch, '.' | '!' | '?')
                && chars.peek().is_none_or(|(_, next)| next.is_whitespace());
            if ends_sentence {
                let end = index + ch.len_utf8();
                sentences.push(&line[start..end]);
                start = end;
            }
        }
        sentences.push(&line[start..]);
    }
    let naming = sentences
        .into_iter()
        .map(str::trim)
        .filter(|sentence| mentions_alias(sentence, alias))
        .collect::<Vec<_>>()
        .join(" … ");
    if naming.is_empty() {
        return None;
    }
    if naming.chars().count() <= MAX_NAMING_EXCERPT_CHARS {
        return Some(naming);
    }
    let mut bounded = naming
        .chars()
        .take(MAX_NAMING_EXCERPT_CHARS)
        .collect::<String>();
    bounded.push('…');
    Some(bounded)
}

/// `@codex` in "@codex," but not in "@codexbis" nor in "me@codex".
fn mentions_alias(text: &str, alias: &str) -> bool {
    let text = text.to_lowercase();
    let alias = alias.to_lowercase();
    let is_word = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '-';
    text.match_indices(&alias).any(|(index, _)| {
        let before = text[..index].chars().next_back();
        let after = text[index + alias.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// The messages written since the agent last saw the discussion.
///
/// `None` means "no trustworthy delta exists", and the caller must send the
/// full history. Two distinct cases return it, both on purpose:
///   - the marker is gone: the history no longer matches what the agent was
///     shown (edited, pruned, rebuilt), so any slice would be a guess;
///   - nothing follows it: there is nothing to say, and resuming would send an
///     empty turn.
///
/// Everything after the marker is returned, never just the last message: in a
/// room, the human or another agent routinely writes between two turns of the
/// same agent, and dropping that would be an invisible loss.
fn messages_not_yet_seen(
    messages: &[crate::models::DiscussionMessage],
    last_seen: &str,
) -> Option<Vec<crate::models::DiscussionMessage>> {
    let position = messages
        .iter()
        .position(|message| message.id == last_seen)?;
    let unseen = &messages[position + 1..];
    (!unseen.is_empty()).then(|| unseen.to_vec())
}

/// Decide whether this turn can continue the CLI's own conversation.
///
/// Kronn's default sends the ordinary bounded discussion prompt. When the
/// runtime still holds a proven conversation, the turn can instead carry only
/// the retained messages it has not seen. This reduces repeated input, but
/// does not establish any provider's caching or billing behavior.
///
/// Returns the prompt to send and, when resuming, the conversation to resume.
/// The two travel together on purpose: a delta prompt WITHOUT `--resume` loses
/// the history, and a full prompt WITH `--resume` states it twice. Every path
/// that cannot prove both is right returns the full prompt and no id.
/// Which connection a reply dispatches through: the one its dispatch job
/// carries, else the discussion's durable sticky target. The job wins so an
/// explicit one-off target (a mention, a retry against another connection)
/// is never silently replaced by the room's default.
/// What a connection whose target does not match the agent being started means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionMismatch {
    /// The job itself named this connection. A job that names a connection
    /// serving another agent is inconsistent, and starting it anyway would run
    /// the turn on something the caller did not ask for.
    Refuse,
    /// The connection was only inherited from the room. The room's sticky
    /// connection describes the room's EXTERNAL agent (KT-545); a sibling
    /// explicitly targeting a native CLI is not that agent, so the room's
    /// connection says nothing about it — absent, not wrong.
    ///
    /// Treating it as wrong refused the start of every native agent mentioned
    /// alongside an external one: mention @openrouter, @claudecode and
    /// @opencode on one message and only OpenRouter ever ran.
    Ignore,
}

pub(crate) fn connection_mismatch(inherited: bool) -> ConnectionMismatch {
    if inherited {
        ConnectionMismatch::Ignore
    } else {
        ConnectionMismatch::Refuse
    }
}

pub fn effective_connection_id<'a>(
    dispatch: Option<&'a String>,
    discussion: Option<&'a String>,
) -> Option<&'a String> {
    dispatch.or(discussion)
}

#[allow(clippy::too_many_arguments)]
async fn resume_with_delta_if_possible(
    store: &runner::AcpSessionStore,
    agent_type: &AgentType,
    work_dir: Option<&str>,
    project_path: &str,
    prompt_disc: &crate::models::Discussion,
    extra_context_len: usize,
    full_prompt: String,
    is_task_worker: bool,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<crate::models::SessionContinuity>,
) {
    use crate::models::{SessionContinuity, SessionContinuityReason as Reason};
    let checkpoint = prompt_disc
        .messages
        .last()
        .map(|message| message.id.clone());
    // A task worker opens on a fresh worktree with the task as its first turn.
    // Resuming a room's conversation there would hand it a history it has no
    // business seeing — and the runner refuses the id anyway, which would
    // leave the delta prompt travelling alone.
    let native_acp = runner::AcpSessionStore::tracks_native_delta(agent_type);
    // An enabled Claude/Codex adapter owns an ACP session too.  It must use
    // its adapter runtime key and the same proven delta/id pair; the old
    // direct-CLI key is not interchangeable with it.
    let adapted_acp = matches!(
        crate::acp::resolve_acp_route(agent_type),
        crate::acp::AcpProductionRoute::AdaptedAcp
    );
    let acp_delta = native_acp || adapted_acp;
    let cli_print = runner::AcpSessionStore::tracks_cli_print(agent_type);
    // Runtimes that never resume have nothing worth recording per turn.
    if is_task_worker || (!acp_delta && !cli_print) {
        return (full_prompt, None, checkpoint, None);
    }
    let fresh = |reason| Some(SessionContinuity::new_because(reason));
    let Ok(scope) = runner::resolve_agent_work_dir(work_dir, project_path) else {
        return (full_prompt, None, checkpoint, fresh(Reason::ScopeChanged));
    };
    let completed = match store
        .load_completed_checkpoint(agent_type, &scope, !acp_delta)
        .await
    {
        Ok(Some(completed)) => completed,
        Ok(None) => {
            let reason = store
                .explain_missing_checkpoint(agent_type, &scope, !acp_delta)
                .await;
            return (full_prompt, None, checkpoint, fresh(reason));
        }
        Err(_) => {
            return (
                full_prompt,
                None,
                checkpoint,
                fresh(Reason::StoreUnavailable),
            )
        }
    };
    let conversation_id = completed.conversation_id;
    // Claude can probe its own `--print --resume` session before shrinking the
    // prompt: `conversation_id` there names a `<id>.jsonl` file under
    // `~/.claude/projects/...`. An ACP id (`acp_delta`) is not probed here: it
    // comes from the runtime key (`claude_cli_adapter_v1`/`opencode_acp_v1`)
    // and its transport answers for it at `session/resume` — the Claude
    // adapter probes that same store, a native agent reports SessionNotFound.
    // On that safe absence the runner starts a fresh session and sends it
    // `native_acp_full_prompt`, the full history, instead of this delta
    // (`run_acp_session`'s `fallback_prompt`).
    if cli_print && !acp_delta && !runner::cli_print_session_is_resumable(&scope, &conversation_id)
    {
        return (full_prompt, None, checkpoint, fresh(Reason::SessionExpired));
    }
    let Some(mut unseen) =
        messages_not_yet_seen(&prompt_disc.messages, &completed.input_message_id)
    else {
        // The marker is gone (history rebuilt) or nothing follows it.
        let reason = if prompt_disc
            .messages
            .iter()
            .any(|message| message.id == completed.input_message_id)
        {
            Reason::NothingNew
        } else {
            Reason::HistoryChanged
        };
        return (full_prompt, None, checkpoint, fresh(reason));
    };
    // Only the exact durable response of the completed turn is already in the
    // provider's conversation. Never skip every message by this agent: a
    // different CLI of the same provider may have written in the interval.
    if !unseen
        .iter()
        .any(|message| message.id == completed.output_message_id)
    {
        return (full_prompt, None, checkpoint, fresh(Reason::HistoryChanged));
    }
    unseen.retain(|message| message.id != completed.output_message_id);
    if unseen.is_empty() {
        return (full_prompt, None, checkpoint, fresh(Reason::NothingNew));
    }
    let mut delta_disc = prompt_disc.clone();
    delta_disc.messages = unseen;
    let delta_prompt = crate::api::disc_prompts::build_agent_delta_prompt(
        &delta_disc,
        agent_type,
        extra_context_len,
    );
    // A delta that saves nothing is not worth the divergence risk it carries.
    if delta_prompt.len() >= full_prompt.len() {
        return (
            full_prompt,
            None,
            checkpoint,
            fresh(Reason::DeltaNotSmaller),
        );
    }
    tracing::debug!(
        conversation_id = %conversation_id,
        saved_bytes = full_prompt.len() - delta_prompt.len(),
        "resuming the CLI conversation instead of replaying the discussion"
    );
    (
        delta_prompt,
        Some(conversation_id),
        checkpoint,
        Some(SessionContinuity::resumed()),
    )
}

/// What the reply records once the runtime answered: a refused resume (the
/// runtime fell back to the full history) overrides the plan made before the
/// launch, which could only say "resumed" or "new".
fn settle_turn_continuity(
    resume_fallback: Option<crate::models::SessionContinuityReason>,
    planned: Option<crate::models::SessionContinuity>,
) -> Option<crate::models::SessionContinuity> {
    resume_fallback
        .map(crate::models::SessionContinuity::fallback_because)
        .or(planned)
}

/// What an HTTP agent needs to deliver a discussion's images (KT-946): the images
/// themselves, and which models of its target the catalogue declares as able to
/// see. A catalogue that cannot be read is an empty set — "nobody said", which
/// the runner treats as "cannot see" rather than guessing.
async fn http_context_images(
    db: &crate::db::Database,
    entries: Vec<crate::core::context_files::ContextEntry>,
    runtime_target_id: String,
    language: &str,
) -> crate::agents::vision::ContextImages {
    let catalog_vision_models = if entries.is_empty() {
        Default::default()
    } else {
        db.with_read_conn(move |conn| {
            Ok(
                crate::db::model_catalog::list_for_target(conn, &runtime_target_id)?
                    .into_iter()
                    .filter(|entry| {
                        entry.capabilities.iter().any(|capability| {
                            capability
                                .eq_ignore_ascii_case(crate::agents::vision::CAPABILITY_VISION)
                        })
                    })
                    .map(|entry| entry.model_id)
                    .collect::<std::collections::HashSet<_>>(),
            )
        })
        .await
        .unwrap_or_default()
    };
    crate::agents::vision::ContextImages {
        items: entries
            .into_iter()
            .map(|entry| crate::agents::vision::ContextImage {
                id: entry.id,
                filename: entry.filename,
                path: entry.disk_path,
            })
            .collect(),
        catalog_vision_models,
        language: language.to_string(),
    }
}

pub(super) async fn make_agent_stream_inner(
    state: AppState,
    discussion_id: String,
    agent_override: Option<AgentType>,
    tier_override: Option<crate::models::ModelTier>,
    dispatch_job_id: Option<String>,
    mut initial_event: Option<Event>,
    mut completion_tx: Option<tokio::sync::oneshot::Sender<AgentExecutionOutcome>>,
) -> Sse<SseStream> {
    let tracked_dispatch = dispatch_job_id.is_some();
    let dispatch_metadata = if let Some(job_id) = dispatch_job_id.as_ref() {
        let job_id = job_id.clone();
        state
            .db
            .with_conn(move |conn| crate::db::agent_dispatch::get(conn, &job_id))
            .await
            .ok()
            .flatten()
            .map(|job| (job.trigger_message_id, job.group_id, job.connection_id))
    } else {
        let did = discussion_id.clone();
        state
            .db
            .with_read_conn(move |conn| {
                crate::db::discussions::latest_main_user_message_id(conn, &did)
            })
            .await
            .ok()
            .flatten()
            .map(|trigger| (trigger, None, None))
    };
    let dispatch_trigger_message_id = dispatch_metadata
        .as_ref()
        .map(|(trigger, _, _)| trigger.clone());
    let dispatch_group_id = dispatch_metadata
        .as_ref()
        .and_then(|(_, group, _)| group.clone());
    let dispatch_connection_id = dispatch_metadata.and_then(|(_, _, connection)| connection);
    // 0.8.5 — capture the agent-run start wallclock. The delta between
    // this and the moment we commit the Agent message gives us the
    // real reply duration in milliseconds (excludes user typing time).
    // Stored on `messages.duration_ms` for the QP-metrics aggregator.
    let run_started_at: std::time::Instant = std::time::Instant::now();

    // Extract info from DB
    let disc = state
        .db
        .with_conn({
            let did = discussion_id.clone();
            move |conn| crate::db::discussions::get_discussion(conn, &did)
        })
        .await
        .ok()
        .flatten();

    if disc.is_none() {
        finish_tracked_preflight(&mut completion_tx, "discussion not found");
        let stream: SseStream = Box::pin(futures::stream::once(async {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data("{\"error\":\"Discussion not found\"}"),
            )
        }));
        return Sse::new(prepend_initial_event(stream, initial_event.take()));
    }

    let mut disc = match disc {
        Some(d) => d,
        None => {
            finish_tracked_preflight(&mut completion_tx, "discussion not found");
            let stream: SseStream = Box::pin(futures::stream::once(async {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("error")
                        .data(serde_json::json!({ "error": "Discussion not found" }).to_string()),
                )
            }));
            return Sse::new(prepend_initial_event(stream, initial_event.take()));
        }
    };
    let agent_type = agent_override.unwrap_or_else(|| disc.agent.clone());
    // A reply with no dispatch job carries no connection (the non-dispatch
    // branch above fills it with None). The discussion holds the durable
    // sticky target for exactly this case (KT-545 DoD #4) — without this
    // fallback an ordinary reply in a room backed by an external connection
    // failed with "the selected external API connection is unavailable",
    // although the connection existed and was recorded on the discussion.
    // Whether the connection below was chosen for THIS dispatch or merely
    // inherited from the room. The two must not be treated alike on a mismatch:
    // see the `Ok(Some(_)) if inherited_connection` arm.
    let inherited_connection = dispatch_connection_id.is_none();
    let effective_connection_id =
        effective_connection_id(dispatch_connection_id.as_ref(), disc.connection_id.as_ref());
    let external_connection = if let Some(connection_id) = effective_connection_id {
        let lookup_id = connection_id.clone();
        match state
            .db
            .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &lookup_id))
            .await
        {
            Ok(Some(connection))
                if crate::db::external_api_connections::target_for_connection(&connection)
                    .agent_type
                    == agent_type =>
            {
                Some(connection)
            }
            // The room's sticky connection describes the room's EXTERNAL agent
            // (KT-545). A sibling explicitly targeting a native CLI is not that
            // agent, and the room's connection says nothing about it — so it is
            // simply absent here, not wrong.
            //
            // Treating it as wrong refused the start of every native agent
            // mentioned alongside an external one: mention @openrouter,
            // @claudecode and @opencode on one message and only OpenRouter ever
            // ran, the other two vanishing with no visible reason.
            Ok(Some(_))
                if connection_mismatch(inherited_connection) == ConnectionMismatch::Ignore =>
            {
                None
            }
            Ok(Some(_)) => {
                finish_tracked_preflight(
                    &mut completion_tx,
                    "the selected external API connection no longer matches this agent target",
                );
                let stream: SseStream = Box::pin(futures::stream::once(async move {
                    Ok::<_, Infallible>(Event::default().event("error").data(
                        serde_json::json!({
                            "error": "The selected external API connection no longer matches this agent target. Select it again."
                        })
                        .to_string(),
                    ))
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
            _ => {
                finish_tracked_preflight(
                    &mut completion_tx,
                    "the selected external API connection no longer exists",
                );
                let stream: SseStream = Box::pin(futures::stream::once(async move {
                    Ok::<_, Infallible>(Event::default().event("error").data(
                        serde_json::json!({
                            "error": "The selected external API connection no longer exists. Recreate or select it again in Settings → Agents."
                        })
                        .to_string(),
                    ))
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        }
    } else {
        None
    };
    let mut attached_handoff_agents = vec![disc.agent.clone()];
    for participant in &disc.participants {
        if !attached_handoff_agents.contains(participant) {
            attached_handoff_agents.push(participant.clone());
        }
    }
    attached_handoff_agents.retain(|agent| agent != &agent_type && agent_alias(agent).is_some());
    let auth_status = {
        let config = state.config.read().await;
        crate::agents::agent_auth_status(&agent_type, &config)
    };
    if auth_status.ready == Some(false) {
        let mut persisted_error =
            auth_required_system_message(&agent_type, &disc.language, auth_status.setup_command);
        if crate::agents::runner::requires_explicit_full_access(&agent_type)
            && !crate::core::config::saved_native_enabled(&agent_type)
        {
            persisted_error.content.push(' ');
            persisted_error.content.push_str(
                &crate::agents::runner::native_full_access_refusal_in(&agent_type, &disc.language),
            );
        }
        let safe_error = persisted_error.content.clone();
        let did = discussion_id.clone();
        if let Err(db_error) = state
            .db
            .with_conn(move |conn| {
                let inserted = crate::db::discussions::insert_message(conn, &did, &persisted_error);
                let cleared = clear_awaiting_after_terminal(conn, &did, tracked_dispatch);
                inserted.and(cleared)
            })
            .await
        {
            tracing::error!("Failed to persist agent auth preflight error: {db_error}");
        }
        let stream: SseStream = Box::pin(futures::stream::once(async move {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data(serde_json::json!({ "error": safe_error }).to_string()),
            )
        }));
        finish_tracked_preflight(
            &mut completion_tx,
            "agent authentication preflight refused the start",
        );
        return Sse::new(prepend_initial_event(stream, initial_event.take()));
    }
    let disc_tier = tier_override.unwrap_or(disc.tier);
    // 0.8.10 — explicit per-discussion model (e.g. inherited from a launching
    // Quick Prompt) wins over the tier; None → resolve from tier as before.
    // KT-1518 — a turn continued on a fallback runs on the link's own model, or
    // on the tier it already had: never on the model of the agent that was refused.
    let fallback_pin = match dispatch_job_id.clone() {
        Some(job_id) => state
            .db
            .with_read_conn(move |conn| crate::core::agent_fallback::get_pin(conn, &job_id))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    // KT-2012 — the discussion's exact model belongs to its own agent and
    // connection: a mention or a second participant resolves its own mode.
    let disc_model = resolve_turn_model(
        &disc,
        &agent_type,
        dispatch_connection_id.as_deref(),
        external_connection.as_ref(),
        tier_override,
        fallback_pin.as_ref(),
    );
    let skill_ids = disc.skill_ids.clone();
    let directive_ids = disc.directive_ids.clone();
    let profile_ids = disc.profile_ids.clone();
    // KT-923 — a skill only the project's repository holds is read from that
    // repository now, at send time: a SKILL.md edited since the last message
    // is read again, and one that cannot be is said so in the reply rather than
    // left out without a word.
    let repository_skills = crate::core::repository_skills::repository_skills_for_discussion(
        &state.db,
        disc.project_id.as_deref(),
        &skill_ids,
    )
    .await;
    let repository_skills_notice = repository_skills.notice();
    let tool_free_judge = {
        let did = discussion_id.clone();
        state
            .db
            .with_read_conn(move |conn| crate::db::compare::is_judge_discussion(conn, &did))
            .await
            .unwrap_or(false)
    };
    // KT-1540 — a worker woken in the child room of its `Interrupted`,
    // undelivered execution resumes that execution before its tools are scoped,
    // so it leaves this turn able to deliver. Anything else stays an ordinary turn.
    if let Some(woken_dispatch) = dispatch_job_id.clone() {
        let room = discussion_id.clone();
        let provider = crate::db::orchestration::agent_type_to_db(&agent_type);
        let adopting = woken_dispatch.clone();
        let adopted = match state
            .db
            .with_conn(move |conn| {
                crate::db::orchestration::adopt_woken_dispatch_for_interrupted_worker(
                    conn, &room, &provider, &adopting,
                )
            })
            .await
        {
            Ok(true) => {
                tracing::info!(
                    discussion_id,
                    "Worker woken in its room resumed its interrupted execution"
                );
                true
            }
            Ok(false) => false,
            Err(error) => {
                tracing::warn!(
                    discussion_id,
                    "Could not resume the interrupted execution of a woken worker: {error}"
                );
                false
            }
        };
        // KT-2021 — the launch hold ran before this dispatch was the execution's:
        // a previous session of the execution is looked for now.
        let previous = if adopted {
            super::runtime::previous_worker_session_alive(&state, &woken_dispatch, &discussion_id)
                .await
        } else {
            None
        };
        if let Some(previous) = previous {
            let reason = super::runtime::previous_session_alive_reason(&previous);
            if let Some(sender) = completion_tx.take() {
                let _ = sender.send(AgentExecutionOutcome::RuntimeUnavailable {
                    reason: reason.clone(),
                });
            }
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("error")
                        .data(serde_json::json!({"error":reason}).to_string()),
                )
            }));
            return Sse::new(prepend_initial_event(stream, initial_event.take()));
        }
    }
    let native_http_tools = match native_http_tools_for_discussion(
        &state,
        &discussion_id,
        &agent_type,
        dispatch_trigger_message_id.clone(),
        dispatch_job_id.clone(),
        tool_free_judge,
    )
    .await
    {
        Ok(tools) => tools,
        Err(error) => {
            tracing::error!(
                discussion_id,
                agent = ?agent_type,
                "Unable to resolve native HTTP tool scope: {error}"
            );
            finish_tracked_preflight(
                &mut completion_tx,
                "unable to resolve the native HTTP tool scope",
            );
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default().event("error").data(
                        serde_json::json!({
                            "error": "Unable to verify the agent execution scope; the run was not started"
                        })
                        .to_string(),
                    ),
                )
            }));
            return Sse::new(prepend_initial_event(stream, initial_event.take()));
        }
    };
    let cli_task_worker_context = match cli_task_worker_context(
        &state,
        &discussion_id,
        &agent_type,
        dispatch_job_id.as_deref(),
    )
    .await
    {
        Ok(context) => context,
        Err(error) => {
            tracing::error!(
                discussion_id,
                agent = ?agent_type,
                "Unable to resolve CLI task-worker delivery scope: {error}"
            );
            finish_tracked_preflight(
                &mut completion_tx,
                "unable to resolve the CLI task-worker delivery scope",
            );
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default().event("error").data(
                        serde_json::json!({
                            "error": "Unable to verify the agent execution scope; the run was not started"
                        })
                        .to_string(),
                    ),
                )
            }));
            return Sse::new(prepend_initial_event(stream, initial_event.take()));
        }
    };
    // KT-2118 — release, the launch hold and boot read an HTTP worker's launch
    // too; a lineage that does not match is no launch to record.
    let http_task_worker = if runner::is_http_chat_agent(&agent_type) {
        task_worker_context(
            &state,
            &discussion_id,
            &agent_type,
            dispatch_job_id.as_deref(),
        )
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(
                discussion_id,
                "HTTP task worker launch not recorded: {error}"
            );
            None
        })
    } else {
        None
    };
    let cli_room_agent_context = if cli_task_worker_context.is_some() {
        None
    } else {
        cli_room_agent_context(
            &state,
            &discussion_id,
            &agent_type,
            dispatch_job_id.as_deref(),
        )
        .await
    };
    let mut workspace_path = if tool_free_judge {
        None
    } else {
        disc.workspace_path.clone()
    };
    let project_path = if tool_free_judge {
        String::new()
    } else if let Some(ref pid) = disc.project_id {
        let pid = pid.clone();
        state
            .db
            .with_conn(move |conn| {
                let p = crate::db::projects::get_project(conn, &pid)?;
                Ok(p.map(|p| p.path).unwrap_or_default())
            })
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };

    // Auto re-lock: if discussion is Isolated but worktree was unlocked, re-create it.
    // KT-2209 — an Isolated discussion that never got a worktree (a batch child,
    // whose rows are inserted without one) gets its own now, before its agent
    // runs. A worktree that cannot be made refuses the run: an Isolated agent
    // never starts in the project's main checkout, nor in a scratch folder when
    // its project has none.
    if !tool_free_judge && disc.workspace_mode == "Isolated" && workspace_path.is_none() {
        {
            // Fetch project name for slug
            let pname = if let Some(ref pid) = disc.project_id {
                let pid = pid.clone();
                state
                    .db
                    .with_conn(move |conn| {
                        let p = crate::db::projects::get_project(conn, &pid)?;
                        Ok(p.map(|p| p.name).unwrap_or_default())
                    })
                    .await
                    .unwrap_or_default()
            } else {
                String::new()
            };

            // One provisioning per discussion at a time; what another dispatch
            // recorded meanwhile is read back under the lock, never made twice.
            // The provisioning runs in a task of its own, which holds the lock:
            // a dispatch dropped meanwhile (its client gone) neither frees the
            // lock while git still adds the worktree, nor leaves that worktree
            // unrecorded. The task records it or rolls it back, then lets go.
            let attached = if project_path.is_empty() {
                Err(
                    "This Isolated discussion has no project folder to make its worktree in: \
                     Kronn does not run it in another folder."
                        .to_string(),
                )
            } else {
                tokio::spawn(attach_isolated_worktree(
                    state.clone(),
                    disc.clone(),
                    project_path.clone(),
                    pname,
                ))
                .await
                .unwrap_or_else(|error| Err(format!("the worktree task failed: {error}")))
            };
            match attached {
                Ok(info) => {
                    tracing::info!(
                        "Discussion '{}' runs in its worktree {} (branch {})",
                        disc.title,
                        info.path,
                        info.branch
                    );
                    disc.worktree_branch = Some(info.branch).filter(|branch| !branch.is_empty());
                    disc.workspace_path = Some(info.path.clone());
                    workspace_path = Some(info.path);
                }
                Err(err_msg) => {
                    // Same terminal handling as the agent-start-failed arm.
                    // Persist the error and clear the enqueue-time awaiting
                    // marker. Durable dispatch settlement owns batch progress
                    // atomically with the job's terminal state.
                    persist_start_refusal(
                        &state,
                        &discussion_id,
                        &err_msg,
                        dispatch_trigger_message_id.clone(),
                        tracked_dispatch,
                    )
                    .await;
                    let stream: SseStream = Box::pin(futures::stream::once(async move {
                        Ok::<_, Infallible>(
                            Event::default()
                                .event("error")
                                .data(serde_json::json!({ "error": err_msg }).to_string()),
                        )
                    }));
                    finish_tracked_preflight(
                        &mut completion_tx,
                        "agent start refused before reaching the provider",
                    );
                    return Sse::new(prepend_initial_event(stream, initial_event.take()));
                }
            }
        }
    }

    // Without a project the agent used to run in the shared system temp dir,
    // where its files could not be told apart from anything else on the machine.
    // KT-1645 — a review whose worktree pointer is gone is refused here, by the
    // same preflight, rather than started in the project's main checkout.
    let review_worktree_lost = !tool_free_judge
        && workspace_path.is_none()
        && disc.workspace_mode == crate::core::worktree::REVIEW_WORKSPACE_MODE;
    if !tool_free_judge
        && workspace_path.is_none()
        && (project_path.is_empty() || review_worktree_lost)
    {
        let prepared = if review_worktree_lost {
            Err("this review's worktree is gone; Kronn will not run it in the project's main checkout"
                .to_string())
        } else {
            runner::discussion_scratch_dir(&discussion_id)
        };
        match prepared {
            Ok(dir) => workspace_path = Some(dir.to_string_lossy().into_owned()),
            Err(error) => {
                let content = crate::core::room_lang::RoomLang::from_code(&disc.language).pick(
                    format!("Impossible de préparer le dossier de cette discussion : {error}"),
                    format!("Unable to prepare this discussion's working directory: {error}"),
                    format!("No se pudo preparar la carpeta de esta discusión: {error}"),
                    format!("无法准备此讨论的工作目录：{error}"),
                );
                let mut message = crate::api::orchestration::orchestrator_message(
                    Uuid::new_v4().to_string(),
                    content.clone(),
                );
                message.role = MessageRole::System;
                message.kind = crate::models::MessageKind::Failure;
                message.reply_to_message_id = dispatch_trigger_message_id.clone();
                let did = discussion_id.clone();
                let job = dispatch_job_id.clone();
                if let Err(db_error) = state
                    .db
                    .with_conn(move |conn| {
                        persist_agent_start_error(
                            conn,
                            &did,
                            &message,
                            job.as_deref(),
                            tracked_dispatch,
                        )
                    })
                    .await
                {
                    tracing::error!("Failed to persist discussion directory error: {db_error}");
                }
                finish_tracked_preflight(&mut completion_tx, &content);
                let stream: SseStream = Box::pin(futures::stream::once(async move {
                    Ok::<_, Infallible>(
                        Event::default()
                            .event("error")
                            .data(serde_json::json!({"error": content}).to_string()),
                    )
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        }
    }

    // Validation discussions are a second agent boundary over the audit
    // artifacts. Detect them through the durable run link, never a mutable or
    // localized title, and sanitize before prompt construction or spawn.
    let validation_redaction_scope = if let Some(ref project_id) = disc.project_id {
        let did = disc.id.clone();
        let pid = project_id.clone();
        match state
            .db
            .with_conn(move |conn| {
                crate::db::audit_runs::validation_discussion_belongs_to_project(conn, &did, &pid)
            })
            .await
        {
            Ok(true) => {
                let root = crate::core::scanner::resolve_host_path(
                    workspace_path.as_deref().unwrap_or(&project_path),
                );
                let docs_root = crate::core::docs_location::DocsRoot::of(&root);
                let targets: Vec<String> =
                    crate::core::audit_steps::steps_for(crate::models::AuditKind::Full, &docs_root)
                        .into_iter()
                        .map(|step| step.target_file.to_string())
                        .collect();
                if let Err(error) = crate::core::redact_artifacts::sanitize_all(
                    &root,
                    &targets,
                    "validation-pre-agent",
                ) {
                    tracing::error!(target: "kronn::invariant", disc_id = %discussion_id,
                        error = %error, "validation artifact redaction failed before agent spawn");
                    let safe_error = "Validation bloquée : impossible de garantir la suppression des secrets dans les artefacts d’audit.";
                    let persisted_err = DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: crate::models::MessageKind::Failure,
                        model: None,
                        lint_report: None,
                        id: Uuid::new_v4().to_string(),
                        role: MessageRole::System,
                        channel: MessageChannel::Main,
                        content: safe_error.to_string(),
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
                        reply_to_message_id: dispatch_trigger_message_id.clone(),
                    };
                    let did = discussion_id.clone();
                    if let Err(db_error) = state
                        .db
                        .with_conn(move |conn| {
                            let inserted =
                                crate::db::discussions::insert_message(conn, &did, &persisted_err);
                            let cleared =
                                clear_awaiting_after_terminal(conn, &did, tracked_dispatch);
                            inserted.and(cleared)
                        })
                        .await
                    {
                        tracing::error!(
                            "Failed to persist validation redaction preflight error: {db_error}"
                        );
                    }
                    let stream: SseStream = Box::pin(futures::stream::once(async move {
                        Ok::<_, Infallible>(
                            Event::default()
                                .event("error")
                                .data(serde_json::json!({ "error": safe_error }).to_string()),
                        )
                    }));
                    finish_tracked_preflight(
                        &mut completion_tx,
                        "agent start refused before reaching the provider",
                    );
                    return Sse::new(prepend_initial_event(stream, initial_event.take()));
                }
                Some((root, targets))
            }
            Ok(false) => None,
            Err(error) => {
                tracing::error!(target: "kronn::invariant", disc_id = %discussion_id,
                    error = %error, "could not resolve durable validation-discussion link");
                let safe_error = "Impossible de vérifier le périmètre de cette discussion avant le lancement de l’agent.";
                let persisted_err = DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: crate::models::MessageKind::Failure,
                    model: None,
                    lint_report: None,
                    id: Uuid::new_v4().to_string(),
                    role: MessageRole::System,
                    channel: MessageChannel::Main,
                    content: safe_error.to_string(),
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
                    reply_to_message_id: dispatch_trigger_message_id.clone(),
                };
                let did = discussion_id.clone();
                if let Err(db_error) = state
                    .db
                    .with_conn(move |conn| {
                        let inserted =
                            crate::db::discussions::insert_message(conn, &did, &persisted_err);
                        let cleared = clear_awaiting_after_terminal(conn, &did, tracked_dispatch);
                        inserted.and(cleared)
                    })
                    .await
                {
                    tracing::error!(
                        "Failed to persist validation-link preflight error: {db_error}"
                    );
                }
                let stream: SseStream = Box::pin(futures::stream::once(async move {
                    Ok::<_, Infallible>(
                        Event::default()
                            .event("error")
                            .data(serde_json::json!({ "error": safe_error }).to_string()),
                    )
                }));
                finish_tracked_preflight(
                    &mut completion_tx,
                    "agent start refused before reaching the provider",
                );
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        }
    } else {
        None
    };

    // For general discussions (no project), write .mcp.json + build MCP context.
    // For project discussions, also ensure the .mcp.json is fresh on disk
    // (covers the case where MCPs were added/toggled since the last sync).
    let global_mcp_context = if tool_free_judge {
        // The verdict must be reproducible from the captured payload alone.
        // `Some("")` explicitly overrides both project and global MCP config.
        Some(String::new())
    } else if project_path.is_empty() {
        tracing::debug!(target: "kronn::mcp", disc_id = %discussion_id, "no project — loading global MCPs only");
        crate::api::disc_git::prepare_general_mcp(&state, &workspace_path).await
    } else {
        // Re-sync the project's .mcp.json BEFORE the agent reads it.
        // Without this, MCPs toggled/added after the last startup sync
        // (or a batch discussion spawned right after a new MCP config)
        // would have a stale or empty .mcp.json on disk.
        //
        // 0.8.3 (#280) — SKIP the sync when an audit is currently
        // running on this project. The audit pipeline has installed
        // an `AuditMcpSwap` that filtered `.mcp.json` to the audit
        // allowlist; re-writing the file here would clobber the swap
        // and silently break the audit (the agent's next step would
        // see all 15 MCPs again, losing the perf optimization). The
        // user's discussion still sees the filtered subset until the
        // audit finishes — the frontend banner explains why (see
        // ProjectCard / DiscussionsPage).
        let audit_running = state
            .audit_tracker
            .lock()
            .ok()
            .and_then(|t| {
                disc.project_id
                    .as_ref()
                    .map(|pid| t.progress.contains_key(pid))
            })
            .unwrap_or(false);
        if !audit_running {
            if let Some(ref pid) = disc.project_id {
                let secret = {
                    let cfg = state.config.read().await;
                    cfg.encryption_secret.clone()
                };
                if let Some(secret) = secret {
                    let pid = pid.clone();
                    let _ = state
                        .db
                        .with_conn(move |conn| {
                            crate::core::mcp_scanner::sync_project_with_report(conn, &pid, &secret);
                            Ok::<_, anyhow::Error>(())
                        })
                        .await;
                }
            }
        } else {
            tracing::debug!(
                target: "kronn::mcp",
                disc_id = %discussion_id,
                "audit in progress on project — skipping `.mcp.json` sync to preserve the audit-mode filter"
            );
        }

        // Log what the agent will see so debug-mode users can verify
        let mcp_path = crate::core::scanner::resolve_host_path(&project_path).join(".mcp.json");
        if mcp_path.exists() {
            let server_count = std::fs::read_to_string(&mcp_path)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .and_then(|v| {
                    v.get("mcpServers")
                        .and_then(|m| m.as_object())
                        .map(|m| m.len())
                })
                .unwrap_or(0);
            tracing::debug!(target: "kronn::mcp",
                disc_id = %discussion_id,
                project = %project_path,
                mcp_json_servers = server_count,
                "project .mcp.json found — {} MCP server(s) will be available to the agent",
                server_count,
            );
        } else {
            tracing::warn!(target: "kronn::mcp",
                disc_id = %discussion_id,
                project = %project_path,
                "project .mcp.json NOT FOUND — agent will have NO MCP tools. \
                 Check: is the project linked to any MCP config? Is the MCP global or project-scoped?",
            );
        }

        // Build the API plugin block and — if present — combine with the
        // disk-read MCP context so both reach the agent via
        // `mcp_context_override`. Without this, API plugins never surface
        // because `.mcp.json` doesn't carry them by design.
        let plugin_block = {
            let secret = {
                let cfg = state.config.read().await;
                cfg.encryption_secret.clone()
            };
            match secret {
                Some(secret) => {
                    let project_id = disc.project_id.clone();
                    let secret_c = secret.clone();
                    // Decrypt configs only to resolve NON-SECRET values used
                    // by the broker metadata block (tenant id, workspace
                    // slug, …). Auth values stay in this backend process and
                    // are never rendered into agent context.
                    let (api_plugins, preference_plugins, access_policies) = state
                        .db
                        .with_conn(move |conn| {
                            let api_plugins =
                                crate::core::mcp_scanner::collect_active_api_plugins_for_scope(
                                    conn,
                                    project_id.as_deref(),
                                    &secret_c,
                                )?;
                            let preference_plugins =
                                crate::core::mcp_scanner::collect_active_plugin_preferences(
                                    conn,
                                    project_id.as_deref(),
                                )?;
                            let access_policies =
                                crate::db::api_access_policies::list(conn).unwrap_or_default();
                            Ok::<_, anyhow::Error>((
                                api_plugins,
                                preference_plugins,
                                access_policies,
                            ))
                        })
                        .await
                        .unwrap_or_default();

                    // Token exchange belongs exclusively to `api_call` at
                    // request time. Resolving it here used to put the bearer
                    // in `--append-system-prompt`, argv and logs even when the
                    // agent never called the API.
                    let api_block = crate::core::mcp_scanner::build_api_context_block_with_policies(
                        &api_plugins,
                        &access_policies,
                    );
                    let preference_block =
                        crate::core::mcp_scanner::build_plugin_invocation_preferences(
                            &preference_plugins,
                        );
                    format!("{api_block}{preference_block}")
                }
                None => String::new(),
            }
        };

        if plugin_block.is_empty() {
            // No API metadata or multi-interface preference is active — let
            // runner.rs fall back to reading MCP contexts from disk.
            None
        } else {
            // We must pre-combine the disk-read MCP context with the generated
            // plugin block, since
            // `mcp_context_override = Some(...)` short-circuits the
            // disk read in runner.rs.
            let disk_ctx = crate::core::mcp_scanner::build_mcp_server_listing(&project_path);
            let combined = if disk_ctx.is_empty() {
                plugin_block
            } else {
                format!("{}\n{}", disk_ctx, plugin_block)
            };
            Some(combined)
        }
    };

    // Load context files for prompt injection
    let (context_files_prompt, context_image_entries) = {
        let did = discussion_id.clone();
        let entries = state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::get_context_files_for_prompt(conn, &did)
                    .map_err(|e| anyhow::anyhow!(e))
            })
            .await
            .unwrap_or_default();
        if runner::is_http_chat_agent(&agent_type) {
            // KT-946 — an HTTP agent cannot open a path. Its images leave the
            // text prompt: the runner delivers each as an image part when the
            // model can see, or states that it cannot — never a bare path.
            let (images, others): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .partition(|entry| crate::core::context_files::is_image(&entry.filename));
            (
                crate::core::context_files::build_context_prompt(&others),
                images,
            )
        } else {
            // A CLI agent opens files by path: point it at a copy inside its
            // own work dir, the durable copy may sit outside what it can read.
            let mut entries = entries;
            let has_work_dir = workspace_path.is_some() || !project_path.is_empty();
            if let Some(work_dir) = has_work_dir
                .then(|| runner::resolve_agent_work_dir(workspace_path.as_deref(), &project_path))
                .and_then(Result::ok)
            {
                for entry in &mut entries {
                    if let Some(path) = entry.disk_path.as_mut() {
                        *path = crate::core::context_files::agent_readable_path(path, &work_dir);
                    }
                }
            }
            (
                crate::core::context_files::build_context_prompt(&entries),
                Vec::new(),
            )
        }
    };

    // Inject user bio (first exchange only) + global context (always).
    let (handoffs_disabled, handoffs_unlimited) = {
        let did = discussion_id.clone();
        state
            .db
            .with_read_conn(move |conn| {
                crate::db::discussions::get_disc_agent_handoff_policy(conn, &did)
            })
            .await
            .ok()
            .flatten()
            .unwrap_or((false, false))
    };
    let (
        tokens,
        full_access,
        model_tiers_config,
        http_endpoints,
        user_bio,
        global_context,
        handoffs_enabled,
        handoff_paid_limit,
        handoff_blocked_agents,
    ) = {
        let config = state.config.read().await;
        let fa = config.agents.full_access_for(&agent_type);
        let bio = if disc.messages.len() <= 2 {
            config.server.bio.clone().filter(|b| !b.trim().is_empty())
        } else {
            None
        };
        let gc = {
            let mode = config.server.global_context_mode.as_str();
            let has_project = disc.project_id.is_some();
            match mode {
                "never" => None,
                "no_project" if has_project => None,
                _ => config
                    .server
                    .global_context
                    .clone()
                    .filter(|g| !g.trim().is_empty()),
            }
        };
        (
            config.tokens.clone(),
            fa,
            config.agents.model_tiers.clone(),
            crate::models::setup::HttpEndpoints::from_agents(&config.agents),
            bio,
            gc,
            config.server.agent_handoffs_enabled,
            (!config.server.agent_handoff_paid_unlimited && !handoffs_unlimited)
                .then_some(config.server.agent_handoff_paid_limit.min(5)),
            config.server.agent_handoff_blocked_agents.clone(),
        )
    };
    let external_http_runtime = external_connection.as_ref().and_then(|connection| {
        connection
            .endpoint
            .as_ref()
            .map(|endpoint| runner::ExternalHttpRuntime {
                display_name: connection.display_name.clone(),
                mention_alias: connection.mention_alias.clone(),
                endpoint: endpoint.clone(),
                tools_enabled: connection.tools_enabled,
                api_key: tokens
                    .active_key_for(&connection.credential_slug)
                    .filter(|key| !key.trim().is_empty())
                    .map(str::to_string),
            })
    });

    // Build the context preamble: user bio (first exchange) + global context (always)
    let context_files_prompt = {
        let mut preamble = String::new();
        if let Some(ref bio) = user_bio {
            let pseudo = disc
                .messages
                .first()
                .and_then(|m| m.author_pseudo.as_deref())
                .unwrap_or("User");
            preamble.push_str(&format!("--- About the user ({}) ---\n{}\n\n", pseudo, bio));
        }
        if let Some(ref gc) = global_context {
            preamble.push_str(&format!("--- Global context ---\n{}\n\n", gc));
        }
        format!("{}{}", preamble, context_files_prompt)
    };

    // Planning stays pull-based: inject no task body, list or description.
    // Only signal that linked state changed since this discussion's last
    // agent reply; the agent can then call plan_get/task_changes if relevant.
    let planning_change_count = {
        let planning_disc_id = discussion_id.clone();
        state
            .db
            .with_read_conn(move |conn| {
                crate::db::planning::change_count_since_last_agent(conn, &planning_disc_id)
            })
            .await
            .unwrap_or(0)
    };
    let context_files_prompt = if planning_change_count == 0 {
        context_files_prompt
    } else {
        let notice = match disc.language.as_str() {
            "fr" => format!(
                "--- Plan de discussion modifié ({planning_change_count} changement(s)) ---\n\
                 Appelez `plan_get` seulement si ce plan est utile à la demande actuelle.\n\n"
            ),
            "es" => format!(
                "--- Plan de conversación modificado ({planning_change_count} cambio(s)) ---\n\
                 Llama a `plan_get` solo si el plan es útil para la solicitud actual.\n\n"
            ),
            _ => format!(
                "--- Discussion plan changed ({planning_change_count} change(s)) ---\n\
                 Call `plan_get` only if the plan is relevant to the current request.\n\n"
            ),
        };
        format!("{context_files_prompt}{notice}")
    };
    let handoff_paid_remaining = if handoffs_enabled && !handoffs_disabled {
        match handoff_paid_limit {
            Some(limit) => {
                let did = discussion_id.clone();
                let parent_id = dispatch_trigger_message_id.clone();
                let spent = state
                    .db
                    .with_read_conn(move |conn| {
                        crate::db::discussions::agent_handoff_paid_count_for_reply(
                            conn,
                            &did,
                            parent_id.as_deref(),
                        )
                    })
                    .await
                    .unwrap_or(0);
                Some(limit.saturating_sub(spent))
            }
            None => None,
        }
    } else {
        Some(0)
    };
    let root_turn_scheduled_agents = {
        let did = discussion_id.clone();
        let parent_id = dispatch_trigger_message_id.clone();
        state
            .db
            .with_read_conn(move |conn| {
                crate::db::discussions::native_agents_scheduled_for_root_turn(
                    conn,
                    &did,
                    parent_id.as_deref(),
                )
            })
            .await
            .unwrap_or_default()
    };
    // These agents already own a dispatch for the same root User turn. Do not
    // advertise them as handoff targets to this runner, and explain why so the
    // generated answer does not wait for a redundant acknowledgement.
    attached_handoff_agents.retain(|agent| !root_turn_scheduled_agents.contains(agent));
    let sibling_notice = parallel_turn_notice(
        &disc,
        dispatch_trigger_message_id.as_deref(),
        &agent_type,
        &root_turn_scheduled_agents,
    );
    let punctual_notice = if agent_type != disc.agent {
        let did = discussion_id.clone();
        let provider = format!("{agent_type:?}");
        let provider_name = crate::api::disc_helpers::agent_display_name(&agent_type);
        let same_provider_cli = state
            .db
            .with_read_conn(move |conn| {
                Ok(
                    crate::db::discussion_sessions::list_participant_views(conn, &did)?
                        .into_iter()
                        .filter(|view| view.workflow_step.is_none() && view.agent_type == provider)
                        .map(|view| {
                            crate::db::discussion_sessions::cli_session_alias(
                                &view.agent_type,
                                view.cli_ordinal,
                            )
                            .unwrap_or_else(|| format!("{provider_name} CLI"))
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .await
            .unwrap_or_default();
        punctual_identity_notice(
            &disc.language,
            &room_handle(&agent_type),
            &room_handle(&disc.agent),
            &same_provider_cli,
        )
    } else {
        String::new()
    };
    let context_files_prompt = format!("{context_files_prompt}{sibling_notice}{punctual_notice}");
    let ollama_handoff_available = attached_handoff_agents.iter().any(|agent| {
        *agent == AgentType::Ollama
            && agent_handoff_target_is_allowed(agent, &handoff_blocked_agents)
    });
    let attached_aliases = attached_handoff_agents
        .iter()
        .filter(|agent| agent_handoff_target_is_allowed(agent, &handoff_blocked_agents))
        .filter_map(agent_alias)
        .collect::<Vec<_>>()
        .join(", ");
    let context_files_prompt = if handoffs_enabled
        && !handoffs_disabled
        && !attached_aliases.is_empty()
    {
        let budget = agent_handoff_budget_instruction(
            &disc.language,
            handoff_paid_remaining,
            ollama_handoff_available,
        );
        let notice = match disc.language.as_str() {
            "fr" => format!(
                "--- Agents autorisés à travailler ensemble ---\n\
                 Pour demander l'aide d'un autre agent, adressez-lui une demande directe dans votre réponse finale avec l'un de ces alias : {attached_aliases}, puis ajoutez `<!-- kronn:handoff @alias -->` en remplaçant `@alias` par sa vraie valeur. {budget} Seul ce marqueur lance l'agent ; une mention normale reste informative. Le marqueur sera retiré avant l'enregistrement du message.\n\n"
            ),
            "es" => format!(
                "--- Agentes autorizados a trabajar juntos ---\n\
                 Para pedir ayuda a otro agente, dirígele una petición directa en tu respuesta final con uno de estos alias: {attached_aliases}, y añade `<!-- kronn:handoff @alias -->` sustituyendo `@alias` por su valor real. {budget} Solo este marcador inicia al agente; una mención normal es informativa. El marcador se elimina antes de guardar el mensaje.\n\n"
            ),
            "zh" => format!(
                "--- 允许智能体协同工作 ---\n\
                 如需向另一个智能体求助，请在最终回复中使用以下别名直接提出请求：{attached_aliases}，并添加 `<!-- kronn:handoff @alias -->`，将 `@alias` 替换为真实别名。{budget} 只有此标记会启动智能体；普通提及仅用于说明。保存消息前会移除此标记。\n\n"
            ),
            _ => format!(
                "--- Agents allowed to work together ---\n\
                 To ask another agent for help, address it with a direct request in your final reply using one of these aliases: {attached_aliases}, then add `<!-- kronn:handoff @alias -->` with the real alias substituted. {budget} Only this marker launches the agent; a normal mention is informational. The marker is removed before the message is stored.\n\n"
            ),
        };
        format!("{context_files_prompt}{notice}")
    } else {
        context_files_prompt
    };

    // KT-1406 — the projects a human granted to this room, read for this turn
    // (a revoke applies at the next one): opened to a native Claude Code agent
    // as read-only directories (Codex keeps its default sandbox), and named in
    // the context of both with the way to ask for more. A task worker and a
    // project-less room reach none, and a failed read opens nothing.
    // KT-2103 — a Claude Code or Codex room launch follows the access level of
    // (room, agent); until the access UI ships, an agent whose old switch is on
    // stays unconfined.
    let native_agent = runner::requires_explicit_full_access(&agent_type);
    let native_enabled = crate::core::config::saved_native_enabled(&agent_type);
    let mut access_level = None;
    let mut level_refusal = None;
    if (native_agent
        || matches!(
            agent_type,
            crate::models::AgentType::ClaudeCode | crate::models::AgentType::Codex
        ))
        && cli_task_worker_context.is_none()
        // KT-2451 — OpenCode starts only at Accès complet: every turn reads its level.
        && (runner::runs_only_at_full_access(&agent_type)
            || (!tool_free_judge && disc.project_id.is_some()))
    {
        let work_dir = runner::resolve_agent_work_dir(workspace_path.as_deref(), &project_path)
            .ok()
            .and_then(|dir| dir.canonicalize().ok());
        // A project-less room's own folder is not a project folder.
        let own_overlaps = disc.project_id.is_some()
            && work_dir
                .as_deref()
                .is_none_or(crate::agents::read_only_repos::overlaps_protected_dir);
        // A work dir that does not resolve opens nothing: the runner refuses it.
        if own_overlaps && work_dir.is_some() {
            level_refusal = Some(super::start_refusal::LevelRefusal::OverKronnData);
        } else if !own_overlaps {
            // A native agent's switch is its enable: it never lifts its level.
            let (did, agent, switch_on) = (
                discussion_id.clone(),
                agent_type.clone(),
                full_access && !native_agent,
            );
            match state
                .db
                .with_read_conn(move |conn| {
                    crate::core::access_launch::room_level(conn, &did, &agent, switch_on)
                })
                .await
            {
                Ok(level) => access_level = Some(level),
                Err(error) => {
                    level_refusal = Some(super::start_refusal::LevelRefusal::Unread);
                    tracing::warn!(
                        discussion_id,
                        "Unable to read the access level; the turn is refused: {error}"
                    )
                }
            }
        }
    }
    let own_access = access_level.as_ref().map(|level| {
        let own = crate::core::access::ProjectInput {
            project_id: disc.project_id.clone(),
            kind: crate::core::access::ProjectKind::Own,
            checkout: crate::models::discussion_scope::CheckoutState::Openable,
            overlaps_kronn_data: false,
        };
        crate::core::access_launch::discussion_access(
            &agent_type,
            level.clone(),
            native_enabled,
            &[own],
        )
    });
    let own_confinement = own_access.as_ref().map(|access| access.confinement);
    let mut scope_access = own_access;
    // A project-less room has no checkout to confine, but its level still decides
    // whether the switch lifts it; a project room's work dir that does not resolve
    // never is lifted.
    let mut levelless_full = None;
    if own_confinement.is_none()
        && !tool_free_judge
        && cli_task_worker_context.is_none()
        && matches!(
            agent_type,
            crate::models::AgentType::ClaudeCode | crate::models::AgentType::Codex
        )
    {
        levelless_full = Some(if disc.project_id.is_some() {
            false
        } else {
            let (did, agent) = (discussion_id.clone(), agent_type.clone());
            match state
                .db
                .with_read_conn(move |conn| {
                    crate::core::access_launch::room_level(conn, &did, &agent, full_access)
                })
                .await
            {
                Ok(level) => level.0 == crate::models::TrustLevel::Full,
                Err(error) => {
                    level_refusal = Some(super::start_refusal::LevelRefusal::Unread);
                    tracing::warn!(
                        discussion_id,
                        "Unable to read the access level; the turn is refused: {error}"
                    );
                    false
                }
            }
        });
    }
    // KT-2451 — no launch at a level nobody decided: the room reads why.
    if let Some(refusal) = level_refusal {
        let content = super::start_refusal::level_refusal_card(
            refusal,
            &disc.language,
            disc_tier,
            dispatch_job_id.as_deref(),
        );
        super::start_refusal::record_refusal_card(
            &state,
            super::start_refusal::RefusedStart {
                discussion_id: &discussion_id,
                agent_type: &agent_type,
                model: disc_model.clone(),
                tier: disc_tier,
                dispatch_id: dispatch_job_id.as_deref(),
                tracked_dispatch,
                reply_to: dispatch_trigger_message_id.clone(),
            },
            content,
        )
        .await;
        finish_tracked_preflight(&mut completion_tx, refusal.diagnostic());
        let summary = refusal.summary(&disc.language);
        let stream: SseStream = Box::pin(futures::stream::once(async move {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data(serde_json::json!({ "error": summary }).to_string()),
            )
        }));
        return Sse::new(prepend_initial_event(stream, initial_event.take()));
    }
    // No decision: a native agent's switch is only its enable, never Accès complet.
    let full_access = match (own_confinement, levelless_full) {
        (Some(confinement), _) => crate::agents::room_reach::launch_flags(confinement).0,
        (None, Some(lifted)) => lifted,
        (None, None) if native_agent => false,
        (None, None) => full_access,
    };
    // Kronn's Codex profile, or a native agent held to the broker's roots.
    let codex_confined = own_confinement
        .is_some_and(|confinement| crate::agents::room_reach::launch_flags(confinement).1);
    // KT-2103 — an HTTP agent's file tools follow the room's access too: the same
    // decision the executor reads at each call.
    let http_room_plan = if runner::is_http_chat_agent(&agent_type)
        && !tool_free_judge
        && disc.project_id.is_some()
    {
        match runner::resolve_agent_work_dir(workspace_path.as_deref(), &project_path) {
            Ok(work_dir) => {
                let (did, agent) = (discussion_id.clone(), agent_type.clone());
                state
                    .db
                    .with_read_conn(move |conn| {
                        crate::agents::room_reach::http_room_access(conn, &did, &agent, &work_dir)
                    })
                    .await
                    .unwrap_or_else(|error| {
                        tracing::warn!(
                            discussion_id,
                            "Unable to read the HTTP agent's access; its file tools keep the own project: {error}"
                        );
                        None
                    })
            }
            Err(_) => None,
        }
    } else {
        None
    };
    // An HTTP agent has no CLI decision: its turn runs with its plan's access.
    let http_access = http_room_plan.as_ref().map(|room| room.access.clone());
    let room_reach_plan = if let Some(room) = http_room_plan {
        scope_access = Some(room.access);
        room.plan
    } else if tool_free_judge || cli_task_worker_context.is_some() || disc.project_id.is_none() {
        crate::agents::room_reach::RoomReachPlan::default()
    } else {
        let did = discussion_id.clone();
        match state
            .db
            .with_read_conn(move |conn| crate::db::discussion_scope::room_reach(conn, &did))
            .await
        {
            Ok(mut reach) => {
                if scope_access.as_ref().is_some_and(|a| a.every_project) {
                    reach.use_full_project_access();
                }
                let work_dir =
                    runner::resolve_agent_work_dir(workspace_path.as_deref(), &project_path).ok();
                // The block states what the process really runs with (KT-2102);
                // the launch below still receives the stored switch.
                let plan = crate::agents::room_reach::plan_as_launched_with(
                    &agent_type,
                    work_dir.as_deref(),
                    full_access,
                    crate::core::env::is_docker(),
                    codex_confined,
                    reach,
                );
                // KT-2451 — a restricted Claude Code opens no granted checkout: the
                // launch keeps the Restricted rules and its block says so.
                if agent_type == crate::models::AgentType::ClaudeCode
                    && own_confinement == Some(crate::core::access::Confinement::Restricted)
                {
                    plan.without_host_sandbox()
                } else {
                    plan
                }
            }
            Err(error) => {
                tracing::warn!(
                    discussion_id,
                    "Unable to read the room's project scope; no project opened: {error}"
                );
                crate::agents::room_reach::RoomReachPlan::default()
            }
        }
    };
    let room_scope_prompt = room_reach_plan.prompt_for_access(scope_access.as_ref());
    let room_checkouts = room_reach_plan.checkouts();
    let mut room_access = access_level.map(|level| {
        crate::core::access_launch::discussion_access(
            &agent_type,
            level,
            native_enabled,
            &room_reach_plan.access_projects(disc.project_id.as_deref(), false),
        )
    });
    // KT-2103 (N8) — a confined Claude or Codex launch hides every registered
    // project's secrets: their directories are read here, the scan at the launch.
    if let Some(access) = room_access.as_mut().filter(|access| {
        matches!(
            access.confinement,
            crate::core::access::Confinement::ClaudeSandbox
                | crate::core::access::Confinement::KronnCodexProfile
        )
    }) {
        match state
            .db
            .with_read_conn(crate::db::projects::list_projects)
            .await
        {
            Ok(projects) => {
                access.registered = projects
                    .into_iter()
                    .filter(|project| !project.path.trim().is_empty())
                    .map(|project| crate::core::scanner::resolve_host_path(&project.path))
                    .collect();
            }
            // Their secrets cannot be hidden: the launch refuses (F4).
            Err(error) => {
                tracing::warn!(discussion_id, "registered projects not read: {error}");
                access.registered_unread = Some(error.to_string());
            }
        }
    }

    // KT-2103 — what this turn runs with, stored on its reply.
    let turn_access = room_access.as_ref().or(http_access.as_ref());
    let turn_record = match turn_access {
        Some(access) => Some(access.record()),
        // KT-2447 — an HTTP launch never reads the old switch: an unread level records none.
        None if runner::is_http_chat_agent(&agent_type) => {
            let (did, agent) = (discussion_id.clone(), agent_type.clone());
            let dir = disc.project_id.as_ref().and_then(|_| {
                runner::resolve_agent_work_dir(workspace_path.as_deref(), &project_path).ok()
            });
            state
                .db
                .with_read_conn(move |conn| {
                    crate::agents::room_reach::http_turn_record(conn, &did, &agent, dir.as_deref())
                })
                .await
                .inspect_err(|error| tracing::warn!(discussion_id, "turn access unread: {error}"))
                .ok()
        }
        None => Some(crate::core::access::AccessRecord::without_decision(
            full_access,
            cli_task_worker_context.is_some(),
        )),
    };

    // Estimate extra_context size so build_agent_prompt can respect the agent's budget.
    // This mirrors what runner::start_agent_with_config will build.
    let extra_context_len = estimate_extra_context_len(
        &skill_ids,
        &directive_ids,
        &profile_ids,
        &project_path,
        global_mcp_context.as_deref(),
        &agent_type,
    ) + context_files_prompt.len()
        + room_scope_prompt.len()
        + crate::core::skills::append_repository_skills_prompt(
            String::new(),
            &repository_skills.resolved,
            crate::api::disc_helpers::is_compact_agent(&agent_type),
        )
        .len();
    let mut prompt_disc =
        discussion_at_dispatch_trigger(&disc, dispatch_trigger_message_id.as_deref());
    // Keep room policy and the current brief. Earlier attempts contain editing
    // instructions and can bury the checks in a long worker history.
    if native_http_tools
        .as_ref()
        .is_some_and(|tools| tools.delivery_only())
    {
        if let Some(trigger) = dispatch_trigger_message_id.as_deref() {
            if prompt_disc.messages.last().is_some_and(|m| m.id == trigger) {
                prompt_disc.messages.retain(|m| m.id == trigger);
                prompt_disc.pin_first_message = false;
                prompt_disc.summary_cache = None;
                prompt_disc.summary_up_to_msg_idx = None;
            }
        }
    }
    // QP values are never persisted in messages. Hydrate only this temporary
    // dispatch copy from the immutable encrypted snapshot.
    // Lineage is intentionally not part of the public Discussion model, so
    // read the durable QP marker here. It distinguishes ordinary discussion
    // dispatch (which has no snapshot) from a QP launch whose snapshot must
    // exist and decrypt before an agent can start.
    let qp_launch = {
        let did = disc.id.clone();
        state
            .db
            .with_read_conn(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT originating_qp_id IS NOT NULL FROM discussions WHERE id=?1",
                        [did],
                        |row| row.get::<_, bool>(0),
                    )
                    .optional()?
                    .unwrap_or(false))
            })
            .await
            .unwrap_or(false)
    };
    if qp_launch {
        let secret = match state.config.read().await.encryption_secret.clone() {
            Some(secret) => secret,
            None => {
                finish_tracked_preflight(
                    &mut completion_tx,
                    "Quick Prompt variable snapshot key unavailable",
                );
                let stream: SseStream = Box::pin(futures::stream::once(async {
                    Ok::<_, Infallible>(Event::default().event("error").data(
                        serde_json::json!({"error": "Quick Prompt variable snapshot key unavailable"}).to_string(),
                    ))
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        };
        let key = match crate::core::crypto::parse_secret(&secret) {
            Ok(key) => key,
            Err(_) => {
                finish_tracked_preflight(
                    &mut completion_tx,
                    "Quick Prompt variable snapshot key unavailable",
                );
                let stream: SseStream = Box::pin(futures::stream::once(async {
                    Ok::<_, Infallible>(Event::default().event("error").data(
                        serde_json::json!({"error": "Quick Prompt variable snapshot key unavailable"}).to_string(),
                    ))
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        };
        let disc_id = disc.id.clone();
        let workflow_run_id = disc.workflow_run_id.clone();
        let snapshot = state
            .db
            .with_conn(move |conn| {
                load_quick_prompt_snapshot(conn, &disc_id, workflow_run_id.as_deref(), &key)
            })
            .await;
        let (values, provenance) = match snapshot {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) | Err(_) => {
                // A QP dispatch may never fall through with placeholders: it
                // would turn a failed preflight or expired snapshot into an
                // agent side effect with incomplete input.
                finish_tracked_preflight(
                    &mut completion_tx,
                    "Quick Prompt variable snapshot unavailable or expired",
                );
                let stream: SseStream = Box::pin(futures::stream::once(async {
                    Ok::<_, Infallible>(Event::default().event("error").data(
                        serde_json::json!({"error": "Quick Prompt variable snapshot unavailable or expired"}).to_string(),
                    ))
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        };
        if let Some(first_message) = prompt_disc.messages.first_mut() {
            first_message.content = crate::models::render_quick_prompt_template_from_snapshot(
                &first_message.content,
                &values,
                &provenance,
            );
        }
    }
    // KT-1096 — a child of a pinned batch run starts on the skills, directives
    // and profiles its workflow run pinned, under a snapshot key of its own.
    let pinned_snapshot_key = match disc.workflow_run_id.clone() {
        Some(batch_run) => {
            let key = format!("{batch_run}/{}", uuid::Uuid::new_v4());
            let seeded = key.clone();
            let seed = state
                .db
                .with_read_conn(move |conn| {
                    crate::workflows::run_pins::seed_resource_snapshots_as(
                        conn, &batch_run, &seeded,
                    )
                })
                .await;
            match seed {
                Ok(true) => Some(key),
                Ok(false) => None,
                Err(error) => {
                    let reason = format!("Pinned run resources unavailable: {error}");
                    finish_tracked_preflight(&mut completion_tx, &reason);
                    let stream: SseStream = Box::pin(futures::stream::once(async move {
                        Ok::<_, Infallible>(
                            Event::default()
                                .event("error")
                                .data(serde_json::json!({ "error": reason }).to_string()),
                        )
                    }));
                    return Sse::new(prepend_initial_event(stream, initial_event.take()));
                }
            }
        }
        None => None,
    };
    let pinned_snapshot_release = pinned_snapshot_key
        .clone()
        .map(crate::core::resource_snapshot::RunSnapshotGuard::new);
    let auth_mode_str = auth_mode_for(&agent_type, &tokens);

    // KT-37 — resolve the concrete model this run will ATTEMPT, once, with the
    // same precedence the runner uses (per-disc/QP override → tier → provider
    // default). Reused by the terminal message, the mid-stream checkpoint, and
    // the spawn-error provenance so all three agree. `None` = provider-default
    // run with no --model flag.
    let requested_model = runner::effective_model_flag(
        disc_model.as_deref(),
        &agent_type,
        disc_tier,
        Some(&model_tiers_config),
    );

    let (qp_reasoning_effort, qp_max_tokens) = if tier_override.is_none() {
        let did = discussion_id.clone();
        let agent = agent_type.clone();
        let model = requested_model.clone();
        let connection_id = external_connection.as_ref().map(|c| c.id.clone());
        match state
            .db
            .with_read_conn(move |conn| {
                if runner::is_http_chat_agent(&agent) {
                    crate::db::discussion_launch_settings::for_http_run(
                        conn,
                        &did,
                        &agent,
                        disc_tier,
                        connection_id.as_deref(),
                        model.as_deref(),
                    )
                    .map(|settings| {
                        let settings = settings.unwrap_or_default();
                        (settings.reasoning_effort, settings.max_tokens)
                    })
                } else {
                    crate::db::discussion_effort::for_run(
                        conn,
                        &did,
                        &agent,
                        disc_tier,
                        model.as_deref(),
                    )
                    .map(|effort| (effort, None))
                }
            })
            .await
        {
            Ok(effort) => effort,
            Err(error) => {
                tracing::error!(
                    "Unable to read launch-time Quick Prompt generation settings: {error}"
                );
                finish_tracked_preflight(
                    &mut completion_tx,
                    "unable to read the launch-time Quick Prompt generation settings",
                );
                let stream: SseStream = Box::pin(futures::stream::once(async move {
                    Ok::<_, Infallible>(Event::default().event("error").data(
                        serde_json::json!({"error": "quick_prompt_settings_snapshot_unavailable"}).to_string()
                    ))
                }));
                return Sse::new(prepend_initial_event(stream, initial_event.take()));
            }
        }
    } else {
        (None, None)
    };

    let runtime_target_id = match external_connection.as_ref() {
        Some(connection) => Some(crate::db::model_catalog::http_runtime_target_id(
            &connection.id,
        )),
        None => crate::core::model_catalog::legacy_runtime_target_id(&state.db, &agent_type).await,
    };
    // The catalogue namespace a failed model is flagged in: the named
    // connection's own, or the family's when none is attached.
    let catalog_target_id = runtime_target_id
        .clone()
        .unwrap_or_else(|| crate::db::model_catalog::agent_runtime_target_id(&agent_type));
    let refused_start = |model: Option<String>| super::start_refusal::RefusedStart {
        discussion_id: &discussion_id,
        agent_type: &agent_type,
        model,
        tier: disc_tier,
        dispatch_id: dispatch_job_id.as_deref(),
        tracked_dispatch,
        reply_to: dispatch_trigger_message_id.clone(),
    };
    // KT-1154 — an endpoint nothing answers at is refused here, within the
    // start budget, before the catalogue or the runner's retries speak for it.
    let external_endpoint = external_http_runtime.as_ref().map(|r| r.endpoint.as_str());
    if let Some(refusal) =
        super::start_refusal::unreachable_endpoint(&agent_type, external_endpoint, &http_endpoints)
            .await
    {
        let label = external_http_runtime.as_ref().map_or_else(
            || crate::agents::runner::agent_settings_label(&agent_type).to_string(),
            |r| r.display_name.clone(),
        );
        let content = super::start_refusal::unreachable_card(
            &label,
            &disc.language,
            disc_tier,
            &refusal,
            dispatch_job_id.as_deref(),
        );
        super::start_refusal::record_refusal_card(
            &state,
            refused_start(requested_model.clone()),
            content,
        )
        .await;
        let diagnostic = super::start_refusal::unreachable_diagnostic(&refusal);
        finish_tracked_preflight(&mut completion_tx, &diagnostic);
        let stream: SseStream = Box::pin(futures::stream::once(async move {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data(serde_json::json!({ "error": diagnostic }).to_string()),
            )
        }));
        return Sse::new(prepend_initial_event(stream, initial_event.take()));
    }
    crate::core::uplink_state::refresh_stale_http_catalog(&state, &catalog_target_id).await;
    let preflight = match crate::core::model_catalog::preflight_resolve(
        &state.db,
        runtime_target_id.as_deref(),
        agent_type.clone(),
        disc_tier,
        disc_model.as_deref(),
        Some(&model_tiers_config),
    )
    .await
    {
        Ok(resolution) => resolution,
        Err(failure) => {
            // Refused before any call: the System card and the toast say which
            // model, why and since when; the code and the structured failure
            // stay in the payload.
            let message = super::start_refusal::preflight_refusal_summary(
                &agent_type,
                &disc.language,
                &failure,
            );
            let content = super::start_refusal::preflight_refusal_card(
                &message,
                disc_tier,
                &failure,
                dispatch_job_id.as_deref(),
            );
            super::start_refusal::record_refusal_card(
                &state,
                refused_start(failure.model_id.clone()),
                content,
            )
            .await;
            let payload = serde_json::json!({
                "error": message,
                "code": "model_catalog_preflight_failed",
                "preflight_failure": failure,
            });
            finish_tracked_preflight(
                &mut completion_tx,
                &crate::core::model_catalog::preflight_refusal_diagnostic(&failure),
            );
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(Event::default().event("error").data(payload.to_string()))
            }));
            return Sse::new(prepend_initial_event(stream, initial_event.take()));
        }
    };
    let disc_model = preflight.effective_model;
    let prompt = if runner::is_http_chat_agent(&agent_type) {
        let planning = native_http_tools.as_ref().is_some_and(|tools| {
            tools.run_mode() == crate::agents::tools::ToolRunMode::General
                && runner::http_model_tools_verdict(
                    &agent_type,
                    disc_model.as_deref(),
                    external_http_runtime.as_ref(),
                    Some(&http_endpoints),
                ) == crate::http_transport::HttpToolsVerdict::Attach
        });
        crate::api::disc_prompts::build_agent_prompt_with_planning(
            &prompt_disc,
            &agent_type,
            extra_context_len,
            planning,
        )
    } else {
        build_agent_prompt(&prompt_disc, &agent_type, extra_context_len)
    };

    // KT-562 — the same discussion, re-narrated in full at every turn, is what
    // made Kronn slower than the same CLI driven by hand. Continue the
    // conversation the CLI already holds whenever that can be proven safe.
    let acp_session_store = runner::AcpSessionStore::new(state.db.clone(), discussion_id.clone());
    let full_prompt = prompt.clone();
    let (prompt, cli_resume_id, acp_progress_message_id, session_continuity) =
        resume_with_delta_if_possible(
            &acp_session_store,
            &agent_type,
            workspace_path.as_deref(),
            &project_path,
            &prompt_disc,
            extra_context_len,
            prompt,
            cli_task_worker_context.is_some(),
        )
        .await;

    let attempted_model = disc_model.clone();
    let context_images = if runner::is_http_chat_agent(&agent_type) {
        Some(
            http_context_images(
                &state.db,
                context_image_entries,
                runtime_target_id.clone().unwrap_or_else(|| {
                    crate::db::model_catalog::agent_runtime_target_id(&agent_type)
                }),
                &disc.language,
            )
            .await,
        )
    } else {
        None
    };
    // Both notices open the reply the same way: sent as a chunk first, and kept
    // at the head of what is stored.
    let catalog_warning_notice = [
        preflight.warning.map(|warning| {
            format!(
                "⚠️ **Model catalogue fallback** — requested `{}`; using `{}` because the requested model disappeared.",
                warning.requested_model, warning.effective_model
            )
        }),
        preflight
            .notice
            .map(|notice| format!("⚠️ **Model catalogue** — {notice}.")),
        repository_skills_notice,
    ]
    .into_iter()
    .flatten()
    .reduce(|notices, notice| format!("{notices}\n\n{notice}"));

    let disc_id = discussion_id.clone();
    let disc_project_id = disc.project_id.clone();

    let (tx, rx) = tokio::sync::mpsc::channel::<AgentStreamEvent>(64);

    // Durable responses use their dispatch id as the cancellation key. This
    // lets the UI stop one queued/running reply without killing a sibling from
    // another turn in the same discussion. Legacy non-dispatch streams keep
    // the discussion id key used by the global Stop action.

    let cancel_guard = match crate::core::docs_write::validation_cancel_guard(
        &state,
        disc_id.clone(),
        dispatch_job_id.clone(),
    )
    .await
    {
        Ok(guard) => guard,
        Err(reason) => {
            if let Some(sender) = completion_tx.take() {
                let _ = sender.send(AgentExecutionOutcome::RuntimeUnavailable {
                    reason: reason.clone(),
                });
            }
            let stream: SseStream = Box::pin(futures::stream::once(async move {
                Ok::<_, Infallible>(
                    Event::default()
                        .event("error")
                        .data(serde_json::json!({"error":reason}).to_string()),
                )
            }));
            return Sse::new(prepend_initial_event(stream, initial_event.take()));
        }
    };
    let cancel_token = cancel_guard.token.clone();

    // KT-2209 — a discussion deleted since its preflight (a batch deleted while
    // this child made its worktree), or stopped, starts no agent. Its token is
    // registered from here on, and the check runs under the discussion's lock
    // that a batch delete also takes for its last check: either this dispatch
    // passes first and the delete sees its token and refuses, or it checks
    // after the delete and finds its row gone.
    #[cfg(test)]
    run_test_hook(&BEFORE_START_CHECK, &disc_id).await;
    let start_refusal = {
        let _start = ProvisioningLock::acquire(&disc_id).await;
        let id = disc_id.clone();
        #[cfg(test)]
        let fails = START_CHECK_FAILS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&disc_id);
        #[cfg(not(test))]
        let fails = false;
        let dispatch = dispatch_job_id.clone();
        let still_there = state
            .db
            .with_conn(move |conn| {
                if fails {
                    anyhow::bail!("the row check failed (test)");
                }
                let row = conn
                    .query_row("SELECT 1 FROM discussions WHERE id = ?1", [&id], |_| Ok(()))
                    .optional()?
                    .is_some();
                // A dispatch stopped before it registered its token (« Stop the
                // batch » found no token, so it settled the row Cancelled) is
                // no longer Running: it starts no agent either.
                let dispatch_running = match dispatch.as_deref() {
                    Some(dispatch) => conn
                        .query_row(
                            "SELECT 1 FROM agent_dispatch_jobs
                             WHERE id = ?1 AND status = 'Running'",
                            [dispatch],
                            |_| Ok(()),
                        )
                        .optional()?
                        .is_some(),
                    None => true,
                };
                Ok((row, dispatch_running))
            })
            .await;
        // A row the delete removed reads « deleted » even when the delete
        // cancelled the token too.
        match still_there {
            Ok((false, _)) => Some(
                "This discussion was deleted before its agent started: no agent runs.".to_string(),
            ),
            Ok((true, false)) => Some(
                "This discussion was stopped before its agent started: no agent runs.".to_string(),
            ),
            _ if cancel_token.is_cancelled() => Some(
                "This discussion was stopped before its agent started: no agent runs.".to_string(),
            ),
            Ok((true, true)) => None,
            Err(error) => Some(format!(
                "This discussion could not be checked before its agent started ({error}): no \
                 agent runs."
            )),
        }
    };
    #[cfg(test)]
    run_test_hook(&AFTER_START_CHECK, &disc_id).await;
    if let Some(reason) = start_refusal {
        persist_start_refusal(
            &state,
            &disc_id,
            &reason,
            dispatch_trigger_message_id.clone(),
            tracked_dispatch,
        )
        .await;
        finish_tracked_preflight(
            &mut completion_tx,
            "the discussion was deleted or stopped before its agent started",
        );
        let stream: SseStream = Box::pin(futures::stream::once(async move {
            Ok::<_, Infallible>(
                Event::default()
                    .event("error")
                    .data(serde_json::json!({ "error": reason }).to_string()),
            )
        }));
        return Sse::new(prepend_initial_event(stream, initial_event.take()));
    }

    // An agent run WILL start past this point (every preflight
    // early-return is above): mark the disc as owed a reply so a restart
    // before the first durable trace is caught by the boot reconcile.
    // Setting it here (not in the callers) means a failed preflight never
    // leaves a stuck flag → no bogus interruption notice at the next boot.
    // Batch children are additionally marked at create_batch_run (their
    // pre-spawn queue lives in RAM); re-setting here is idempotent.
    // Cleared on delivery/error by the task's terminal paths. Best-effort.
    {
        let did_mark = disc_id.clone();
        if let Err(e) = state
            .db
            .with_conn(move |conn| {
                crate::db::discussions::set_awaiting_agent(conn, &did_mark, true)
            })
            .await
        {
            tracing::warn!(
                "make_agent_stream: failed to mark awaiting_agent for {}: {}",
                disc_id,
                e
            );
        }
    }

    // Spawn background task — always saves to DB even if client disconnects
    let semaphore = state.agent_semaphore.clone();
    tokio::spawn(async move {
        // Released once this child has started from its pinned snapshot.
        let _pinned_snapshot_release = pinned_snapshot_release;
        // Keep the guard alive for the lifetime of this task. Dropping it at
        // the end of the move closure removes the token from the registry.
        let _cancel_guard = cancel_guard;
        // A stop takes the token at once. A dispatch has its settling key until
        // its processes have ended; a turn without one has this entry.
        let _undispatched = dispatch_job_id.is_none().then(|| {
            crate::AgentRuntimeGuard::insert(&state.agent_runtime_registry, discussion_id.clone())
        });
        // Only processes and inference running on this machine consume the
        // machine-wide pool. Remote HTTP providers own their capacity and are
        // admitted independently by the dispatch scheduler.
        let _permit = if crate::agents::runner::is_local_agent(&agent_type) {
            match semaphore.acquire_owned().await {
                Ok(p) => Some(p),
                Err(_) => {
                    let _ = tx
                        .send(AgentStreamEvent::Error {
                            data: serde_json::json!({ "error": "Server shutting down" }),
                        })
                        .await;
                    if let Some(sender) = completion_tx.take() {
                        let _ = sender.send(AgentExecutionOutcome::RuntimeUnavailable {
                            reason: "server_shutting_down".to_string(),
                        });
                    }
                    return;
                }
            }
        } else {
            None
        };

        // Durable execution boundary: `claimed_at` means the dispatcher owns
        // the job, while `agent_started_at` means queueing is over and a paid
        // or local provider call is about to begin. Persist it only after any
        // required local-capacity permit is held so capacity wait is measurable.
        if let Some(job_id) = dispatch_job_id.as_ref() {
            let started_id = job_id.clone();
            match state
                .db
                .with_conn(move |conn| {
                    crate::db::agent_dispatch::mark_agent_started(conn, &started_id)
                })
                .await
            {
                Ok(true) => {}
                Ok(false) => {
                    // Cancellation won after claim but before provider start.
                    // The completion observer sees the durable Cancelled row.
                    return;
                }
                Err(error) => {
                    tracing::error!(
                        dispatch_job_id = %job_id,
                        "Unable to persist agent start boundary: {error}"
                    );
                    if let Some(sender) = completion_tx.take() {
                        let _ = sender.send(AgentExecutionOutcome::RuntimeUnavailable {
                            reason: "agent_start_boundary_persist_failed".to_string(),
                        });
                    }
                    return;
                }
            }
        }
        // KT-2021 — before the spawn: a backend that dies from here on leaves
        // a row its next boot reads.
        if let Some(worker) = cli_task_worker_context
            .as_ref()
            .or(http_task_worker.as_ref())
        {
            record_task_worker_launch(&state, worker).await;
        }

        if let Some(run_id) = dispatch_group_id.as_ref() {
            let _ = state
                .ws_broadcast
                .send(crate::models::WsMessage::BatchRunChildStarted {
                    run_id: run_id.clone(),
                    discussion_id: disc_id.clone(),
                });
        }

        let _ = tx.send(AgentStreamEvent::Start).await;
        let _ = tx
            .send(AgentStreamEvent::Meta {
                auth_mode: auth_mode_str.clone(),
            })
            .await;
        if let Some(notice) = catalog_warning_notice.as_ref() {
            let _ = tx
                .send(AgentStreamEvent::Chunk {
                    data: serde_json::json!({ "text": format!("{notice}\n\n") }),
                })
                .await;
        }

        let mut tracked_execution_succeeded = false;
        // KT-405 — cloned out of the lock (never held across an await), so
        // an HTTP run can honour a persistent per-model context override.
        let (ollama_context_overrides, http_request_timeout, model_idle_timeout) = {
            let cfg = state.config.read().await;
            (
                cfg.server.ollama_context_overrides.clone(),
                effective_global_timeout(
                    &agent_type,
                    cfg.server.agent_global_timeout_min,
                    cfg.server.local_agent_global_timeout_min,
                ),
                // KT-932 — the model's own silence limit is the operator's
                // inactivity setting, with the floor the stream consumer
                // below applies to every agent that does not emit stream-json:
                // an ACP or HTTP model stays silent while its weights load and
                // its prompt is read, and 5 minutes would cut a cold start.
                // A native ACP runtime streams its frames, thoughts and tool
                // calls included, so it gets the configured delay as is, like
                // stream-json: the floor let a mute prompt sit for 15 minutes.
                effective_stall_timeout(
                    crate::acp::resolve_acp_route(&agent_type)
                        == crate::acp::AcpProductionRoute::NativeAcp,
                    Duration::from_secs(
                        u64::from(if cfg.server.agent_stall_timeout_min > 0 {
                            cfg.server.agent_stall_timeout_min
                        } else {
                            DEFAULT_STALL_TIMEOUT_MIN
                        }) * 60,
                    ),
                    NON_STREAMING_STALL_TIMEOUT,
                ),
            )
        };
        if let Some(job_id) = dispatch_job_id.as_ref() {
            let progress_id = job_id.clone();
            if let Err(error) = state
                .db
                .with_conn(move |conn| {
                    crate::db::agent_dispatch::mark_progress(
                        conn,
                        &progress_id,
                        "upstream_wait",
                        None,
                    )?;
                    Ok(())
                })
                .await
            {
                tracing::warn!(dispatch_job_id = %job_id, "Unable to persist provider-call boundary: {error}");
            }
        }

        // KT-1108 — the reply bubble's live progress, from here to the stop.
        let run_progress = start_run_progress(
            &state,
            &disc_id,
            dispatch_job_id.as_deref(),
            dispatch_trigger_message_id.as_deref(),
            &agent_type,
        );
        let _run_progress_stop = crate::agents::run_progress::StopOnDrop(run_progress.clone());
        let run_route = crate::acp::resolve_acp_route(&agent_type);
        if run_route == crate::acp::AcpProductionRoute::DirectCliMigration {
            run_progress.phase(AgentRunPhase::StartingCli);
        }
        // A delivery names the model the worker's runtime served, not the requested one.
        let served_model = cli_task_worker_context.as_ref().map(|worker| {
            crate::api::delivery_publication::ServedModelRecorder::start(
                state.db.clone(),
                worker.execution_id.clone(),
                worker.dispatch_job_id.clone(),
                worker.agent_type.clone(),
            )
        });
        // Every launch keeps its capture: the reply is priced at the model the
        // runtime reported serving, not at the tier alias the discussion stores.
        let provenance_capture = served_model
            .as_ref()
            .map(crate::api::delivery_publication::ServedModelRecorder::capture)
            .unwrap_or_default();
        let start_config = runner::AgentStartConfig {
            provenance: Some(provenance_capture.clone()),
            project_id: disc_project_id.as_deref(),
            work_dir: workspace_path.as_deref(),
            room_checkouts: &room_checkouts,
            access: room_access.as_ref(),
            room_scope_prompt: &room_scope_prompt,
            full_access,
            skill_ids: &skill_ids,
            repository_skills: &repository_skills.resolved,
            directive_ids: &directive_ids,
            profile_ids: &profile_ids,
            mcp_context_override: global_mcp_context.as_deref(),
            tier: disc_tier,
            model_tiers: Some(&model_tiers_config),
            http_endpoints: Some(&http_endpoints),
            external_http: external_http_runtime.as_ref(),
            ollama_context_overrides: Some(&ollama_context_overrides),
            http_request_timeout: Some(http_request_timeout),
            idle_timeout: Some(model_idle_timeout),
            cancel_token: Some(cancel_token.clone()),
            model_override: disc_model.as_deref(),
            reasoning_effort_override: qp_reasoning_effort.as_deref(),
            max_tokens_override: qp_max_tokens,
            context_files_prompt: &context_files_prompt,
            context_images: context_images.as_ref(),
            // Forward to the agent process env so the kronn-internal MCP
            // bridge knows which discussion to introspect when called.
            discussion_id: Some(&discussion_id),
            acp_session_store: Some(acp_session_store.clone()),
            native_acp_full_prompt: Some(&full_prompt),
            cli_resume_id: cli_resume_id.as_deref(),
            task_worker_context: cli_task_worker_context.as_ref(),
            room_agent_context: cli_room_agent_context.as_ref(),
            // Only HTTP agents consume this: CLI agents already reach the same
            // primitives through the stdio bridge, and handing them a second
            // channel would duplicate the surface for no gain.
            tools: native_http_tools,
            run_progress: Some(run_progress.clone()),
            run_snapshot_id: pinned_snapshot_key.as_deref(),
            ..runner::AgentStartConfig::new(
                &agent_type,
                &project_path,
                &prompt,
                &tokens,
                runner::RegisteredProjects::read(&state.db).await,
            )
        };
        // KT-2447 — an HTTP turn whose tools are withheld runs none of them.
        let tools_withheld =
            runner::is_http_chat_agent(&agent_type) && !runner::http_tools_attached(&start_config);
        let access_record = turn_record
            .map(|record| {
                if tools_withheld {
                    record.without_http_tools()
                } else {
                    record
                }
            })
            .and_then(|record| serde_json::to_string(&record).ok());
        match runner::start_agent_classified(start_config).await {
            Ok(mut process) => {
                let _runtime_guard = dispatch_job_id.as_ref().map(|job_id| {
                    crate::AgentRuntimeGuard::insert(&state.agent_runtime_registry, job_id.clone())
                });
                if let Some(worker) = cli_task_worker_context.as_ref() {
                    let group = process
                        .pgid
                        .and_then(|pgid| u32::try_from(pgid).ok())
                        .or(process.child.id());
                    record_task_worker_agent(&state, worker, group).await;
                }
                // A refused resume is only known once the runtime answered it.
                let turn_continuity =
                    settle_turn_continuity(process.resume_fallback(), session_continuity);
                let mut full_response = catalog_warning_notice
                    .as_ref()
                    .map(|notice| format!("{notice}\n\n"))
                    .unwrap_or_default();
                let mut stream_json_tokens: u64 = 0;
                // Counters of the usage event that set `stream_json_tokens`, kept
                // apart so the cost is computed from them and never from the total.
                let mut stream_json_usage: Option<runner::ReportedUsage> = None;
                let mut stream_json_cost: Option<f64> = None;
                let mut stream_json_failure: Option<runner::StreamJsonFailure> = None;
                // KT-1599 — tools Claude refused, read off the final `result` line.
                let mut refused_tools: Vec<String> = Vec::new();
                let is_stream_json = process.output_mode == runner::OutputMode::StreamJson;
                // Scope a resumable conversation to the directory it ran in: a
                // moved or regenerated worktree must not resume a thread that
                // knew another tree. Captured here because the borrow of
                // `process` below outlives the read.
                let session_scope = process.work_dir.clone();
                let mut cli_session_persisted = false;
                // Track current tool for rich log messages
                let mut current_tool: Option<String> = None;
                let mut current_tool_input = String::new();
                // Capture kronn-internal MCP tool calls so we can persist them as
                // System messages after the agent reply lands. Same shape as the
                // slash-marker fallback for Vibe/Ollama (`slash_markers.rs`), so
                // the UI shows a uniform `[kronn-internal: …]` badge regardless
                // of which agent path triggered the introspection.
                let mut kronn_tool_calls: Vec<ToolTranscript> = Vec::new();
                // 0.8.6 phase 4 — also capture EVERY OTHER tool call (Claude
                // Code natives like `Read` / `Bash` / `Edit` / `Grep`, plus
                // third-party MCP servers wired in the project). Same shape
                // but with the `[agent-native: …]` prefix so the frontend
                // can render them in a SEPARATE banner from Kronn-MCP calls.
                // User feedback 2026-05-22 : the live in-stream tool log
                // disappears when the stream ends, leaving no trace for
                // post-hoc debug. Persisting them keeps the audit trail.
                let mut native_tool_calls: Vec<ToolTranscript> = Vec::new();
                let mut direct_tool_traces: Vec<String> = Vec::new();
                let mut tool_timer = crate::agents::tool_trace::ToolCallTimer::default();
                // One reader for the run: a call's result names it only by id.
                // KT-1975 — it knows the plugins as launched, so a failed call
                // names its own fix.
                let mut claude_traces = is_stream_json
                    .then(|| runner::claude_project_mcp_config(&project_path, &session_scope))
                    .flatten()
                    .and_then(|path| std::fs::read_to_string(path).ok())
                    .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                    .map(|config| {
                        crate::agents::tool_trace::ClaudeTraceReader::with_plugins(&config)
                    })
                    .unwrap_or_default();
                let stall_timeout_min = {
                    let cfg = state.config.read().await;
                    if cfg.server.agent_stall_timeout_min > 0 {
                        cfg.server.agent_stall_timeout_min
                    } else {
                        DEFAULT_STALL_TIMEOUT_MIN
                    }
                };
                let global_timeout = http_request_timeout;
                // KT-403 — no hidden Ollama multiplier. The effective value is
                // the explicit local-agent budget shown in Settings (240 min by
                // default), so the UI and the runtime report the same policy.
                let run_started = tokio::time::Instant::now();
                let global_deadline = run_started + global_timeout;

                // Periodic checkpoint of full_response → discussions.partial_response
                // so a backend crash/restart doesn't lose what the agent has thought.
                // Throttled to ~30s OR 100 chunks (whichever first) to bound DB writes
                // even during high-throughput agents like Claude Code.
                let mut last_checkpoint = tokio::time::Instant::now();
                let mut chunks_since_checkpoint: usize = 0;
                const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(30);
                const CHECKPOINT_CHUNKS: usize = 100;
                let checkpoint_disc_id = disc_id.clone();
                let checkpoint_db = state.db.clone();
                // KT-37 — carry the agent + attempted model into every checkpoint
                // so a restart-time recovery rebuilds the message with provenance.
                let checkpoint_agent = agent_type.clone();
                let checkpoint_model = attempted_model.clone();
                let checkpoint_dispatch_id = dispatch_job_id.clone();
                let checkpoint_trigger_message_id = dispatch_trigger_message_id.clone();
                let checkpoint_connection_id = dispatch_connection_id.clone();
                // Await each best-effort flush. Serial writes cannot land out
                // of order or resurrect a stale draft after terminal cleanup.
                let do_checkpoint = |partial: String| {
                    let did = checkpoint_disc_id.clone();
                    let db = checkpoint_db.clone();
                    let agent = checkpoint_agent.clone();
                    let model = checkpoint_model.clone();
                    let dispatch_id = checkpoint_dispatch_id.clone();
                    let trigger_message_id = checkpoint_trigger_message_id.clone();
                    let connection_id = checkpoint_connection_id.clone();
                    async move {
                        let dispatch = dispatch_id.zip(trigger_message_id).map(
                            |(dispatch_id, trigger_message_id)| {
                                crate::db::discussions::CheckpointDispatch {
                                    dispatch_id,
                                    trigger_message_id,
                                    connection_id,
                                }
                            },
                        );
                        if let Err(e) = crate::db::discussions::checkpoint_partial_response(
                            &db,
                            did,
                            partial,
                            (agent, model),
                            dispatch,
                        )
                        .await
                        {
                            tracing::warn!("partial_response checkpoint failed: {}", e);
                        }
                    }
                };

                // Stream stderr logs to the client in real-time
                let stderr_log_capture = process.stderr_capture.clone();
                let log_tx = tx.clone();
                // KT-1777 — a task worker's CLI reporting its provider unreachable
                // is stopped once a probe of that provider fails too.
                let outage_confirmed = crate::core::network_outage::TransportSignal::default();
                let outage_watch = cli_task_worker_context.as_ref().map(|_| {
                    crate::core::network_outage::WatcherGuard(tokio::spawn(
                        super::runtime::confirm_provider_outage(
                            state.clone(),
                            crate::db::orchestration::agent_type_to_db(&agent_type),
                            process.transport.clone(),
                            outage_confirmed.clone(),
                        ),
                    ))
                });
                let log_task = tokio::spawn(async move {
                    let mut last_len = 0;
                    let mut diagnostic_announced = false;
                    loop {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        let lines = match stderr_log_capture.lock() {
                            Ok(g) => g.clone(),
                            Err(e) => {
                                tracing::warn!("stderr lock poisoned: {}", e);
                                break;
                            }
                        };
                        if lines.len() > last_len {
                            if let Some(text) =
                                stderr_log_line(&lines[last_len..], &mut diagnostic_announced)
                            {
                                let _ = log_tx.send(AgentStreamEvent::Log { text }).await;
                            }
                            last_len = lines.len();
                        }
                        if log_tx.is_closed() {
                            break;
                        }
                    }
                });
                // Streaming agents use the configured stall; non-streaming
                // (Text) agents are silent until the end and rely on the global
                // deadline instead. See `effective_stall_timeout`.
                let stall_timeout = effective_stall_timeout(
                    is_stream_json,
                    Duration::from_secs(stall_timeout_min as u64 * 60),
                    NON_STREAMING_STALL_TIMEOUT,
                );
                // An ACP run's own watchdog sees every update, tool calls and
                // thoughts included, and ends a silent run itself: timing the
                // text alone would kill a run busy with a tool.
                let text_stall = consumer_text_stall(process.activity_watched(), stall_timeout);
                // A run that watches its own activity shows its own bounds; any
                // other shows this consumer's, the one that applies to it.
                if text_stall.is_some() {
                    run_progress.idle_limit(text_stall);
                }
                let mut was_interrupted = false;
                let mut timeout_reason: Option<AgentTimeoutReason> = None;
                // Set when we break the loop because the agent emitted a
                // terminal signal (KRONN:ARCHITECTURE_READY, etc.). Used to
                // distinguish from a stall timeout when killing the process
                // — both paths end up calling kill() but only stalls add a
                // partial-response footer.
                let mut stopped_on_signal: Option<&'static str> = None;
                // Set when we break because full_response exceeded
                // MAX_AGENT_RESPONSE_BYTES. We then kill the child and
                // append a footer so the user sees what happened.
                let mut stopped_on_size: bool = false;
                // KT-1777 — the CLI's report that stopped the run, once confirmed.
                let mut stopped_on_outage: Option<String> = None;
                // Set when the user clicked "⏹ Arrêter" from the UI and the
                // POST /api/discussions/:id/stop handler triggered our token.
                // We then kill the child and save the partial response with
                // a footer so the user sees what happened.
                let mut stopped_on_cancel: bool = false;
                // Runaway-repeat detector — guards against Claude Opus
                // extended-thinking decoder loops (observed on EW-7189:
                // `</thinking>\n` × 6349 in one stream). When the same
                // non-trivial delta arrives N times in a row we kill the
                // child. Detection lives in the shared `is_decoder_loop`
                // helper (module top) ; these own the per-stream state.
                let mut last_text_delta = String::new();
                let mut repeat_delta_count: u32 = 0;
                let mut text_blocks = runner::TextBlockJoiner::default();
                let mut stopped_on_loop: bool = false;

                // Stall timeout pattern: the `tokio::time::sleep(stall_timeout)` future
                // is created fresh on each iteration of the `while let` loop because the
                // entire `select!` block is re-evaluated. This is intentional — each time
                // process.next_line() yields a line, we re-enter the loop, creating a NEW
                // sleep future, effectively resetting the stall timer. If the agent produces
                // no output for `stall_timeout`, the sleep wins the select! and we break.
                // The global_deadline sleep_until is NOT reset (absolute deadline).
                // Ollama streams raw token fragments — concatenate as-is; every
                // other text-mode agent streams LINES that need the '\n' put back.
                let raw_stream = process.raw_token_stream();
                while let Some(line) = tokio::select! {
                    line = process.next_line() => line,
                    report = outage_confirmed.next() => {
                        tracing::warn!(%report, "task worker's provider is unreachable (its CLI says so and the probe agrees): stopping it");
                        stopped_on_outage = Some(report);
                        None
                    }
                    _ = cancel_token.cancelled() => {
                        tracing::info!("Agent stream for disc {} cancelled by user", disc_id);
                        stopped_on_cancel = true;
                        None
                    }
                    _ = tokio::time::sleep_until(global_deadline) => {
                        tracing::warn!("Agent stream global timeout ({:?}) exceeded", global_timeout);
                        was_interrupted = true;
                        timeout_reason = Some(AgentTimeoutReason::Global(global_timeout));
                        None
                    }
                    _ = async {
                        match text_stall {
                            Some(limit) => tokio::time::sleep(limit).await,
                            None => std::future::pending::<()>().await,
                        }
                    } => {
                        tracing::warn!("Agent stream stall timeout ({:?}) — no output", stall_timeout);
                        was_interrupted = true;
                        timeout_reason = Some(AgentTimeoutReason::Stall(stall_timeout));
                        None
                    }
                } {
                    // Client disconnected — keep running to save result in DB
                    let client_gone = tx.is_closed();

                    if !is_stream_json {
                        run_progress.text();
                    }
                    if is_stream_json {
                        // KT-1777 — the direct route reads the same frames the adapter does.
                        if cli_task_worker_context.is_some() {
                            if let Some(report) =
                                crate::core::network_outage::claude_transport_failure(&line)
                            {
                                process.transport.report(report);
                            }
                        }
                        direct_tool_traces.extend(claude_traces.read(&line).into_iter().map(
                            |trace| {
                                tool_timer
                                    .marker(trace, run_started_at.elapsed().as_millis() as u64)
                            },
                        ));
                        // KT-1541 — a task worker's refused tool call is written
                        // into its transcript; no other run's stream is.
                        for tool in runner::claude_permission_denials(&line) {
                            if !refused_tools.contains(&tool) {
                                refused_tools.push(tool);
                            }
                        }
                        let parsed = if cli_task_worker_context.is_some() {
                            runner::parse_claude_worker_stream_line(&line)
                        } else {
                            runner::parse_claude_stream_line(&line)
                        };
                        stream_json_progress(&run_progress, &line, &parsed);
                        match parsed {
                            runner::StreamJsonEvent::Text(text) => {
                                // Loop-repeat detection — see constants above.
                                // Non-whitespace deltas of >= REPEAT_MIN_LEN are
                                // the dangerous ones; whitespace/very short
                                // deltas (". ", "\n") can repeat legitimately
                                // in formatted output without signalling a
                                // decoder loop.
                                if is_decoder_loop(
                                    &text,
                                    &mut last_text_delta,
                                    &mut repeat_delta_count,
                                ) {
                                    tracing::warn!(
                                        "Agent stream entered a decoder loop — same delta {:?} repeated {} times, aborting",
                                        text.chars().take(40).collect::<String>(),
                                        repeat_delta_count,
                                    );
                                    stopped_on_loop = true;
                                    was_interrupted = true;
                                    break;
                                }
                                let text = text_blocks.join(text);
                                full_response.push_str(&text);
                                chunks_since_checkpoint += 1;
                                // Throttled checkpoint to DB (Option A) — survives backend restart
                                if chunks_since_checkpoint >= CHECKPOINT_CHUNKS
                                    || last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL
                                {
                                    do_checkpoint(full_response.clone()).await;
                                    last_checkpoint = tokio::time::Instant::now();
                                    chunks_since_checkpoint = 0;
                                }
                                if !client_gone {
                                    let chunk = serde_json::json!({ "text": text });
                                    let _ = tx.send(AgentStreamEvent::Chunk { data: chunk }).await;
                                }
                                // Terminal-signal detection — see TERMINAL_SIGNALS doc.
                                if let Some(sig) = detect_terminal_signal(&full_response) {
                                    tracing::info!(
                                        "Terminal signal {} detected — stopping agent",
                                        sig
                                    );
                                    // Strip anything the LLM wrote AFTER the signal in
                                    // the same chunk (orphan letters, half-sentences).
                                    // The skill rule is "STOP immediately after the
                                    // signal" — we enforce it visually so the saved
                                    // message ends cleanly on the marker.
                                    full_response = truncate_after_signal(&full_response, sig);
                                    stopped_on_signal = Some(sig);
                                    break;
                                }
                                if full_response.len() > MAX_AGENT_RESPONSE_BYTES {
                                    tracing::warn!(
                                        "Agent response exceeded {} bytes — killing to prevent runaway",
                                        MAX_AGENT_RESPONSE_BYTES
                                    );
                                    stopped_on_size = true;
                                    break;
                                }
                            }
                            runner::StreamJsonEvent::Usage {
                                input_tokens,
                                output_tokens,
                                cost_usd,
                                prompt_cache,
                            } => {
                                if input_tokens + output_tokens >= stream_json_tokens {
                                    stream_json_usage = Some(runner::ReportedUsage {
                                        input_tokens,
                                        output_tokens,
                                        prompt_cache,
                                    });
                                }
                                stream_json_tokens =
                                    stream_json_tokens.max(input_tokens + output_tokens);
                                if let Some(c) = cost_usd {
                                    stream_json_cost = Some(c);
                                }
                            }
                            runner::StreamJsonEvent::TerminalError(failure) => {
                                stream_json_tokens = stream_json_tokens
                                    .max(failure.input_tokens + failure.output_tokens);
                                if let Some(cost) = failure.cost_usd {
                                    stream_json_cost = Some(cost);
                                }
                                stream_json_failure = Some(failure);
                            }
                            runner::StreamJsonEvent::ToolStart(name) => {
                                if let Some(job_id) = dispatch_job_id.as_ref() {
                                    let progress_id = job_id.clone();
                                    let progress_tool =
                                        crate::agents::activity::category_of(&name).as_str();
                                    if let Err(error) = state
                                        .db
                                        .with_conn(move |conn| {
                                            crate::db::agent_dispatch::mark_progress(
                                                conn,
                                                &progress_id,
                                                "tool_activity",
                                                Some(progress_tool),
                                            )?;
                                            Ok(())
                                        })
                                        .await
                                    {
                                        tracing::warn!(dispatch_job_id = %job_id, "Unable to persist tool progress: {error}");
                                    }
                                }
                                // Tell the client a tool STARTED, not only that
                                // one finished. A single Bash can run 80 s
                                // (issue 202's worst case), and until now that
                                // whole time was a frozen placeholder while
                                // Kronn already knew what was running.
                                if !client_gone {
                                    let _ = tx
                                        .send(AgentStreamEvent::Log {
                                            text: tool_started_log(&name),
                                        })
                                        .await;
                                }
                                current_tool = Some(name);
                                current_tool_input.clear();
                            }
                            runner::StreamJsonEvent::ToolInputDelta(partial) => {
                                current_tool_input.push_str(&partial);
                            }
                            runner::StreamJsonEvent::ToolEnd => {
                                text_blocks.block_ended();
                                if let Some(ref tool) = current_tool {
                                    if !client_gone {
                                        let _ = tx
                                            .send(AgentStreamEvent::Log {
                                                text: tool_finished_log(tool),
                                            })
                                            .await;
                                    }
                                    // Persist tool calls in the disc transcript
                                    // so the UI banner can render them after the
                                    // agent reply lands. Two source buckets so
                                    // the frontend can split them visually :
                                    //   - `mcp__kronn-internal__*` → kronn-internal
                                    //     (the deagentified MCP exposed by Kronn)
                                    //   - everything else → agent-native (Claude
                                    //     Code's own Read/Bash/Edit, third-party
                                    //     MCP servers, etc.).
                                    match classify_tool_call(tool, &current_tool_input) {
                                        ToolRecord::Kronn(record) => {
                                            kronn_tool_calls.push(record.into())
                                        }
                                        ToolRecord::Native(record) => {
                                            native_tool_calls.push(record.into())
                                        }
                                    }
                                }
                                current_tool = None;
                                current_tool_input.clear();
                                if let Some(job_id) = dispatch_job_id.as_ref() {
                                    let progress_id = job_id.clone();
                                    if let Err(error) = state
                                        .db
                                        .with_conn(move |conn| {
                                            crate::db::agent_dispatch::mark_progress(
                                                conn,
                                                &progress_id,
                                                "upstream_wait",
                                                Some("tool_completed"),
                                            )?;
                                            Ok(())
                                        })
                                        .await
                                    {
                                        tracing::warn!(dispatch_job_id = %job_id, "Unable to persist post-tool progress: {error}");
                                    }
                                }
                            }
                            runner::StreamJsonEvent::SessionId(session_id) => {
                                // Capture the CLI's init identity and invalidate
                                // the previous checkpoint. Only this store's
                                // successful durable response certifies the turn;
                                // an interrupted turn cannot supply a delta.
                                if !cli_session_persisted
                                    && runner::AcpSessionStore::tracks_cli_print(&agent_type)
                                {
                                    cli_session_persisted = true;
                                    if let Err(error) = acp_session_store
                                        .persist_cli_print(&agent_type, &session_scope, &session_id)
                                        .await
                                    {
                                        // Losing the id costs a full-history
                                        // turn next time, never correctness.
                                        tracing::warn!(
                                            disc_id = %discussion_id,
                                            "Unable to persist the CLI conversation id: {error}"
                                        );
                                    }
                                }
                            }
                            runner::StreamJsonEvent::Skip => {}
                        }
                    } else {
                        if !raw_stream && !full_response.is_empty() {
                            full_response.push('\n');
                        }
                        full_response.push_str(&line);
                        chunks_since_checkpoint += 1;
                        if chunks_since_checkpoint >= CHECKPOINT_CHUNKS
                            || last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL
                        {
                            do_checkpoint(full_response.clone()).await;
                            last_checkpoint = tokio::time::Instant::now();
                            chunks_since_checkpoint = 0;
                        }

                        if !client_gone {
                            let text_with_nl = if !raw_stream && full_response.len() > line.len() {
                                format!("\n{}", line)
                            } else {
                                line.clone()
                            };
                            let chunk = serde_json::json!({ "text": text_with_nl });
                            let _ = tx.send(AgentStreamEvent::Chunk { data: chunk }).await;
                        }
                        if let Some(sig) = detect_terminal_signal(&full_response) {
                            tracing::info!("Terminal signal {} detected — stopping agent", sig);
                            full_response = truncate_after_signal(&full_response, sig);
                            stopped_on_signal = Some(sig);
                            break;
                        }
                        if full_response.len() > MAX_AGENT_RESPONSE_BYTES {
                            tracing::warn!(
                                "Agent response exceeded {} bytes — killing to prevent runaway",
                                MAX_AGENT_RESPONSE_BYTES
                            );
                            stopped_on_size = true;
                            break;
                        }
                    }
                }

                // Stop the stderr log streamer
                log_task.abort();
                if stopped_on_cancel {
                    run_progress.stop(AgentRunStop::Cancelled);
                }
                match timeout_reason.as_ref() {
                    Some(AgentTimeoutReason::Stall(_)) => run_progress.stop(AgentRunStop::Idle),
                    Some(AgentTimeoutReason::Global(_)) => {
                        run_progress.stop(AgentRunStop::TimedOut)
                    }
                    None => {}
                }

                // Kill agent on timeout/stall OR terminal signal OR size cap
                // OR user-triggered cancel OR decoder-loop detection
                // (process may still be running and producing output here).
                if was_interrupted
                    || stopped_on_signal.is_some()
                    || stopped_on_size
                    || stopped_on_cancel
                    || stopped_on_loop
                    || stopped_on_outage.is_some()
                {
                    process.kill().await;
                }
                drop(outage_watch);

                let status = process.child.wait().await;
                process.fix_ownership();
                let finished_worker_launch = match served_model {
                    Some(recorder) => Some(recorder.finish().await),
                    None => None,
                };
                let validation_redaction_error =
                    validation_redaction_scope
                        .as_ref()
                        .and_then(|(root, targets)| {
                            crate::core::redact_artifacts::sanitize_all(
                                root,
                                targets,
                                "validation-post-agent",
                            )
                            .err()
                        });
                let exit_info = match &status {
                    Ok(s) => format!("exit code: {:?}", s.code()),
                    Err(e) => format!("wait error: {}", e),
                };
                // A signal-driven stop is a SUCCESS even though we killed the
                // child — the agent did exactly what we asked. Wait status
                // will report a non-zero exit code from SIGKILL, so we
                // explicitly mark these as successful.
                // A user cancel is NOT a success — we want the run to be
                // flagged as failed so batch counters see it as a failure
                // and the UI treats the partial response as interrupted.
                let mut success = if stopped_on_signal.is_some() {
                    true
                } else if stopped_on_cancel {
                    false
                } else {
                    !was_interrupted && status.map(|s| s.success()).unwrap_or(false)
                };
                // A structured failed `result` is authoritative even if a CLI
                // wrapper happens to return exit 0. Preserve its provider text
                // before the generic empty-output fallback can overwrite it.
                // KT-1777 — an outage we stopped on is never a success.
                if stream_json_failure.is_some() || stopped_on_outage.is_some() {
                    success = false;
                }

                // A failed post-agent sweep invalidates every terminal signal.
                // Replace the response so VALIDATION_COMPLETE cannot be
                // persisted, archived, or accepted by downstream UI logic.
                let validation_redaction_failed = validation_redaction_error.is_some();
                if let Some(error) = validation_redaction_error {
                    tracing::error!(target: "kronn::invariant", disc_id = %disc_id,
                        error = %error, "validation artifact redaction failed after agent exit");
                    success = false;
                    stopped_on_signal = None;
                    full_response = "Validation bloquée : la suppression des secrets dans les artefacts d’audit a échoué après l’exécution de l’agent. Aucun signal de validation n’a été accepté.".to_string();
                }

                if success
                    && super::ends_with_terminal_signal(&full_response, "KRONN:BRIEFING_COMPLETE")
                {
                    let saved = if let Some(pid) = disc_project_id.as_ref() {
                        let resolved = crate::core::scanner::resolve_host_path(&project_path);
                        let file =
                            crate::core::scanner::detect_docs_dir(&resolved).join("briefing.md");
                        match crate::core::uplink::required::<
                            crate::core::uplink_state::CompleteReviewedBriefing,
                        >() {
                            Ok(save) => (save.0)(&state, pid.clone(), resolved, file).await,
                            Err(error) => Err(error.to_string()),
                        }
                    } else {
                        Err("No project is linked to this briefing.".to_string())
                    };
                    if let Err(error) = saved {
                        success = false;
                        stopped_on_signal = None;
                        full_response = format!("Briefing could not be completed. {error} The discussion stays open; save the briefing and try again.");
                    }
                }

                let mut stderr_lines = process.captured_stderr_flushed().await;
                // KT-1408 — the process is dead: a worker one of Kronn's limits
                // stopped leaves a WIP checkpoint instead of a dirty worktree, and
                // the stop is journaled with its kind (KT-2107).
                let kronn_stop =
                    kronn_stop_of(timeout_reason.as_ref(), &stderr_lines, model_idle_timeout);
                if let (Some((kind, limit)), Some(job_id)) =
                    (kronn_stop, dispatch_job_id.as_deref())
                {
                    crate::api::worker_time_limit::checkpoint_stopped_worker(
                        &state,
                        job_id,
                        kind,
                        run_started.elapsed(),
                        limit,
                    )
                    .await;
                }
                // Capture only after the linked validation child has stopped
                // and its artifacts have been sanitized. Later disk changes
                // cannot borrow this reply's terminal marker.
                let validation_documents = if success
                    && super::ends_with_terminal_signal(&full_response, "KRONN:VALIDATION_COMPLETE")
                {
                    match validation_redaction_scope
                        .as_ref()
                        .map(|(root, _)| crate::core::audit_documents::capture_json(root))
                        .transpose()
                    {
                        Ok(documents) => documents,
                        Err(error) => {
                            tracing::error!(disc_id = %disc_id, %error, "Cannot capture final validation documents");
                            success = false;
                            stopped_on_signal = None;
                            full_response = "Validation blocked: the final documents could not be recorded. Reverify the documentation before validating.".to_string();
                            None
                        }
                    }
                } else {
                    None
                };
                stderr_lines.extend(direct_tool_traces);
                // `ollama_tokens:prompt:eval` is an internal accounting marker the
                // token parser reads out of stderr. It has no meaning for a reader,
                // and it leaked verbatim into the failure bubble (seen in the room:
                // "ollama_tokens:9019:14" printed twice above a real error). Drop it
                // here, at the one place stderr becomes user-facing, rather than
                // renaming the marker and breaking the parser that consumes it.
                let stderr_text = stderr_lines
                    .iter()
                    .filter(|line| {
                        let line = line.trim_start();
                        !line.starts_with("ollama_tokens:")
                            && !line.starts_with("vibe_tokens:")
                            && !line.starts_with("kronn_http_turn:")
                            && !line.starts_with("kronn_http_tool_exec:")
                            && !line.starts_with(runner::CEILING_TRACE_PREFIX)
                            && !line.starts_with("[provider-retry:")
                    })
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                // Provider retries are operational facts, not part of the
                // model's answer. Keep them out of the failure body/QP result,
                // but preserve them durably as one compact System trace below.
                let provider_retry_trace = stderr_lines
                    .iter()
                    .filter_map(|line| {
                        line.trim()
                            .strip_prefix("[provider-retry: ")
                            .and_then(|line| line.strip_suffix(']'))
                            .map(str::to_string)
                    })
                    .collect::<Vec<_>>();
                let http_turn_telemetry = runner::parse_http_turn_telemetry(&stderr_lines);
                if let Some(dispatch_id) = dispatch_job_id
                    .as_deref()
                    .filter(|_| !http_turn_telemetry.is_empty())
                {
                    let dispatch_id = dispatch_id.to_string();
                    let turns = http_turn_telemetry.clone();
                    if let Err(error) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::orchestration::record_http_turn_telemetry_for_dispatch(
                                conn,
                                &dispatch_id,
                                &turns,
                            )
                        })
                        .await
                    {
                        tracing::warn!(
                            target: "kronn::orchestration",
                            error = %error,
                            "failed to persist HTTP turn telemetry"
                        );
                    }
                }

                // A timeout must be explicit even when the agent produced no
                // stdout. Previously that exact case fell through to
                // `exit code: None`, hiding that Kronn deliberately killed the
                // process at its watchdog deadline.
                // Kronn's own watchdog explains the stop: the error-pattern
                // hint below would read its "timeout" as a network failure.
                let mut stopped_by_watchdog = true;
                if let Some(reason) = timeout_reason {
                    let notice = timeout_notice(reason);
                    if full_response.is_empty() {
                        full_response = notice;
                    } else {
                        full_response.push_str(&format!("\n\n---\n{notice}"));
                    }
                } else if let Some(notice) = silent_native_prompt_notice(
                    &agent_type,
                    &stderr_lines,
                    &full_response,
                    model_idle_timeout,
                    &disc.language,
                ) {
                    full_response = notice;
                } else if let Some(notice) = model_stall_notice(&stderr_lines) {
                    if full_response.is_empty() {
                        full_response = notice;
                    } else {
                        full_response.push_str(&format!("\n\n---\n{notice}"));
                    }
                } else {
                    stopped_by_watchdog = false;
                }
                if stopped_on_loop {
                    full_response.push_str(&format!(
                        "\n\n---\n🔁 **Decoder loop detected** — the agent emitted the same token {} times \
                        in a row and was killed to stop the pollution. This is a known failure mode \
                        (often extended-thinking leak on Opus). Try re-running with a fresh prompt — \
                        adjusting the question wording usually avoids it.",
                        DECODER_LOOP_MAX_REPEATS
                    ));
                }
                if stopped_on_size {
                    full_response.push_str(&format!(
                        "\n\n---\n🛑 **Response cut off** — the agent produced more than {} KB of output, \
                        which usually means it's stuck in a loop. Killed to prevent runaway costs. \
                        Review the work above and decide whether to continue with a fresh prompt.",
                        MAX_AGENT_RESPONSE_BYTES / 1024
                    ));
                }
                if let Some(report) = stopped_on_outage.as_ref() {
                    // KT-1777 — the settlement reads this record, never the reply.
                    if let Some(job_id) = dispatch_job_id.clone() {
                        let report = report.clone();
                        if let Err(error) = state
                            .db
                            .with_conn(move |conn| {
                                crate::db::orchestration::record_network_outage_stop(
                                    conn, &job_id, &report,
                                )
                            })
                            .await
                        {
                            tracing::error!("network-outage stop not recorded: {error:#}");
                        }
                    }
                    let footer = format!(
                        "\n\n---\n🌐 **Fournisseur injoignable.** La CLI du worker signale qu'elle n'atteint pas son fournisseur ({report}) et une vérification de Kronn échoue aussi : le worker est arrêté et son exécution mise en attente du réseau. Ce n'est pas un échec de la tâche."
                    );
                    if full_response.is_empty() {
                        full_response = footer.trim_start_matches('\n').to_string();
                    } else {
                        full_response.push_str(&footer);
                    }
                }
                if stopped_on_cancel {
                    // The cancel token carries no reason, so this covers a human
                    // pressing stop AND the batch budget cancelling the run.
                    // Naming only the first sent people looking for a stop they
                    // never made; state the fact, list what causes it.
                    let footer = "\n\n---\n⏹️ **Exécution interrompue.** Le process de l'agent a été arrêté — soit par un stop manuel, soit parce que la durée maximale d'exécution configurée a été atteinte.";
                    if full_response.is_empty() {
                        full_response = footer.trim_start_matches('\n').to_string();
                    } else {
                        full_response.push_str(footer);
                    }
                }

                if let Some(failure) = stream_json_failure.as_ref() {
                    failure.append_to(&mut full_response);
                }

                let http_failure = process.http_failure.get().filter(|_| {
                    !success
                        && !was_interrupted
                        && !validation_redaction_failed
                        && !stopped_on_cancel
                });
                let refusal = process
                    .refusal
                    .get()
                    .filter(|_| full_response.is_empty() && !success);
                if let Some(refusal) = refusal {
                    // KT-2451 — a refusal its adapter met at the spawn, in its own
                    // words: no crash, and on the live stream too, once.
                    tracing::warn!("Agent {:?} refused at its spawn: {}", agent_type, refusal);
                    full_response = refusal.clone();
                    if !tx.is_closed() {
                        let chunk = serde_json::json!({ "text": refusal });
                        let _ = tx.send(AgentStreamEvent::Chunk { data: chunk }).await;
                    }
                } else if full_response.is_empty() && !success && http_failure.is_none() {
                    tracing::error!(
                        "Agent {:?} exited with error ({}). stderr ({} lines): {}",
                        agent_type,
                        exit_info,
                        stderr_lines.len(),
                        // Truncate stderr by char count, not byte count.
                        // Agent stderr may contain UTF-8 (French error
                        // messages, emoji from npm, etc.) — `&s[..500]`
                        // would panic on a non-boundary byte.
                        if stderr_text.chars().count() > 500 {
                            stderr_text.chars().take(500).collect::<String>()
                        } else {
                            stderr_text.clone()
                        }
                    );
                    if stderr_text.is_empty() {
                        // No output at all — likely auth/session issue
                        full_response = format!(
                            "[Agent exited with error] ({})\n\n\
                            ⚠️ **No output captured.** Possible causes:\n\
                            - Expired session → run `/login` in the terminal\n\
                            - Invalid API key → check Settings › Agents and models\n\
                            - Agent not installed or not found",
                            exit_info
                        );
                    } else {
                        full_response = format!(
                            "[Agent exited with error] ({})\n\n{}",
                            exit_info, stderr_text
                        );
                    }
                }

                // KT-2338 — the CLI ended the turn itself: the answer it had
                // given stays, followed by the reason.
                let stopped_early = (!success)
                    .then(|| runner::stopped_early_notice(&stderr_lines))
                    .flatten();
                if let Some(notice) = stopped_early {
                    if !full_response.contains(notice) {
                        full_response.push_str(&format!("\n\n---\n{notice}"));
                    }
                }

                // Detect known error patterns (quota/usage-limit, auth, rate
                // limit, MCP…) and LEAD with the clean, actionable hint instead
                // of burying it under a wall of raw stderr. 2026-06-24: a Codex
                // quota error dumped 32 KB of echoed prompt + stderr, with the
                // real "you've hit your usage limit" signal lost at the bottom.
                // Now the hint is the headline; the raw output folds into a
                // collapsible "détails techniques" card (kronn:context marker,
                // rendered by MessageBody). No recognised hint → raw as before.
                if !success
                    && !was_interrupted
                    && !validation_redaction_failed
                    && !stopped_by_watchdog
                    && http_failure.is_none()
                    && process.refusal.get().is_none()
                {
                    let all_output = format!("{}\n{}", full_response, stderr_text);
                    if let Some(hint) = detect_agent_error_hint(&all_output, &agent_type) {
                        let raw = full_response.trim();
                        full_response = if raw.is_empty() {
                            hint
                        } else {
                            format!(
                                "{hint}\n\n<!-- kronn:context title=\"détails techniques\" -->\n{raw}\n<!-- /kronn:context -->"
                            )
                        };
                    }
                }

                // HTTP agents have no stdout tool events to parse: their loop
                // records each call in the run's stderr capture, already in the
                // `[kronn-internal: …]` shape. Lift them into the same list the
                // CLI path fills so both render identically in the transcript.
                if runner::is_http_chat_agent(&agent_type) {
                    kronn_tool_calls
                        .extend(http_tool_calls(&stderr_lines, &process.http_tool_inputs));
                }

                lift_acp_tool_calls(&stderr_lines, &mut kronn_tool_calls, &mut native_tool_calls);

                // The usage the token count below comes from, with its parts kept
                // apart: the cost is computed from these counters, not the total.
                let reported_usage = if stream_json_tokens > 0 {
                    stream_json_usage
                } else {
                    process.reported_usage_counters()
                };
                let tokens_used = if stream_json_tokens > 0 {
                    stream_json_tokens
                } else if let Some(reported) = process.reported_token_usage() {
                    reported
                } else {
                    let (cleaned, count) =
                        runner::parse_token_usage(&agent_type, &full_response, &stderr_lines);
                    if count.is_some_and(|count| count > 0) {
                        full_response = cleaned;
                    }
                    // `messages.tokens_used` is NOT NULL: unmeasured is stored as 0.
                    count.unwrap_or(0)
                };

                // Hard cap before persistence — covers EVERY path (incl. the
                // error/kill stderr capture above, which bypasses the streaming
                // cap), so a multi-MB message can't reach the DB or crash the UI
                // renderer on open. See `cap_agent_response`.
                full_response = runner::strip_leading_thinking_blocks(&full_response);
                if success {
                    // Kronn's own notice comes before the answer and stays.
                    let notice = catalog_warning_notice
                        .as_ref()
                        .map(|notice| format!("{notice}\n\n"))
                        .filter(|notice| full_response.starts_with(notice.as_str()))
                        .unwrap_or_default();
                    let answer = full_response.split_off(notice.len());
                    full_response = notice + &runner::settle_http_answer(&agent_type, answer);
                }
                full_response = cap_agent_response(full_response, MAX_AGENT_RESPONSE_BYTES);

                // Ordinary @alias references in an answer are informational.
                // Only the hidden marker requested by the collaboration prompt
                // authorizes a new native dispatch, and it never reaches the
                // persisted transcript.
                let (cleaned_response, marked_handoffs) =
                    extract_agent_handoff_markers(&full_response);
                full_response = cleaned_response;

                // Publish reached ceilings unless the human already stopped this run.
                let ceiling_question = if stopped_on_cancel {
                    None
                } else {
                    runner::parse_ceiling_report(&stderr_lines)
                        .map(|report| super::ceilings::ceiling_question(&report, &disc.language))
                };
                if let Some(question) = ceiling_question.as_ref() {
                    full_response.push_str(&question.markdown);
                }
                let ceiling_request =
                    ceiling_question.map(|question| (question.key, question.ceilings));

                // Save agent response to DB — always runs even if client is gone
                let tier_label = match disc_tier {
                    crate::models::ModelTier::Economy => Some("economy".to_string()),
                    crate::models::ModelTier::Reasoning => Some("reasoning".to_string()),
                    crate::models::ModelTier::Default => None, // Don't clutter with "default"
                };
                // Cost: the agent's own reported cost when it gives one, else the
                // detailed counters priced at the rates of the model that served
                // the reply. Never a total split by assumption: without counters
                // or a confirmed rate the cost stays unknown (KT-894).
                let at_str = serde_json::to_string(&agent_type)
                    .unwrap_or_default()
                    .trim_matches('"')
                    .to_string();
                let message_counters = reported_usage.and_then(|usage| {
                    crate::core::pricing::TokenCounters::from_agent_report(
                        &at_str,
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.prompt_cache.cached_prompt_tokens,
                        usage.prompt_cache.cache_write_prompt_tokens,
                    )
                });
                let observed_models = provenance_capture
                    .lock()
                    .map(|state| state.observed_models.clone())
                    .unwrap_or_default();
                let priced = crate::core::pricing::price_reply(
                    &at_str,
                    crate::core::pricing::serving_model_for_pricing(
                        attempted_model.as_deref(),
                        &observed_models,
                    ),
                    tokens_used,
                    // A structured transport (ACP, HTTP) reports its cost on
                    // the process, like a workflow step's.
                    stream_json_cost.or_else(|| {
                        process
                            .reported_cost_usd_micros()
                            .map(|micros| micros as f64 / 1_000_000.0)
                    }),
                    message_counters,
                );
                let cost_usd = priced.cost_usd;
                if let Some(reason) = priced.cost_unknown {
                    tracing::info!(
                        discussion_id = %disc_id,
                        agent = %at_str,
                        reason = reason.reason(),
                        "message cost unknown"
                    );
                }
                // The execution lists the worker's sessions with the cost this
                // reply was priced at (KT-911): the figure, or why there is none.
                if let Some(launch) = finished_worker_launch.as_ref() {
                    launch
                        .record_cost(crate::db::orchestration::WorkerSessionCost {
                            usd: priced.cost_usd,
                            unknown_reason: match (priced.cost_usd, priced.cost_unknown) {
                                (Some(_), _) => None,
                                (None, Some(reason)) => Some(reason.reason().to_string()),
                                (None, None) => {
                                    Some("the runtime reported no usage for this session".into())
                                }
                            },
                        })
                        .await;
                }

                // 0.8.7 anti-hallucination P2 — lint the finalized reply:
                // niveau 0 heuristic + niveau 1 mechanical [src:] verification
                // against the project's host filesystem (the tree the agent
                // saw). Skipped when the mode is off ; non-blocking either way.
                // Computed BEFORE `full_response` is moved into the message.
                // Resolve citations against the tree the agent actually ran in
                // (Isolated worktree first, then the main checkout), keep the
                // report only when it has a signal, and emit telemetry. All of
                // that lives in the unit-tested `finalize_lint_report` helper.
                // 0.8.8 — also resolve citations against the project's declared
                // linked_repos (filesystem locations only), so an agent citing a
                // sibling repo (front_node, …) isn't flagged "couldn't verify".
                let linked_repo_paths: Vec<String> = if let Some(ref pid) = disc.project_id {
                    let pid = pid.clone();
                    state
                        .db
                        .with_conn(move |conn| {
                            let p = crate::db::projects::get_project(conn, &pid)?;
                            Ok(p.map(|p| {
                                p.linked_repos
                                    .into_iter()
                                    .map(|lr| lr.location)
                                    .filter(|loc| {
                                        !loc.starts_with("http://") && !loc.starts_with("https://")
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default())
                        })
                        .await
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let lint_report = crate::core::anti_halluc::finalize_lint_report(
                    &full_response,
                    workspace_path.as_deref(),
                    &project_path,
                    &linked_repo_paths,
                );

                // Computed BEFORE `full_response` is moved into the message
                // below — reused by the batch-progress hook so an empty-but-
                // clean-exit child isn't mis-counted as a batch success.
                let child_run_was_success = child_run_counts_as_success(success, &full_response);
                // An agent message must never be BLANK. Observed in production: a
                // reasoning model behind LiteLLM burnt 15 526 tokens in 9 s and
                // persisted an empty message — the run was correctly marked failed,
                // but the room showed nothing at all, so the failure was
                // indistinguishable from an agent with nothing to say.
                //
                // Two known paths lead here, and the reader cannot tell them apart
                // from the outside: a private reasoning block that never closed (the
                // leading-thinking filter drops it wholesale, on purpose — we do not
                // leak scratchpads), and a stream cut before its terminal chunk. So
                // state what IS known — no visible output, the model, the tokens
                // spent — instead of leaving a blank.
                let interrupted_answer = http_failure.map(|failure| {
                    http_turn_error_content(
                        &agent_type,
                        failure,
                        &disc.language,
                        tier_label.as_deref().unwrap_or("default"),
                        tokens_used,
                        !full_response.trim().is_empty(),
                        dispatch_job_id
                            .as_deref()
                            .filter(|_| dispatch_group_id.is_none()),
                    )
                });
                if interrupted_answer.is_none() && full_response.trim().is_empty() {
                    let spent = if tokens_used > 0 {
                        format!(" après {tokens_used} tokens")
                    } else {
                        String::new()
                    };
                    let model_note = attempted_model
                        .as_deref()
                        .map(|model| format!(" (`{model}`)"))
                        .unwrap_or_default();
                    // If the provider said WHY it stopped, that is the diagnosis; the
                    // generic causes below are only for when it said nothing.
                    let stop_reason = stderr_lines
                        .iter()
                        .find_map(|line| line.split("finish_reason: ").nth(1))
                        .map(str::trim)
                        .filter(|reason| !reason.is_empty());
                    full_response = match stop_reason {
                        Some("length") => format!(
                            "⚠️ **Aucune sortie visible**{model_note}{spent} — le modèle a épuisé \
                             son budget de sortie avant d'écrire une réponse.\n\n\
                             C'est le comportement typique d'un modèle de raisonnement : il a \
                             consommé ses tokens en réfléchissant. Relancer ne changera rien. \
                             Choisissez un modèle non-raisonnant pour ce tier, ou une question plus \
                             étroite."
                        ),
                        Some(reason) => format!(
                            "⚠️ **Aucune sortie visible**{model_note}{spent} — le fournisseur a \
                             arrêté la génération (`{reason}`) sans produire de texte.\n\n\
                             Le run est enregistré comme échoué."
                        ),
                        None => format!(
                            "⚠️ **Aucune sortie visible**{model_note}{spent}.\n\n\
                             Le run est enregistré comme échoué et le fournisseur n'a pas dit \
                             pourquoi il s'est arrêté. Deux causes connues : un bloc de \
                             raisonnement privé jamais refermé (supprimé volontairement, jamais \
                             affiché) ou un flux coupé avant sa fin. Relancer suffit le plus \
                             souvent ; si cela se répète sur le même modèle, changez de modèle."
                        ),
                    };
                }
                tracked_execution_succeeded = child_run_was_success;
                // KT-2058 — refused after a tool, the model is no more servable
                // than when its first request is.
                if let Some(failure) = http_failure.filter(|failure| {
                    agent_type != AgentType::Ollama
                        && !is_prompt_size_refusal(failure.status, &failure.detail)
                }) {
                    if let (Some(status), Some(model)) =
                        (failure.status, attempted_model.as_deref())
                    {
                        crate::api::lite_llm::flag_unreachable_model(
                            &state.db,
                            &catalog_target_id,
                            model,
                            status,
                            &failure.detail,
                        )
                        .await;
                    }
                }
                // An HTTP model that replied is proven servable, which a
                // provider's listing alone never shows.
                if child_run_was_success && runner::is_http_chat_agent(&agent_type) {
                    if let Some(model) = attempted_model.as_deref() {
                        crate::api::lite_llm::clear_unreachable_model(
                            &state.db,
                            &catalog_target_id,
                            model,
                        )
                        .await;
                    }
                }

                // Concrete model this reply ran on — resolved once before spawn
                // (`attempted_model`) so a non-zero exit / stall / cancel with
                // partial output still carries it. Stored per-message so the UI
                // can show "Ollama · qwen3:32b" even when the model changes
                // mid-thread. `None` for provider-default runs with no flag.
                let candidate_handoffs = if child_run_was_success {
                    marked_handoffs
                        .into_iter()
                        .filter(|candidate| attached_handoff_agents.contains(candidate))
                        .filter(|candidate| {
                            agent_handoff_target_is_allowed(candidate, &handoff_blocked_agents)
                        })
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                let mut agent_msg = DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: turn_continuity,
                    access: None,
                    kind: Default::default(),
                    id: Uuid::new_v4().to_string(),
                    role: MessageRole::Agent,
                    channel: MessageChannel::Main,
                    content: full_response,
                    agent_type: Some(agent_type.clone()),
                    timestamp: Utc::now(),
                    tokens_used,
                    auth_mode: Some(auth_mode_str.clone()),
                    model_tier: tier_label,
                    model: attempted_model.clone(),
                    cost_usd,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    // 0.8.5 — wallclock duration of THIS agent run. Captured
                    // from `run_started_at` (set at the very top of
                    // `make_agent_stream`) to now-commit. Used by the
                    // QP-metrics aggregator to compute avg first-reply
                    // duration per QP version.
                    duration_ms: Some(run_started_at.elapsed().as_millis() as u64),
                    lint_report,
                    target_agent: None,
                    reply_to_message_id: dispatch_trigger_message_id.clone(),
                };

                let linked_files_changed = if let Some(content) =
                    crate::api::discussions::context::attach_files_linked_in_message(
                        &state,
                        &disc_id,
                        &agent_msg.id,
                        &agent_msg.content,
                        workspace_path.as_deref(),
                        &project_path,
                    )
                    .await
                {
                    agent_msg.content = content;
                    true
                } else {
                    false
                };
                // Keep partial text on its original Agent message. A separate
                // System card has no additional cost, and its payload cannot
                // be parsed as a handoff, tool call or attachment.
                let extra_card = interrupted_answer.as_ref().and_then(|content| {
                    let mut card = agent_msg.clone();
                    card.role = MessageRole::System;
                    card.kind = crate::models::MessageKind::Failure;
                    card.content = content.clone();
                    card.lint_report = None;
                    if agent_msg.content.trim().is_empty() {
                        agent_msg = card;
                        None
                    } else {
                        card.id = Uuid::new_v4().to_string();
                        card.tokens_used = 0;
                        card.cost_usd = None;
                        card.duration_ms = None;
                        card.session_continuity = None;
                        Some(card)
                    }
                });
                let card_to_store = extra_card.clone();
                let did = disc_id.clone();
                // Only a denial from this turn's Codex adapter can open a card.
                let mcp_requests = if !stopped_on_cancel && agent_type == AgentType::Codex {
                    acp_session_store.take_tool_requests()
                } else {
                    Vec::new()
                };
                for request in &mcp_requests {
                    agent_msg
                        .content
                        .push_str(&request.markdown(&disc.language));
                }
                let msg = agent_msg.clone();
                let source_agent = agent_type.clone();
                let dispatch_id = dispatch_job_id.clone();
                let checkpoint = if child_run_was_success {
                    runner::resolve_agent_work_dir(workspace_path.as_deref(), &project_path)
                        .ok()
                        .zip(acp_progress_message_id.as_deref())
                        .and_then(|(scope, input_id)| {
                            let acp_delta =
                                runner::AcpSessionStore::tracks_native_delta(&agent_type)
                                    || matches!(
                                        crate::acp::resolve_acp_route(&agent_type),
                                        crate::acp::AcpProductionRoute::AdaptedAcp
                                    );
                            acp_session_store.completion_checkpoint(
                                &agent_type,
                                &scope,
                                !acp_delta,
                                input_id,
                                &agent_msg.id,
                            )
                        })
                } else {
                    None
                };
                let usage_record = crate::db::message_usage::MessageUsage {
                    counters: priced.counters,
                    cost_unknown: priced.cost_unknown,
                };
                // Masked before the closure: the connection stays free meanwhile (KT-2285).
                let ahead = crate::core::stored_redaction::AgentOutputAhead::mask(vec![agent_msg
                    .content
                    .clone()])
                .await;
                match state
                    .db
                    .with_conn(move |conn| {
                        // Recorded before the message that carries the question: only this
                        // record lets an answer raise a budget, and makes its key Kronn's.
                        for request in &mcp_requests {
                            request.record(conn, &did, &msg.id)?;
                        }
                        if let Some((key, ceilings)) = ceiling_request.as_ref() {
                            crate::db::discussion_ceiling_requests::record(
                                conn,
                                &did,
                                key,
                                &crate::db::discussions::format_agent_type(&source_agent),
                                ceilings,
                            )?;
                        }
                        let outcome = if msg.role == MessageRole::System {
                            let order = insert_failure_message(conn, &did, &msg, dispatch_id.as_deref())?;
                            crate::db::discussions::NativeAgentMessageOutcome {
                                sort_order: order, dispatched_agents: Vec::new(),
                            }
                        } else {
                            ahead.scope(|| {
                                crate::db::discussions::insert_native_agent_message_with_audit_documents(
                                    conn,
                                    &did,
                                    &msg,
                                    child_run_was_success,
                                    dispatch_id.as_deref(),
                                    &source_agent,
                                    &candidate_handoffs,
                                    handoffs_enabled,
                                    handoff_paid_limit,
                                    checkpoint.as_ref(),
                                    validation_documents.as_deref(),
                                )
                            })?
                        };
                        if let Some(card) = card_to_store.as_ref() {
                            insert_failure_message(conn, &did, card, dispatch_id.as_deref())?;
                        }
                        // Best effort: the breakdown enriches the totals, and its
                        // absence only means "not reported" — it must never cost
                        // the reply it describes.
                        if let Err(error) =
                            crate::db::message_usage::record(conn, &msg.id, &usage_record)
                        {
                            tracing::warn!("Failed to record message usage: {error}");
                        }
                        if let Some(access) = access_record.as_deref() {
                            if let Err(error) =
                                crate::db::discussions::record_message_access(conn, &msg.id, access)
                            {
                                tracing::warn!("Failed to record the turn's access: {error}");
                            }
                        }
                        Ok(outcome)
                    })
                    .await
                {
                    Ok(outcome) => {
                        if !outcome.dispatched_agents.is_empty() {
                            tracing::info!(
                                discussion_id = %disc_id,
                                source_agent = ?agent_type,
                                targets = ?outcome.dispatched_agents,
                                "scheduled bounded agent handoff"
                            );
                            state.agent_dispatch_notify.notify_one();
                        }
                        // KT-2588 — a card its author took back held a review.
                        if crate::db::discussion_questions::may_take_back(&agent_msg.content) {
                            crate::api::orchestration::release_held_reviews_in_room(
                                &state, &disc_id,
                            )
                            .await;
                        }
                        if linked_files_changed {
                            let _ = state.ws_broadcast.send(
                                crate::models::WsMessage::ContextFilesChanged {
                                    discussion_id: disc_id.clone(),
                                    message_id: agent_msg.id.clone(),
                                },
                            );
                        }
                        // Publish the persisted body before its attachments.
                        crate::api::federation::federate_message(&state, &disc_id, &agent_msg)
                            .await;
                        if let Some(card) = &extra_card {
                            crate::api::federation::federate_message(&state, &disc_id, card).await;
                        }
                    }
                    Err(e) => {
                        tracing::error!("Failed to save agent message: {e}");
                        crate::api::discussions::context::discard_uncommitted_message_files(
                            &state,
                            &disc_id,
                            &agent_msg.id,
                        )
                        .await;
                    }
                }

                // 0.8.8 PR-B — enforce-mode P3 fail-fast (non-destructive). The
                // agent message above is kept (with its red pill); when it
                // carries a fabricated `[src:]` citation, append a System refusal
                // so the human arbitrates a correction. No auto-retry — on a user
                // disc the user decides. Inert outside enforce / when clean.
                let fabricated_count = agent_msg
                    .lint_report
                    .as_ref()
                    .map(|r| r.fabricated_count)
                    .unwrap_or(0);
                if crate::core::anti_halluc::enforce_refusal_needed(
                    crate::core::anti_halluc::current_mode(),
                    fabricated_count,
                ) {
                    let refusal = DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: crate::models::MessageKind::Failure,
                        model: None,
                        lint_report: None,
                        id: Uuid::new_v4().to_string(),
                        role: MessageRole::System,
                        channel: MessageChannel::Main,
                        content: crate::core::anti_halluc::enforce_refusal_message(
                            fabricated_count,
                        ),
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
                        reply_to_message_id: dispatch_trigger_message_id.clone(),
                    };
                    let did_ref = disc_id.clone();
                    let m = refusal.clone();
                    if let Err(e) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::discussions::insert_message(conn, &did_ref, &m)
                        })
                        .await
                    {
                        tracing::warn!("Failed to insert enforce refusal system message: {e}");
                    }
                    tracing::info!(
                        "enforce P3: disc {} agent reply has {} fabricated citation(s) — refusal surfaced",
                        disc_id, fabricated_count
                    );
                }

                // ── Slash-marker fallback (Vibe / Ollama) ──────────────
                // Agents that don't speak MCP can request introspection
                // by emitting `KRONN:DISC_*` lines in their reply. Scan
                // here, resolve each marker against the live disc, and
                // append one System message per marker so the agent
                // sees the answer on its next turn. Cf.
                // `slash_markers.rs` for the parser + resolver.
                //
                // Gated on the same agent set that *doesn't* get the
                // MCP notice in `disc_prompts.rs` — Vibe + Ollama.
                // For other agents we still scan (cheap regex) but
                // only respect markers if the agent actually emitted
                // one — defensive, no behaviour change for them.
                let markers = super::slash_markers::parse_markers(&agent_msg.content);
                if !markers.is_empty() {
                    let resolutions =
                        super::slash_markers::resolve_markers(&state, &disc_id, &markers).await;
                    for body in resolutions {
                        let sys_msg = DiscussionMessage {
                            recovered_partial: false,
                            session_tokens_at_message: None,
                            author_cli_ordinal: None,
                            session_continuity: None,
                            access: None,
                            kind: Default::default(),
                            model: None,
                            lint_report: None,
                            id: Uuid::new_v4().to_string(),
                            role: MessageRole::System,
                            channel: MessageChannel::Main,
                            content: body,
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
                            reply_to_message_id: dispatch_trigger_message_id.clone(),
                        };
                        let did_sys = disc_id.clone();
                        let m = sys_msg.clone();
                        if let Err(e) = state
                            .db
                            .with_conn(move |conn| {
                                crate::db::discussions::insert_message(conn, &did_sys, &m)
                            })
                            .await
                        {
                            tracing::warn!("Failed to insert slash-marker system message: {e}");
                        }
                    }
                    tracing::info!(
                        "Resolved {} slash-marker(s) for disc {}",
                        markers.len(),
                        disc_id
                    );
                }

                // ── KT-1599 — headless permission denials ──────────────
                // `--print` has no permission channel: a refused tool only shows
                // up in the final `result` line. Say so as a System message.
                if !refused_tools.is_empty() {
                    let sys_msg = DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: crate::models::MessageKind::Failure,
                        model: None,
                        lint_report: None,
                        id: Uuid::new_v4().to_string(),
                        role: MessageRole::System,
                        channel: MessageChannel::Main,
                        content: runner::permission_denials_message(&refused_tools),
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
                        reply_to_message_id: dispatch_trigger_message_id.clone(),
                    };
                    let did_sys = disc_id.clone();
                    let m = sys_msg.clone();
                    if let Err(e) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::discussions::insert_message(conn, &did_sys, &m)
                        })
                        .await
                    {
                        tracing::warn!("Failed to persist permission denial notice: {e}");
                    } else {
                        crate::api::federation::federate_message(&state, &disc_id, &sys_msg).await;
                    }
                }

                // ── HTTP provider retry trace ──────────────────────────
                if !provider_retry_trace.is_empty() {
                    let sys_msg = DiscussionMessage {
                        recovered_partial: false,
                        session_tokens_at_message: None,
                        author_cli_ordinal: None,
                        session_continuity: None,
                        access: None,
                        kind: Default::default(),
                        model: None,
                        lint_report: None,
                        id: Uuid::new_v4().to_string(),
                        role: MessageRole::System,
                        channel: MessageChannel::Main,
                        content: format!(
                            "↻ **Provider retry**\n\n{}",
                            provider_retry_trace.join("\n")
                        ),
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
                        reply_to_message_id: dispatch_trigger_message_id.clone(),
                    };
                    let did_sys = disc_id.clone();
                    let m = sys_msg.clone();
                    if let Err(e) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::discussions::insert_message(conn, &did_sys, &m)
                        })
                        .await
                    {
                        tracing::warn!("Failed to persist provider retry trace: {e}");
                    } else {
                        crate::api::federation::federate_message(&state, &disc_id, &sys_msg).await;
                    }
                }

                // Keep both sources under the reply that used them, even when
                // several agents answered the same opening message.
                for call in kronn_tool_calls.iter().chain(&native_tool_calls) {
                    let trace = saved_tool_call(&agent_msg, call);
                    let did = disc_id.clone();
                    if let Err(e) = state
                        .db
                        .with_conn(move |conn| {
                            crate::db::discussions::insert_message(conn, &did, &trace)
                        })
                        .await
                    {
                        tracing::warn!("Failed to insert a tool-call system message: {e}");
                    }
                }

                // Clear the in-flight checkpoint — the final message is now in
                // `messages`, so partial_response would be redundant + would
                // double up at the next backend boot if we left it dangling.
                // Same call also clears the awaiting_agent marker: the agent
                // delivered, this disc is no longer "owed a run". Keeping the
                // flag to 0 ONLY on delivery (not at task-start) means an
                // interruption mid-run stays flagged and the boot reconcile
                // catches it — no blind window.
                let did_clear = disc_id.clone();
                let dispatch_id_for_clear = dispatch_job_id.clone();
                let _ = state
                    .db
                    .with_conn(move |conn| {
                        // Attempt both clears even if the first fails — a `?` here
                        // would leave the awaiting marker stale on a partial-clear
                        // error and trigger needless boot reconcile work.
                        let partial = if let Some(dispatch_id) = dispatch_id_for_clear.as_deref() {
                            crate::db::discussions::clear_partial_response_for_dispatch(
                                conn,
                                &did_clear,
                                dispatch_id,
                            )
                            .map(|_| ())
                        } else {
                            crate::db::discussions::set_partial_response(
                                conn, &did_clear, None, None,
                            )
                        };
                        let awaiting =
                            clear_awaiting_after_terminal(conn, &did_clear, tracked_dispatch);
                        partial.and(awaiting)
                    })
                    .await;

                // ── 0.8.4 (#329 / F9) Auto-archive on validation complete ──
                //
                // When a validation disc emits `KRONN:VALIDATION_COMPLETE`,
                // the agent's part is over. The project stays `Audited`
                // until the human validates: the audit timeline offers that
                // action and opens the archived disc (validate_audit accepts
                // an archived linked disc).
                // Pre-fix the disc stayed visible in the sidebar forever,
                // accumulating one new disc per audit run (Marc-persona
                // discovery during the 0.8.4 Playwright pass: 3 stale
                // "Validation audit AI" discs after a Full + 2 sub-audits).
                //
                // Archiving lifts the noise; the disc stays reachable from the
                // Archives toggle and from the audit timeline.
                //
                // Bootstrap + briefing discs follow the same lifecycle and
                // are handled here too (they ship the *_COMPLETE family).
                if let Some(sig) = stopped_on_signal {
                    if super::signal_should_auto_archive(sig) {
                        let did_archive = disc_id.clone();
                        let archived = state
                            .db
                            .with_conn(move |conn| {
                                crate::db::discussions::update_discussion(
                                    conn,
                                    &did_archive,
                                    None,
                                    Some(true),
                                    None,
                                    None,
                                )
                            })
                            .await;
                        match archived {
                            Ok(true) => tracing::info!(
                                "Auto-archived discussion {} after terminal signal {}",
                                disc_id,
                                sig,
                            ),
                            Ok(false) => tracing::warn!(
                                "Auto-archive of disc {} returned no-op (disc deleted?)",
                                disc_id,
                            ),
                            Err(e) => tracing::warn!(
                                "Auto-archive failed for disc {} on {}: {}",
                                disc_id,
                                sig,
                                e,
                            ),
                        }
                    }
                }

                run_progress.stop(if success {
                    AgentRunStop::Finished
                } else {
                    AgentRunStop::Failed
                });
                let mut done = serde_json::json!({ "message_id": agent_msg.id, "success": success, "tokens_used": tokens_used });
                if let Some(content) = interrupted_answer {
                    done["error"] = serde_json::Value::String(content);
                }
                let _ = tx.send(AgentStreamEvent::Done { data: done }).await;
            }
            Err(failure) => {
                // KT-2261 — typed at the source: a refusal the next try meets again.
                let refused_for_good = failure.kind == runner::StartFailureKind::Refused;
                let e = failure.message;
                // The caller token can now win while the initial HTTP request
                // is still waiting for headers, before an AgentProcess exists.
                // That is an intentional stop, not a provider/preflight
                // failure: do not persist an error bubble or make the dispatch
                // observer requeue it. The durable job is already Cancelled.
                run_progress.stop(if cancel_token.is_cancelled() {
                    AgentRunStop::Cancelled
                } else if crate::agents::acp_start::AcpStartFailure::from_error(&e)
                    .is_some_and(|failure| failure.detail.is_none())
                {
                    AgentRunStop::TimedOut
                } else {
                    AgentRunStop::Failed
                });
                if cancel_token.is_cancelled() {
                    tracing::info!(
                        "Agent start for disc {} cancelled before provider acceptance",
                        disc_id
                    );
                    if let Some(sender) = completion_tx.take() {
                        let _ = sender.send(AgentExecutionOutcome::Finished { success: false });
                    }
                    return;
                }
                tracing::error!("Agent start failed: {}", e);
                // A native agent without full access: said in the user's
                // language, and settled, never deferred and retried.
                let refused_full_access = e.starts_with(runner::NATIVE_FULL_ACCESS_REQUIRED);
                let start_timeout = crate::agents::acp_start::AcpStartFailure::from_error(&e);
                // Both are settled now, in the user's language: deferring them
                // would only repeat the same refusal or wait.
                let settled_now =
                    refused_full_access || start_timeout.is_some() || refused_for_good;
                let e = if refused_full_access {
                    runner::native_refusal_in(&e, &agent_type, &disc.language)
                } else if let Some(timeout) = start_timeout.as_ref() {
                    format!("⚠️ {}", timeout.message(&agent_type, &disc.language))
                } else {
                    e
                };

                let tracked_outcome = completion_tx.as_ref().map(|_| {
                    if settled_now {
                        AgentExecutionOutcome::PreflightFailed {
                            diagnostic: e.clone(),
                            refused: refused_for_good,
                        }
                    } else {
                        agent_start_failure_outcome(&agent_type, &e)
                    }
                });
                if matches!(
                    &tracked_outcome,
                    Some(AgentExecutionOutcome::RuntimeUnavailable { .. })
                ) {
                    // Keep the established durable deferral for absent CLI
                    // binaries. HTTP-native agents are excluded above: an
                    // unavailable proxy/local service must be visible and
                    // explicitly retryable instead of spinning forever.
                    let err = serde_json::json!({ "error": e });
                    let _ = tx.send(AgentStreamEvent::Error { data: err }).await;
                    if let (Some(sender), Some(outcome)) = (completion_tx.take(), tracked_outcome) {
                        let _ = sender.send(outcome);
                    }
                    return;
                }

                // KT-37 — a genuine spawn failure (NOT owed/retried: that path
                // returned above) carries the agent + attempted model so the UI
                // can label the failed turn's provenance. Role stays System.
                let tier_label = match disc_tier {
                    crate::models::ModelTier::Economy => "economy",
                    crate::models::ModelTier::Default => "default",
                    crate::models::ModelTier::Reasoning => "reasoning",
                };
                // KT-1607 — a provider that refuses the prompt as too large says
                // nothing against the model: no catalogue flag, no "model not
                // found" card, but the size and the limit it was held against.
                let size_refusal = runner::is_http_chat_agent(&agent_type)
                    && start_timeout.is_none()
                    && is_prompt_size_refusal(agent_http_status(&e), &e);
                if runner::is_http_chat_agent(&agent_type)
                    && agent_type != AgentType::Ollama
                    && !size_refusal
                {
                    if let (Some(status), Some(model)) =
                        (agent_http_status(&e), attempted_model.as_deref())
                    {
                        // KT-941 — a 404, or a refusal from the proxy's own
                        // allow-list, means the proxy lists this model but
                        // cannot serve it. Mark it unavailable in the catalogue
                        // so the pickers say so and the next launch is refused
                        // up front, naming the model, instead of repeating the
                        // call or quietly running another model.
                        crate::api::lite_llm::flag_unreachable_model(
                            &state.db,
                            &catalog_target_id,
                            model,
                            status,
                            &e,
                        )
                        .await;
                        if agent_type == AgentType::LiteLlm && matches!(status, 400 | 404 | 422) {
                            let endpoint = crate::api::lite_llm::resolve_base_url_pub(
                                http_endpoints.lite_llm.as_deref(),
                            );
                            let model = model.to_string();
                            let raw_error = e.clone();
                            if let Err(db_error) = state
                                .db
                                .with_conn(move |conn| {
                                    crate::db::lite_llm_model_failures::record(
                                        conn, &endpoint, &model, status, &raw_error,
                                    )?;
                                    Ok(())
                                })
                                .await
                            {
                                tracing::warn!(
                                    "Failed to remember LiteLLM model failure: {db_error}"
                                );
                            }
                        }
                    }
                }
                let content = match start_timeout {
                    Some(_) => e.clone(),
                    None if size_refusal => {
                        let local_windows = super::prompt_limit::local_windows(
                            [(agent_type.clone(), attempted_model.clone())],
                            &ollama_context_overrides,
                        )
                        .await;
                        let limit = super::prompt_limit::limit_with_local_windows(
                            &agent_type,
                            attempted_model.as_deref(),
                            &ollama_context_overrides,
                            &local_windows,
                            super::prompt_limit::hard_ceiling(&state).await,
                        );
                        super::start_refusal::prompt_too_large_card(
                            &disc.language,
                            agent_http_status(&e),
                            prompt.len() + extra_context_len,
                            &limit,
                            &e,
                            disc_tier,
                            dispatch_job_id.as_deref(),
                        )
                    }
                    None => agent_start_error_content(
                        &agent_type,
                        attempted_model.as_deref(),
                        disc_tier,
                        &disc.language,
                        &e,
                        dispatch_job_id.as_deref(),
                    )
                    .unwrap_or_else(|| format!("Erreur: {e}")),
                };
                let err_msg = DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: crate::models::MessageKind::Failure,
                    model: attempted_model.clone(),
                    lint_report: None,
                    id: Uuid::new_v4().to_string(),
                    role: MessageRole::System,
                    channel: MessageChannel::Main,
                    content,
                    agent_type: Some(agent_type.clone()),
                    timestamp: Utc::now(),
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: Some(tier_label.to_string()),
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    target_agent: None,
                    reply_to_message_id: dispatch_trigger_message_id.clone(),
                };

                let did = disc_id.clone();
                let error_dispatch_id = dispatch_job_id.clone();
                let err_msg_fed = err_msg.clone();
                if let Err(db_err) = state
                    .db
                    .with_conn(move |conn| {
                        persist_agent_start_error(
                            conn,
                            &did,
                            &err_msg,
                            error_dispatch_id.as_deref(),
                            tracked_dispatch,
                        )
                    })
                    .await
                {
                    tracing::error!("Failed to save agent error message: {db_err}");
                }
                // F1 — let the peer see the turn failed instead of silence.
                crate::api::federation::federate_message(&state, &disc_id, &err_msg_fed).await;

                let err = serde_json::json!({ "error": e });
                let _ = tx.send(AgentStreamEvent::Error { data: err }).await;
                if let (Some(sender), Some(outcome)) = (completion_tx.take(), tracked_outcome) {
                    let _ = sender.send(outcome);
                }
            }
        }
        if let Some(sender) = completion_tx.take() {
            let _ = sender.send(AgentExecutionOutcome::Finished {
                success: tracked_execution_succeeded,
            });
        }
    });

    agent_event_sse(rx, initial_event.take())
}

/// The SSE response of one agent turn: a thin reader mapping channel events to
/// SSE, in the [`agent_run`](crate::core::sse_limits::agent_run) envelope.
/// #234 — a cold local model is silent for minutes; the agent's own stall and
/// global deadlines decide when it is dead, not the transport.
fn agent_event_sse(
    mut rx: tokio::sync::mpsc::Receiver<AgentStreamEvent>,
    initial_event: Option<Event>,
) -> Sse<SseStream> {
    let stream: SseStream = Box::pin(async_stream::try_stream! {
        while let Some(evt) = rx.recv().await {
            match evt {
                AgentStreamEvent::Start => {
                    yield Event::default().event("start").data("{}");
                }
                AgentStreamEvent::Meta { auth_mode } => {
                    yield Event::default().event("meta").data(
                        serde_json::json!({ "auth_mode": auth_mode }).to_string()
                    );
                }
                AgentStreamEvent::Chunk { data } => {
                    yield Event::default().event("chunk").data(data.to_string());
                }
                AgentStreamEvent::Done { data } => {
                    yield Event::default().event("done").data(data.to_string());
                }
                AgentStreamEvent::Log { text } => {
                    yield Event::default().event("log").data(
                        serde_json::json!({ "text": text }).to_string()
                    );
                }
                AgentStreamEvent::Error { data } => {
                    yield Event::default().event("error").data(data.to_string());
                }
                _ => {}
            }
        }
    });

    let stream = prepend_initial_event(stream, initial_event);
    Sse::new(crate::core::sse_limits::agent_run(stream))
}

fn saved_tool_call(reply: &DiscussionMessage, call: &ToolTranscript) -> DiscussionMessage {
    DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: Uuid::new_v4().to_string(),
        role: MessageRole::System,
        channel: MessageChannel::Main,
        content: call.body.clone(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: call.duration_ms,
        target_agent: None,
        reply_to_message_id: Some(reply.id.clone()),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod agent_event_sse_tests {
    use super::*;

    /// Regression for #234 at the discussion stream itself: a model silent
    /// longer than the transport idle limit still reaches the client.
    #[tokio::test(start_paused = true)]
    async fn a_reply_after_a_long_silence_reaches_the_client() {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            tx.send(AgentStreamEvent::Start).await.unwrap();
            tokio::time::sleep(crate::core::sse_limits::IDLE_TIMEOUT * 2).await;
            let data = serde_json::json!({ "text": "late answer" });
            tx.send(AgentStreamEvent::Chunk { data }).await.unwrap();
        });
        let text = crate::core::sse_limits::sse_text(agent_event_sse(rx, None)).await;
        assert!(text.contains("late answer"), "{text}");
        assert!(!text.contains("event: error"), "{text}");
        assert!(text.contains(": keepalive"), "{text}");
    }
}

fn auth_required_system_message(
    agent_type: &AgentType,
    language: &str,
    setup_command: Option<&str>,
) -> DiscussionMessage {
    let agent = crate::agents::runner::agent_settings_label(agent_type);
    let setup = setup_command
        .map(|command| format!(" `{command}`"))
        .unwrap_or_default();
    let content = match language {
        "fr" => format!(
            "Configuration requise : {agent} est installé, mais son authentification n’est pas prête. Lancez{setup} ou ajoutez sa clé dans Réglages › Agents et modèles, puis réessayez."
        ),
        "es" => format!(
            "Configuración necesaria: {agent} está instalado, pero su autenticación no está lista. Ejecuta{setup} o añade su clave en Ajustes › Agentes y modelos y vuelve a intentarlo."
        ),
        "zh" => format!(
            "需要配置。{agent} 尚未完成身份验证。请运行{setup}，或在设置 › 代理与模型中添加密钥，然后重试。"
        ),
        _ => format!(
            "Configuration required: {agent} is installed, but its authentication is not ready. Run{setup} or add its key in Settings › Agents and models, then try again."
        ),
    };
    DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Failure,
        model: None,
        lint_report: None,
        id: Uuid::new_v4().to_string(),
        role: MessageRole::System,
        channel: MessageChannel::Main,
        content,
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

// ═══════════════════════════════════════════════════════════════════════════════
// Orchestration helpers — extracted from orchestrate() to reduce duplication
// ═══════════════════════════════════════════════════════════════════════════════

/// Metadata for SSE chunk events emitted during agent streaming.
pub(super) struct AgentStreamMeta {
    pub(super) agent_name: String,
    pub(super) agent_type: AgentType,
    pub(super) round_label: serde_json::Value,
}

/// Result of running a single agent to completion.
pub(super) struct AgentRunResult {
    pub(super) response: String,
    pub(super) tokens_used: u64,
    /// The process ended normally: neither a failure, a timeout nor a cut.
    pub(super) success: bool,
}

/// Run an agent process to completion, streaming output via tx.
/// Handles stream-json and plain text modes, tool logging, error detection, and token parsing.
/// Does NOT save to DB — caller handles that (format differs per call site).
pub(super) async fn run_agent_streaming(
    mut process: impl runner::AgentIo,
    tx: &tokio::sync::mpsc::Sender<AgentStreamEvent>,
    meta: &AgentStreamMeta,
    agent_type: &AgentType,
    global_timeout: Duration,
) -> AgentRunResult {
    let mut full_response = String::new();
    let mut stream_tokens: u64 = 0;
    let mut stream_json_failure: Option<runner::StreamJsonFailure> = None;
    let mut current_tool: Option<String> = None;
    let is_stream_json = process.output_mode() == runner::OutputMode::StreamJson;
    let raw_stream = process.raw_token_stream();
    let deadline = tokio::time::Instant::now() + global_timeout;

    let mut signal_stop = false;
    // KT-80 — an orchestration round killed at its deadline must say so too.
    // Without this the round fell through to `exit code: None`, the same opaque
    // message the send path stopped producing.
    let mut timeout_reason: Option<AgentTimeoutReason> = None;
    // Shared decoder-loop detector (`is_decoder_loop`, module top). Orchestration
    // runs use the same Claude model and can exhibit the same failure mode; we
    // break out and return whatever text arrived before the loop started.
    let mut last_text_delta = String::new();
    let mut repeat_delta_count: u32 = 0;
    let mut text_blocks = runner::TextBlockJoiner::default();
    loop {
        tokio::select! {
            line = process.next_line() => {
                match line {
                    Some(line) => {
                        if is_stream_json {
                            match runner::parse_claude_stream_line(&line) {
                                runner::StreamJsonEvent::Text(text) => {
                                    // Decoder-loop guard — shared detector.
                                    if is_decoder_loop(&text, &mut last_text_delta, &mut repeat_delta_count) {
                                        tracing::warn!(
                                            "Orchestration agent entered a decoder loop — delta {:?} repeated {} times, aborting",
                                            text.chars().take(40).collect::<String>(),
                                            repeat_delta_count,
                                        );
                                        process.kill().await;
                                        full_response.push_str("\n\n---\n🔁 **Decoder loop detected** — agent killed.");
                                        break;
                                    }
                                    let text = text_blocks.join(text);
                                    full_response.push_str(&text);
                                    if !tx.is_closed() {
                                        let chunk = serde_json::json!({
                                            "text": text, "agent": meta.agent_name,
                                            "agent_type": meta.agent_type, "round": meta.round_label,
                                        });
                                        let _ = tx.send(AgentStreamEvent::Chunk { data: chunk }).await;
                                    }
                                }
                                runner::StreamJsonEvent::Usage { input_tokens, output_tokens, .. } => {
                                    stream_tokens = stream_tokens.max(input_tokens + output_tokens);
                                }
                                runner::StreamJsonEvent::TerminalError(failure) => {
                                    stream_tokens = stream_tokens.max(
                                        failure.input_tokens + failure.output_tokens,
                                    );
                                    stream_json_failure = Some(failure);
                                }
                                runner::StreamJsonEvent::ToolStart(name) => {
                                    // Same reason as the discussion loop: a
                                    // debate round showed a frozen "thinking"
                                    // line for the whole of a long tool call.
                                    if !tx.is_closed() {
                                        let _ = tx.send(AgentStreamEvent::Log {
                                            text: tool_started_log(&name),
                                        }).await;
                                    }
                                    current_tool = Some(name);
                                }
                                // The input is never shown: only the category leaves.
                                runner::StreamJsonEvent::ToolInputDelta(_) => {}
                                runner::StreamJsonEvent::ToolEnd => {
                                    text_blocks.block_ended();
                                    if let Some(ref tool) = current_tool {
                                        if !tx.is_closed() {
                                            let _ = tx.send(AgentStreamEvent::Log {
                                                text: tool_finished_log(tool),
                                            }).await;
                                        }
                                    }
                                    current_tool = None;
                                }
                                // A debate round is scored on its own; rounds do
                                // not resume one another's conversation.
                                runner::StreamJsonEvent::SessionId(_)
                                | runner::StreamJsonEvent::Skip => {}
                            }
                        } else {
                            let nl = if raw_stream || full_response.is_empty() { "" } else { "\n" };
                            full_response.push_str(&format!("{}{}", nl, line));
                            if !tx.is_closed() {
                                let chunk = serde_json::json!({
                                    "text": format!("{}{}", nl, line), "agent": meta.agent_name,
                                    "agent_type": meta.agent_type, "round": meta.round_label,
                                });
                                let _ = tx.send(AgentStreamEvent::Chunk { data: chunk }).await;
                            }
                        }
                        // Same terminal-signal enforcement as the regular run loop:
                        // an orchestrated agent that emits e.g. KRONN:ARCHITECTURE_READY
                        // should hand back to the user, not keep streaming.
                        if let Some(sig) = detect_terminal_signal(&full_response) {
                            tracing::info!("Terminal signal {} detected (orchestration) — stopping agent", sig);
                            full_response = truncate_after_signal(&full_response, sig);
                            signal_stop = true;
                            break;
                        }
                    }
                    None => break,
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                tracing::warn!("Agent {:?} timed out (round: {})", agent_type, meta.round_label);
                timeout_reason = Some(AgentTimeoutReason::Global(global_timeout));
                process.kill().await;
                break;
            }
        }
    }
    if signal_stop {
        process.kill().await;
    }

    let status = process.wait().await;
    process.fix_ownership();
    let success = status.map(|s| s.success).unwrap_or(false);
    let stderr = process.captured_stderr_flushed().await;
    let stderr_text = stderr
        .iter()
        .filter(|line| !line.trim_start().starts_with(runner::CEILING_TRACE_PREFIX))
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");

    if let Some(failure) = stream_json_failure.as_ref() {
        failure.append_to(&mut full_response);
    }

    let answered = success && timeout_reason.is_none() && stream_json_failure.is_none();
    let stopped_early = (!success)
        .then(|| runner::stopped_early_notice(&stderr))
        .flatten();
    // KT-80 — a deliberate kill at the deadline is explained first: an exit code
    // of `None` describes the signal, not the cause, and the reader cannot tell
    // a crash from a watchdog.
    if let Some(reason) = timeout_reason {
        let notice = timeout_notice(reason);
        full_response = if full_response.is_empty() {
            notice
        } else {
            format!("{full_response}\n\n---\n{notice}")
        };
    } else if let Some(notice) = model_stall_notice(&stderr) {
        full_response = if full_response.is_empty() {
            notice
        } else {
            format!("{full_response}\n\n---\n{notice}")
        };
    } else if let Some(notice) = stopped_early {
        // KT-2338 — the CLI ended the turn itself: the answer it had given
        // stays, followed by the reason.
        full_response = if full_response.is_empty() {
            notice.to_string()
        } else {
            format!("{full_response}\n\n---\n{notice}")
        };
    } else if full_response.is_empty() && !success {
        let exit_info = match &status {
            Some(s) => format!("exit code: {:?}", s.code),
            None => "exit status unavailable".to_string(),
        };
        tracing::error!(
            "Agent {:?} exited with error ({}). stderr: {}",
            agent_type,
            exit_info,
            // Char-count truncation — see twin site above for rationale.
            if stderr_text.chars().count() > 500 {
                stderr_text.chars().take(500).collect::<String>()
            } else {
                stderr_text.clone()
            }
        );
        full_response = if stderr_text.is_empty() {
            format!("[Agent exited with error] ({})", exit_info)
        } else {
            format!(
                "[Agent exited with error] ({})\n\n{}",
                exit_info, stderr_text
            )
        };
    } else if full_response.is_empty() {
        full_response = "[No response]".to_string();
    } else if success && stream_json_failure.is_none() {
        full_response = runner::settle_http_answer(agent_type, full_response);
    }

    if !success {
        let all_output = format!("{}\n{}", full_response, stderr_text);
        if let Some(hint) = detect_agent_error_hint(&all_output, agent_type) {
            full_response.push_str(&format!("\n\n{}", hint));
        }
    }

    let tokens_used = if stream_tokens > 0 {
        stream_tokens
    } else if let Some(reported) = process.reported_token_usage() {
        reported
    } else {
        let (cleaned, count) = runner::parse_token_usage(agent_type, &full_response, &stderr);
        if count.is_some_and(|count| count > 0) {
            full_response = cleaned;
        }
        // `messages.tokens_used` is NOT NULL: unmeasured is stored as 0.
        count.unwrap_or(0)
    };

    AgentRunResult {
        response: full_response,
        tokens_used,
        success: answered,
    }
}

/// Run an agent silently (no SSE streaming), return collected text.
/// Used for conversation summarization before debate.
///
/// Generic over [`runner::AgentIo`] (0.8.8 test-seam refactor) so the
/// accumulation + stream-json-vs-raw + teardown logic is unit-testable with
/// a `ScriptedProcess`, without spawning a real CLI. Production passes a real
/// `AgentProcess`; both impl `AgentIo`.
pub(super) async fn run_agent_collect(
    mut process: impl runner::AgentIo,
    global_timeout: Duration,
) -> String {
    let mut output = String::new();
    let mut text_blocks = runner::TextBlockJoiner::default();
    let is_json = process.output_mode() == runner::OutputMode::StreamJson;
    let raw_stream = process.raw_token_stream();
    let deadline = tokio::time::Instant::now() + global_timeout;
    loop {
        tokio::select! {
            line = process.next_line() => {
                match line {
                    Some(l) => {
                        if is_json {
                            match runner::parse_claude_stream_line(&l) {
                                runner::StreamJsonEvent::Text(text) => output.push_str(&text_blocks.join(text)),
                                runner::StreamJsonEvent::ToolEnd => text_blocks.block_ended(),
                                runner::StreamJsonEvent::TerminalError(failure) => {
                                    if !output.is_empty() {
                                        output.push_str("\n\n---\n");
                                    }
                                    output.push_str(&failure.user_message());
                                }
                                _ => {}
                            }
                        } else {
                            if !raw_stream && !output.is_empty() { output.push('\n'); }
                            output.push_str(&l);
                        }
                    }
                    None => break,
                }
            }
            _ = tokio::time::sleep_until(deadline) => {
                tracing::warn!("Agent timed out during silent collection");
                process.kill().await;
                break;
            }
        }
    }
    let _ = process.wait().await;
    output.trim().to_string()
}

/// Render `kronn-internal` tool args as a compact human-readable
/// string for the System-message badge in the disc transcript. The
/// goal is "the user understands at a glance what the agent asked":
///
///   disc_meta             → `disc_meta()`         (no args)
///   disc_get_message(4)   → `disc_get_message(4)` (idx)
///   disc_summarize(0,10)  → `disc_summarize(0..10)` (range)
///
/// Falls through to the raw JSON when the shape is unfamiliar — better
/// to render `{"foo":"bar"}` than to drop the call from the trace.
/// 0.8.6 phase 4 — truncate raw tool args for the `[agent-native: ...]`
/// trace. Some native tools (`Edit`, `Write`) carry large file contents
/// as args — persisting them verbatim would blow up the disc transcript
/// and the banner would be unusable. We keep the start of the JSON, cut
/// on a char boundary (defensive for French / emoji / multi-byte file
/// paths), and append `…` to signal the truncation.
///
/// Single-line collapse : agent stream-JSON sometimes serialises multi-
/// line code blocks with literal `\n` ; we replace those with a space
/// so the persisted trace stays one-line-per-call.
fn truncate_tool_args(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.replace('\n', " ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let mut out: String = collapsed.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn pretty_kronn_args(tool_name: &str, raw_json: &str) -> String {
    let val: serde_json::Value = match serde_json::from_str(raw_json) {
        Ok(v) => v,
        // No JSON yet (rare — empty input deltas) → blank args.
        Err(_) => return String::new(),
    };
    match tool_name {
        "disc_meta" => String::new(),
        "disc_get_message" => {
            let selector = val
                .get("message_id")
                .and_then(|value| value.as_str())
                .map(str::to_owned)
                .or_else(|| val.get("idx").map(|value| value.to_string()))
                .unwrap_or_default();
            let before = val
                .get("before")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            let after = val
                .get("after")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            match (before, after) {
                (0, 0) => selector,
                _ => format!("{}, -{}/+{}", selector, before, after),
            }
        }
        "disc_summarize" => {
            let from = val.get("from").and_then(|v| v.as_i64());
            let to = val.get("to").and_then(|v| v.as_i64());
            let force = val
                .get("force_refresh")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            match (from, to) {
                (Some(f), Some(t)) if force => format!("{}..{}, refresh", f, t),
                (Some(f), Some(t)) => format!("{}..{}", f, t),
                _ => raw_json.to_string(),
            }
        }
        // Unknown tool under the kronn-internal namespace — surface the
        // raw JSON so the user can still tell what was asked.
        _ => raw_json.to_string(),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod pretty_kronn_args_tests {
    use super::pretty_kronn_args;

    #[test]
    fn meta_renders_no_args() {
        assert_eq!(pretty_kronn_args("disc_meta", "{}"), "");
    }

    #[test]
    fn get_message_extracts_idx() {
        assert_eq!(pretty_kronn_args("disc_get_message", r#"{"idx":4}"#), "4");
        assert_eq!(pretty_kronn_args("disc_get_message", r#"{"idx":-1}"#), "-1");
    }

    #[test]
    fn get_message_renders_reference_and_context_window() {
        assert_eq!(
            pretty_kronn_args(
                "disc_get_message",
                r#"{"message_id":"MSG-12345678","before":2,"after":3}"#,
            ),
            "MSG-12345678, -2/+3",
        );
    }

    #[test]
    fn summarize_renders_range() {
        assert_eq!(
            pretty_kronn_args("disc_summarize", r#"{"from":0,"to":10}"#),
            "0..10",
        );
    }

    #[test]
    fn summarize_with_refresh_appends_flag() {
        assert_eq!(
            pretty_kronn_args(
                "disc_summarize",
                r#"{"from":0,"to":5,"force_refresh":true}"#
            ),
            "0..5, refresh",
        );
    }

    #[test]
    fn unknown_tool_falls_back_to_raw_json() {
        let out = pretty_kronn_args("disc_future_tool", r#"{"weird":1}"#);
        assert_eq!(out, r#"{"weird":1}"#);
    }

    #[test]
    fn malformed_json_yields_blank_args() {
        // Corruption / empty deltas → blank rather than panic; the
        // System message still says `[kronn-internal: tool()]` which
        // tells the user the call happened even if we can't show args.
        assert_eq!(pretty_kronn_args("disc_get_message", "not-json"), "");
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod agent_lifecycle_tests {
    use super::{
        agent_http_status, agent_start_error_content, agent_start_failure_outcome,
        auth_required_system_message, cap_agent_response, child_run_counts_as_success,
        configured_agent_global_timeout, connection_mismatch, effective_global_timeout,
        effective_stall_timeout, finish_tracked_preflight, forwards_to_log_panel,
        is_prompt_size_refusal, lift_acp_tool_calls, AgentExecutionOutcome, ConnectionMismatch,
        NON_STREAMING_STALL_TIMEOUT,
    };
    use crate::models::{AgentType, MessageRole};
    use std::time::Duration;

    #[tokio::test]
    async fn an_unavailable_discussion_directory_stops_before_the_agent_and_persists_the_error() {
        use axum::response::IntoResponse;
        use std::sync::Arc;
        use tokio::sync::RwLock;
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        db.with_conn(|conn| {
            conn.execute("INSERT INTO discussions (id, title, agent, language, created_at, updated_at, awaiting_agent)
                VALUES ('invalid/directory', 'directory fixture', 'Codex', 'en', datetime('now'), datetime('now'), 1)", [])?;
            Ok(())
        }).await.unwrap();
        let state = crate::AppState::new_defaults(
            Arc::new(RwLock::new(crate::core::config::default_config())),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        let response = super::make_agent_stream_inner(
            state,
            "invalid/directory".into(),
            None,
            None,
            None,
            None,
            Some(tx),
        )
        .await
        .into_response();
        assert!(matches!(
            rx.await.unwrap(),
            AgentExecutionOutcome::PreflightFailed { .. }
        ));
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&body).contains("Unable to prepare"));
        db.with_read_conn(|conn| {
            let messages = crate::db::discussions::list_messages(conn, "invalid/directory")?;
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].role, MessageRole::System);
            assert!(messages[0].content.contains("Invalid discussion id"));
            let awaiting: bool = conn.query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'invalid/directory'",
                [],
                |row| row.get(0),
            )?;
            assert!(!awaiting);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[test]
    fn missing_sdk_auth_is_an_actionable_system_message_not_an_agent_reply() {
        let message = auth_required_system_message(&AgentType::Vibe, "fr", Some("vibe --setup"));
        assert_eq!(message.role, MessageRole::System);
        assert_eq!(
            message.kind,
            crate::models::MessageKind::Failure,
            "drawn as an error (KT-2242)"
        );
        assert_eq!(message.agent_type, None);
        assert!(message.content.contains("Configuration requise"));
        assert!(message.content.contains("vibe --setup"));
        assert!(!message.content.contains("MISTRAL_API_KEY"));
    }

    // ── #1 — stall watchdog must not apply to non-streaming agents ──
    // (2026-06-23: Codex `exec` is silent on stdout until the very end; the
    // no-chunk stall killed slow-but-healthy runs → empty discussions.)

    #[test]
    fn streaming_agent_keeps_configured_stall() {
        let configured = Duration::from_secs(5 * 60);
        assert_eq!(
            effective_stall_timeout(true, configured, configured_agent_global_timeout(30),),
            configured,
            "Claude (stream-json) must KEEP its short stall — don't regress streaming",
        );
    }

    #[test]
    fn non_streaming_agent_uses_bounded_stall_not_global() {
        let configured = Duration::from_secs(5 * 60);
        // Non-streaming agents bypass the SHORT streaming stall but get a
        // BOUNDED ceiling (not the full 30-min global) so a hung run frees its
        // concurrency slot in reasonable time — the 2026-06-24 clog fix.
        assert_eq!(
            effective_stall_timeout(false, configured, NON_STREAMING_STALL_TIMEOUT),
            NON_STREAMING_STALL_TIMEOUT,
            "Codex/Text agents use the bounded non-streaming stall",
        );
        assert!(
            NON_STREAMING_STALL_TIMEOUT > configured,
            "must outlast the short streaming stall (else slow non-streamers die early)"
        );
        assert!(
            NON_STREAMING_STALL_TIMEOUT < configured_agent_global_timeout(30),
            "must be SHORTER than the global, else a hung run squats its slot too long"
        );
    }

    #[test]
    fn configured_global_timeout_accepts_the_full_ui_range() {
        assert_eq!(
            configured_agent_global_timeout(240),
            Duration::from_secs(240 * 60),
        );
        assert_eq!(
            configured_agent_global_timeout(0),
            Duration::from_secs(60),
            "manually edited zero values must still retain a safety deadline",
        );
    }

    #[test]
    fn ollama_uses_the_explicit_local_budget_without_a_multiplier() {
        assert_eq!(
            effective_global_timeout(&AgentType::Ollama, 30, 137),
            Duration::from_secs(137 * 60),
        );
        assert_eq!(
            effective_global_timeout(&AgentType::ClaudeCode, 30, 137),
            Duration::from_secs(30 * 60),
        );
    }

    #[test]
    fn non_streaming_agent_timeout_can_be_increased_above_the_floor() {
        let configured = Duration::from_secs(20 * 60);
        assert_eq!(
            effective_stall_timeout(false, configured, NON_STREAMING_STALL_TIMEOUT),
            configured,
        );
    }

    #[test]
    fn empty_timeout_notice_names_the_deadline_instead_of_exit_code_none() {
        let notice = super::timeout_notice(super::AgentTimeoutReason::Stall(
            NON_STREAMING_STALL_TIMEOUT,
        ));
        assert!(notice.contains("15 min"));
        assert!(notice.contains("Agent inactivity timeout"));
        assert!(!notice.contains("exit code"));
        assert!(!notice.contains("None"));
    }

    /// KT-932 — a reply that stalled after some text must still say why it
    /// ended: the model's watchdog writes its reason to stderr, and this lifts
    /// it out from among whatever else the run logged.
    /// KT-2107 — the limit journaled for a stop is the one that stopped the run:
    /// a tool call's longer bound, Kronn's own stream limits, or none at all.
    #[test]
    fn the_journaled_stop_carries_the_bound_that_stopped_the_run() {
        use crate::api::worker_time_limit::StopKind;
        let idle = Duration::from_secs(1200);
        let tool = crate::agents::idle_watchdog::tool_stall_reason(
            "OpenCode",
            "cargo test",
            Duration::from_secs(9600),
        );
        assert_eq!(
            super::kronn_stop_of(None, &[tool], idle),
            Some((StopKind::Inactivity, Duration::from_secs(9600))),
            "a stop inside a tool call is not the model's 20 min"
        );
        assert_eq!(
            super::kronn_stop_of(
                Some(&super::AgentTimeoutReason::Global(Duration::from_secs(
                    14400
                ))),
                &[],
                idle
            ),
            Some((StopKind::TimeLimit, Duration::from_secs(14400)))
        );
        assert_eq!(
            super::kronn_stop_of(
                Some(&super::AgentTimeoutReason::Stall(Duration::from_secs(600))),
                &[],
                idle
            ),
            Some((StopKind::Inactivity, Duration::from_secs(600)))
        );
        assert_eq!(
            super::kronn_stop_of(None, &["Agent stalled (no output for soon)".into()], idle),
            Some((StopKind::Inactivity, idle)),
            "an unreadable bound falls back to the model's delay"
        );
        assert_eq!(
            super::kronn_stop_of(None, &["Agent exited with exit code 1".into()], idle),
            None,
            "a run that ended by itself was not stopped by Kronn"
        );
    }

    #[test]
    fn a_model_stall_is_named_in_the_reply_it_cut_short() {
        let reason = crate::agents::idle_watchdog::stall_reason(
            "Ollama",
            Duration::from_secs(900),
            "after 42 chunk(s)",
        );
        let stderr = vec![
            "ollama_tokens:12:3".to_string(),
            format!("  {reason}"),
            "[provider-retry: attempt 1/3 failed]".to_string(),
        ];

        let notice = super::model_stall_notice(&stderr).expect("the stall is found");
        assert_eq!(
            super::kronn_stop_of(None, &stderr, Duration::from_secs(60)),
            Some((
                crate::api::worker_time_limit::StopKind::Inactivity,
                Duration::from_secs(900)
            )),
            "the bound is the one the stop line states"
        );

        assert!(notice.contains("Agent interrupted by Kronn"), "{notice}");
        assert!(
            notice.contains("Ollama sent no data for 15 min"),
            "{notice}"
        );
        assert!(notice.contains("after 42 chunk(s)"), "{notice}");
        assert_eq!(
            super::model_stall_notice(&["Agent exited with exit code 1".to_string()]),
            None,
            "an ordinary failure is not a stall"
        );
    }

    // ── #2 — empty-but-clean-exit child is NOT a batch success ──
    // (made a batch workflow report green Success over 16 empty discs.)

    #[test]
    fn clean_exit_with_real_reply_is_success() {
        assert!(child_run_counts_as_success(
            true,
            "Triage:\n- clear: EW-1 ready to frame"
        ));
    }

    #[test]
    fn clean_exit_with_blank_reply_is_not_success() {
        assert!(
            !child_run_counts_as_success(true, ""),
            "empty reply ≠ success"
        );
        assert!(
            !child_run_counts_as_success(true, "   \n\t  "),
            "whitespace-only ≠ success"
        );
    }

    #[test]
    fn failed_exit_is_never_success_even_with_partial_text() {
        assert!(!child_run_counts_as_success(
            false,
            "partial output before crash"
        ));
    }

    // ── cap_agent_response — the source fix: no multi-MB message reaches
    // the DB / UI, even on the error/kill stderr-capture path. ──

    #[test]
    fn small_response_is_left_untouched() {
        let s = "a normal reply".to_string();
        assert_eq!(cap_agent_response(s.clone(), 2_000_000), s);
    }

    #[test]
    fn oversized_response_is_capped_with_marker() {
        let huge = "x".repeat(3_000_000); // ~2.4 MB Codex dump shape
        let out = cap_agent_response(huge, 2_000_000);
        assert!(
            out.len() <= 2_000_000 + 80,
            "must be bounded near the limit, got {}",
            out.len()
        );
        assert!(out.contains("tronqué"), "must signal truncation");
    }

    #[test]
    fn cap_is_char_boundary_safe_on_utf8() {
        // 'é' is 2 bytes — a cut landing mid-char would panic without the
        // is_char_boundary guard (French stderr / emoji are common).
        let s = "é".repeat(1000); // 2000 bytes
        let out = cap_agent_response(s, 1001); // 1001 lands mid-'é'
                                               // No panic + still valid UTF-8 (String guarantees it if no panic).
        assert!(out.contains("tronqué"));
        assert!(out.len() <= 1001 + 80);
    }

    #[test]
    fn a_rooms_connection_never_refuses_a_native_sibling() {
        // Reported twice from real rooms: three agents mentioned, three
        // placeholders, then only the external one ever answers. The database
        // said why the moment the refusal carried its reason —
        // "the selected external API connection no longer matches this agent
        // target" on every ClaudeCode and OpenCode job in the room.
        //
        // The room was backed by OpenRouter, so its sticky connection serves
        // AgentType::Custom. A sibling targeting a native CLI inherited it and
        // was refused for not being the agent the connection serves.
        assert_eq!(
            connection_mismatch(true),
            ConnectionMismatch::Ignore,
            "a connection inherited from the room says nothing about a native target"
        );
        assert_eq!(
            connection_mismatch(false),
            ConnectionMismatch::Refuse,
            "but a job that NAMES a connection serving another agent is inconsistent \
             and must not be started on something the caller did not ask for"
        );
    }

    #[test]
    fn an_acp_tool_call_lands_in_the_group_under_the_reply() {
        // Reported from a real room: messages read
        // "Je vais essayer d'accéder à ce lien.[ClaudeCode tool: ToolSearch]
        // [ClaudeCode tool: WebFetch]Réponse courte : ..." — the calls inside
        // the sentence, and nothing in the group below where they belong.
        let stderr = vec![
            format!("{}ToolSearch", crate::agents::runner::ACP_TOOL_MARKER),
            format!(
                "{}mcp__kronn-internal__disc_append",
                crate::agents::runner::ACP_TOOL_MARKER
            ),
            "a plain diagnostic line that is not a tool call".to_string(),
        ];
        let mut kronn = Vec::new();
        let mut native = Vec::new();
        lift_acp_tool_calls(&stderr, &mut kronn, &mut native);

        assert_eq!(
            native,
            vec![
                "[agent-native: ToolSearch(status=unknown; arguments not reported)]"
                    .to_string()
                    .into()
            ],
            "an agent's own tool is native"
        );
        assert_eq!(
            kronn,
            vec!["[kronn-internal: disc_append(status=unknown; )]"
                .to_string()
                .into()],
            "and Kronn's own stays in its bucket, as on the CLI path"
        );
    }

    // KT-1975 — the turn shows why a plugin's call failed, as the call's result.
    #[test]
    fn a_failed_plugin_call_shows_its_own_diagnostic_in_the_turn() {
        let mut reader = crate::agents::tool_trace::ClaudeTraceReader::default();
        let lines = [
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__Chrome_DevTools__new_page","input":{"url":"about:blank"}}]}}),
            serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Requesting main frame too early!"}]}}),
        ];
        let stderr: Vec<String> = lines
            .iter()
            .flat_map(|line| reader.read(&line.to_string()))
            .map(|trace| trace.marker())
            .collect();
        let mut kronn = Vec::new();
        let mut native = Vec::new();
        lift_acp_tool_calls(&stderr, &mut kronn, &mut native);
        assert_eq!(
            native,
            vec![
                "[agent-native: mcp__Chrome_DevTools__new_page(status=failed; {\"url\":\"about:blank\"}) → Requesting main frame too early!]"
                    .to_string()
                    .into()
            ]
        );
    }

    // KT-1975 — a plugin that failed to start made no call; the turn still
    // lists it, under its own name.
    #[test]
    fn a_plugin_that_failed_to_start_lands_in_the_turn() {
        let init = serde_json::json!({"type":"system","subtype":"init","mcp_servers":[{"name":"Chrome DevTools","status":"failed"}]});
        let stderr: Vec<String> = crate::agents::tool_trace::ClaudeTraceReader::default()
            .read(&init.to_string())
            .into_iter()
            .map(|trace| trace.marker())
            .collect();
        let mut kronn = Vec::new();
        let mut native = Vec::new();
        lift_acp_tool_calls(&stderr, &mut kronn, &mut native);
        assert_eq!(
            native,
            vec![
                "[agent-native: mcp__Chrome_DevTools(status=failed; arguments not reported)]"
                    .to_string()
                    .into()
            ]
        );
    }

    #[test]
    fn what_the_runtime_writes_is_what_the_transcript_reads() {
        // The two halves live in different files (runner.rs emits, this one
        // lifts). A silent format drift between them would put the calls
        // nowhere at all, with nothing failing.
        let emitted = format!("{}Read", crate::agents::runner::ACP_TOOL_MARKER);
        let mut kronn = Vec::new();
        let mut native = Vec::new();
        lift_acp_tool_calls(&[emitted], &mut kronn, &mut native);
        assert_eq!(native.len(), 1, "the emitted shape must be recognised");
    }

    #[test]
    fn retitled_acp_tool_calls_count_once_per_id_even_with_repeated_start_frames() {
        let start = super::runner::acp_call_marker(Some("first"), "shell");
        let done = crate::agents::tool_trace::from_acp(&serde_json::json!({
            "toolCallId":"first", "title":"git status", "status":"completed",
        }))
        .unwrap();
        let other = super::runner::acp_call_marker(Some("second"), "shell");
        let mut native = Vec::new();
        lift_acp_tool_calls(
            &[start.clone(), start, done.marker(), other],
            &mut Vec::new(),
            &mut native,
        );
        assert_eq!(native.len(), 2);
        assert!(native[0].body.contains("git status(status=completed;"));
        assert!(native[1].body.contains("shell(status=unknown;"));
    }

    #[test]
    fn detailed_tool_calls_replace_empty_markers_and_preserve_distinct_invocations() {
        use crate::agents::tool_trace::{from_acp, from_codex};
        let first = from_codex(&serde_json::json!({
            "id":"mcp-1", "type":"mcp_tool_call", "server":"kronn-internal", "tool":"disc_append",
            "arguments":{"content":"hello", "api_key":"fixture-private"}, "status":"completed",
        }))
        .unwrap();
        let native = from_acp(&serde_json::json!({
            "toolCallId":"bash-1", "title":"Bash", "rawInput":{"command":"echo first"}, "status":"completed",
        })).unwrap();
        let repeated = from_acp(&serde_json::json!({
            "toolCallId":"bash-2", "title":"Bash", "rawInput":{"command":"echo second"}, "status":"failed",
        })).unwrap();
        let lines = [
            format!(
                "{}mcp__kronn-internal__disc_append",
                crate::agents::runner::ACP_TOOL_MARKER
            ),
            first.marker(),
            native.marker(),
            repeated.marker(),
            format!("{}Bash", crate::agents::runner::ACP_TOOL_MARKER),
        ];
        let mut kronn = vec!["[kronn-internal: disc_append()]".to_string().into()];
        let mut native = vec!["[agent-native: Bash()]".to_string().into()];
        lift_acp_tool_calls(&lines, &mut kronn, &mut native);
        assert_eq!(kronn.len(), 1);
        assert_eq!(native.len(), 2, "same tool name is not the same invocation");
        assert!(kronn[0]
            .body
            .starts_with("[kronn-internal: disc_append(status=completed;"));
        assert!(kronn[0].body.contains("hello"));
        assert!(!kronn[0].body.contains("fixture-private"));
        assert!(native[0].body.contains("echo first"));
        assert!(native[1].body.contains("status=failed"));
        assert!(native[1].body.contains("echo second"));
        assert!(lines.iter().all(|line| !forwards_to_log_panel(line)));
    }

    #[test]
    fn legacy_tool_arguments_are_redacted_before_the_display_excerpt() {
        let super::ToolRecord::Native(record) = super::classify_tool_call(
            "Bash",
            r#"{"command":"APP_SECRET=fixture-private echo ok"}"#,
        ) else {
            panic!("expected native tool");
        };
        assert!(!record.contains("fixture-private"));
        assert!(record.contains("REDACTED"));
    }

    #[test]
    fn ordinary_stderr_is_never_mistaken_for_a_tool_call() {
        let mut kronn = Vec::new();
        let mut native = Vec::new();
        lift_acp_tool_calls(
            &[
                "ACP transport failed: broken pipe".to_string(),
                String::new(),
                // The marker with nothing after it is not a call either.
                crate::agents::runner::ACP_TOOL_MARKER.to_string(),
            ],
            &mut kronn,
            &mut native,
        );
        assert!(kronn.is_empty() && native.is_empty());
    }

    #[test]
    fn the_live_log_panel_never_shows_the_marker_the_transcript_consumes() {
        // The contract was pinned on the transcript half only, so the marker
        // reached the log panel verbatim: one `[acp-tool] Bash` per call, and
        // on a successful ACP turn the panel held nothing else. This asserts
        // the half that was missing — what the streaming task forwards.
        let capture = [
            "ACP transport failed: broken pipe".to_string(),
            format!("{}Bash", crate::agents::runner::ACP_TOOL_MARKER),
            format!("{}Bash", crate::agents::runner::ACP_TOOL_MARKER),
            "  ".to_string(),
            "npm warn deprecated".to_string(),
        ];

        let forwarded: Vec<&str> = capture
            .iter()
            .map(|line| line.trim())
            .filter(|line| forwards_to_log_panel(line))
            .collect();

        assert_eq!(
            forwarded,
            vec!["ACP transport failed: broken pipe", "npm warn deprecated"],
            "the panel keeps diagnostics and drops the wire marker"
        );

        // And the transcript still reads the very lines the panel dropped.
        let mut kronn = Vec::new();
        let mut native = Vec::new();
        lift_acp_tool_calls(&capture, &mut kronn, &mut native);
        assert_eq!(
            kronn.len() + native.len(),
            2,
            "both calls still reach the group under the reply"
        );
    }

    #[tokio::test]
    async fn a_tracked_preflight_reports_the_condition_it_detected() {
        // The second path into `PreflightFailed`. It hard-coded "agent
        // execution preflight failed" for all fifteen of its call sites, so a
        // refusal reached agent_dispatch_jobs.last_error carrying nothing —
        // 76 such rows in one instance, none of them diagnosable.
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut slot = Some(tx);
        finish_tracked_preflight(
            &mut slot,
            "the selected external API connection no longer exists",
        );
        assert!(slot.is_none(), "the sender is consumed exactly once");
        let outcome = rx.await.expect("the tracked run must be settled");
        let AgentExecutionOutcome::PreflightFailed { diagnostic, .. } = outcome else {
            panic!("a refused preflight must not be reported as anything else");
        };
        assert_eq!(
            diagnostic,
            "the selected external API connection no longer exists"
        );
        assert_ne!(diagnostic, "agent execution preflight failed");
    }

    #[tokio::test]
    async fn finishing_a_preflight_twice_settles_it_once() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut slot = Some(tx);
        finish_tracked_preflight(&mut slot, "discussion not found");
        // A second call must be a no-op rather than a panic on a taken sender.
        finish_tracked_preflight(&mut slot, "something else entirely");
        let AgentExecutionOutcome::PreflightFailed { diagnostic, .. } = rx.await.unwrap() else {
            panic!("unexpected outcome");
        };
        assert_eq!(
            diagnostic, "discussion not found",
            "the first reason stands"
        );
    }

    #[test]
    fn a_refused_preflight_says_what_it_refused_on() {
        // Two agents vanished from a room twenty seconds after being mentioned,
        // and the only trace was "agent execution preflight failed" — a
        // sentence nobody can act on. Finding the cause meant reading the
        // database. Every refusal now carries the reason Kronn already knew.
        for (agent, error) in [
            (AgentType::ClaudeCode, "Project path not found: /gone/repo"),
            (AgentType::OpenCode, "Project path not found: /gone/repo"),
            (AgentType::Custom, "connection has no endpoint"),
        ] {
            let outcome = agent_start_failure_outcome(&agent, error);
            let AgentExecutionOutcome::PreflightFailed { diagnostic, .. } = outcome else {
                panic!("{agent:?}: a settled refusal must not be deferred as retryable");
            };
            assert_eq!(
                diagnostic, error,
                "{agent:?}: the refusal must carry what it refused on",
            );
            assert_ne!(diagnostic, "agent execution preflight failed");
        }
    }

    #[test]
    fn a_retryable_outage_is_still_told_apart_from_a_settled_refusal() {
        // Keeping the reason must not blur the decision that matters: a missing
        // binary stays deferred, because it can appear between two attempts.
        assert!(matches!(
            agent_start_failure_outcome(&AgentType::Codex, "Binary 'codex' not found"),
            AgentExecutionOutcome::RuntimeUnavailable { .. }
        ));
        assert!(matches!(
            agent_start_failure_outcome(&AgentType::ClaudeCode, "Project path not found: /x"),
            AgentExecutionOutcome::PreflightFailed { .. }
        ));
    }

    #[test]
    fn http_agents_surface_runtime_outages_but_cli_runtime_absence_stays_deferred() {
        // The classification is what changes here — retryable or not — never
        // whether the operator gets to read why.
        assert_eq!(
            agent_start_failure_outcome(&AgentType::LiteLlm, "LiteLLM unreachable at http://proxy"),
            AgentExecutionOutcome::PreflightFailed {
                diagnostic: "LiteLLM unreachable at http://proxy".into(),
                refused: false,
            }
        );
        assert_eq!(
            agent_start_failure_outcome(&AgentType::Ollama, "Ollama unreachable at localhost"),
            AgentExecutionOutcome::PreflightFailed {
                diagnostic: "Ollama unreachable at localhost".into(),
                refused: false,
            }
        );
        assert_eq!(
            agent_start_failure_outcome(&AgentType::Codex, "Binary 'codex' not found"),
            AgentExecutionOutcome::RuntimeUnavailable {
                reason: "Binary 'codex' not found".into()
            }
        );
        assert_eq!(
            agent_start_failure_outcome(
                &AgentType::CopilotCli,
                "Copilot task worker cannot start: phase=auth; failure_kind=invalid_auth"
            ),
            AgentExecutionOutcome::PreflightFailed {
                diagnostic:
                    "Copilot task worker cannot start: phase=auth; failure_kind=invalid_auth".into(),
                refused: false,
            }
        );
    }

    #[test]
    fn a_nul_byte_in_the_command_line_is_a_hard_stop_not_a_deferral() {
        // Issue 201: this exact refusal was deferred and replayed 282 times,
        // every 30 s. A NUL byte does not go away by waiting.
        let kronn_check = "npx cannot start: environment variable ANTHROPIC_API_KEY contains a \
                           NUL byte, which the operating system refuses in a command line.";
        assert_eq!(
            agent_start_failure_outcome(&AgentType::ClaudeCode, kronn_check),
            AgentExecutionOutcome::PreflightFailed {
                diagnostic: kronn_check.into(),
                refused: false,
            },
            "the carrier's name must reach the operator, not a generic preflight message"
        );

        // The OS wording, in case a NUL slips past the pre-spawn check.
        let os_message = "Spawn failed for npx: nul byte found in provided data";
        assert_eq!(
            agent_start_failure_outcome(&AgentType::ClaudeCode, os_message),
            AgentExecutionOutcome::PreflightFailed {
                diagnostic: os_message.into(),
                refused: false,
            }
        );

        // And a genuinely transient absence still defers, as before.
        assert_eq!(
            agent_start_failure_outcome(&AgentType::ClaudeCode, "Binary 'claude' not found"),
            AgentExecutionOutcome::RuntimeUnavailable {
                reason: "Binary 'claude' not found".into()
            }
        );
    }

    #[test]
    fn kt633_nul_failure_persists_a_visible_error_and_settles_the_dispatch() {
        use crate::db::agent_dispatch::{self, DispatchStatus, NewAgentDispatchJob};
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at, awaiting_agent)
            VALUES ('nul-room', 'NUL fixture', datetime('now'), datetime('now'), 1)",
            [],
        )
        .unwrap();
        let mut trigger = crate::api::orchestration::orchestrator_message(
            "nul-trigger".into(),
            "question".into(),
        );
        trigger.role = MessageRole::User;
        crate::db::discussions::insert_message(&conn, "nul-room", &trigger).unwrap();
        agent_dispatch::enqueue(
            &conn,
            NewAgentDispatchJob {
                id: "nul-job",
                discussion_id: "nul-room",
                trigger_message_id: "nul-trigger",
                trigger_sort_order: 0,
                dedupe_key: "nul-once",
                agent_override: Some(&AgentType::ClaudeCode),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        agent_dispatch::claim(&conn, "nul-job").unwrap().unwrap();
        let error = "Spawn failed for npx: nul byte found in provided data";
        let AgentExecutionOutcome::PreflightFailed { diagnostic, .. } =
            agent_start_failure_outcome(&AgentType::ClaudeCode, error)
        else {
            panic!("a deterministic NUL failure must not defer");
        };
        let content = agent_start_error_content(
            &AgentType::ClaudeCode,
            None,
            crate::models::ModelTier::Default,
            "en",
            &diagnostic,
            Some("nul-job"),
        )
        .unwrap_or_else(|| format!("Erreur: {diagnostic}"));
        let mut message =
            crate::api::orchestration::orchestrator_message("nul-error".into(), content);
        message.role = MessageRole::System;
        message.agent_type = Some(AgentType::ClaudeCode);
        super::persist_agent_start_error(&conn, "nul-room", &message, Some("nul-job"), true)
            .unwrap();
        crate::api::discussions::runtime::persist_dispatch_settlement(
            &conn,
            "nul-job",
            "nul-room",
            None,
            crate::db::workflows::BatchChildOutcome::Failed,
            Some(&diagnostic),
            None,
        )
        .unwrap();
        let job = agent_dispatch::get(&conn, "nul-job").unwrap().unwrap();
        assert_eq!(job.status, DispatchStatus::Failed);
        assert_eq!(job.attempts, 1);
        assert_eq!(job.last_error.as_deref(), Some(error));
        assert!(agent_dispatch::list_runnable_ids(&conn, 10)
            .unwrap()
            .is_empty());
        assert!(!agent_dispatch::defer_runtime_unavailable(&conn, "nul-job", 30, error).unwrap());
        let (role, content, dispatch_id): (String, String, String) = conn
            .query_row(
                "SELECT role, content, agent_dispatch_job_id FROM messages WHERE id='nul-error'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(role, "System");
        assert!(content.contains(error));
        assert_eq!(dispatch_id, "nul-job");
        let awaiting: bool = conn
            .query_row(
                "SELECT awaiting_agent FROM discussions WHERE id='nul-room'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!awaiting);
    }

    #[test]
    fn model_http_error_is_a_structured_actionable_system_event() {
        let raw = r#"LiteLLM error 404 Not Found: {"error":{"message":"Vertex details"}}"#;
        let content = agent_start_error_content(
            &AgentType::LiteLlm,
            Some("vertex_ai/mistral-large-2411"),
            crate::models::ModelTier::Default,
            "fr",
            raw,
            Some("job-lite"),
        )
        .expect("404 model errors should be structured");

        let json = content
            .strip_prefix("[kronn:agent-error]\n")
            .expect("system event marker");
        let payload: serde_json::Value = serde_json::from_str(json).expect("valid payload");
        assert_eq!(payload["status"], 404);
        assert_eq!(payload["tier"], "default");
        assert!(payload["summary"].as_str().unwrap().contains("HTTP 404"));
        assert!(payload["summary"]
            .as_str()
            .unwrap()
            .contains("vertex_ai/mistral-large-2411"));
        assert_eq!(payload["detail"], raw);
        assert_eq!(payload["retry_dispatch_id"], "job-lite");
    }

    /// What the runner really writes (`format_provider_failure`): a colon
    /// straight after the status. The nested, escaped body is LiteLLM's own.
    const REAL_VERTEX_404: &str = r#"LiteLLM error 404: Provider response: {"error":{"message":"litellm.NotFoundError: Vertex_aiException - {\n  \"error\": {\n    \"code\": 404,\n    \"message\": \"Publisher Model `projects/enws-common-share-ressources/locations/us-east5/publishers/anthropic/models/claude-sonnet-5` was not found or your project does not have access to it.\",\n    \"status\": \"NOT_FOUND\"\n  }\n}\n","type":null,"param":null,"code":"404"}}"#;
    const REAL_TAGS_401: &str = r#"LiteLLM error 401: Provider response: {"error":{"message":"Not allowed to access model due to tags configuration. Model=vertex_ai/claude-fable-5","type":"auth_error","code":"401"}}"#;

    fn error_event(
        agent: AgentType,
        model: &str,
        language: &str,
        raw: &str,
    ) -> Option<serde_json::Value> {
        agent_start_error_content(
            &agent,
            Some(model),
            crate::models::ModelTier::Default,
            language,
            raw,
            Some("job-1"),
        )
        .map(|content| {
            serde_json::from_str(content.strip_prefix("[kronn:agent-error]\n").unwrap()).unwrap()
        })
    }

    #[test]
    fn a_model_ollama_does_not_have_reads_as_not_pulled_not_as_a_long_prompt() {
        let raw = "Ollama error 404: model “qwen3:8b” is not pulled on this Ollama \
                   (installed: gemma3:12b). Run `ollama pull qwen3:8b`, or choose an \
                   installed model for this tier.";
        let payload = error_event(AgentType::Ollama, "qwen3:8b", "fr", raw)
            .expect("a missing model is a structured model error");
        let summary = payload["summary"].as_str().unwrap();
        assert!(
            summary.contains("ollama pull qwen3:8b") && summary.contains("Réglages"),
            "{summary}"
        );
        assert!(!summary.contains("région"), "{summary}");
        assert_eq!(payload["detail"], raw);
    }

    #[test]
    fn the_status_is_read_from_the_runners_real_error_format() {
        // `404:` used to fail to parse, so a real provider error never reached
        // the model diagnostics (KT-941).
        assert_eq!(agent_http_status(REAL_VERTEX_404), Some(404));
        assert_eq!(agent_http_status(REAL_TAGS_401), Some(401));
        assert_eq!(
            agent_http_status("LiteLLM error 404 after 3 attempts: Provider response: x"),
            Some(404)
        );
        assert_eq!(
            agent_http_status("LiteLLM error 404 Not Found: {}"),
            Some(404)
        );
        assert_eq!(
            agent_http_status("LiteLLM unreachable at http://proxy: connection refused"),
            None
        );
    }

    /// KT-1607 — which provider answers are the prompt being too large, and
    /// which are not: a 413 always, a 400/422 only when it names the window or
    /// the size, never a model refusal, a rate limit or a plain outage.
    #[test]
    fn a_provider_refusing_the_prompt_as_too_large_is_told_apart_from_a_model_refusal() {
        let big = "LiteLlm error 400: Provider response: {\"error\":{\"message\":\"This model's maximum context length is 131072 tokens. However, your messages resulted in 150000 tokens.\"}}";
        assert!(is_prompt_size_refusal(agent_http_status(big), big));
        let vertex = "LiteLlm error 400: Provider response: input token count exceeds the maximum number of tokens allowed";
        assert!(is_prompt_size_refusal(agent_http_status(vertex), vertex));
        let body_limit = "LiteLlm error 413: Provider response: Request Entity Too Large";
        assert!(is_prompt_size_refusal(
            agent_http_status(body_limit),
            body_limit
        ));
        let ollama = "prompt is about 90000 tokens but the context window is 32768 (this model's own trained context window). Sending it would make Ollama silently drop part of the conversation and answer from the remainder, so Kronn refuses instead: shorten the step's input.";
        assert!(is_prompt_size_refusal(agent_http_status(ollama), ollama));

        let model_gone = "LiteLlm error 400: Provider response: model not found";
        assert!(!is_prompt_size_refusal(
            agent_http_status(model_gone),
            model_gone
        ));
        let rate = "LiteLlm error 429: Provider response: token limit reached for this minute";
        assert!(!is_prompt_size_refusal(agent_http_status(rate), rate));
        let timeout = "error sending request: operation took too long";
        assert!(!is_prompt_size_refusal(agent_http_status(timeout), timeout));
    }

    #[test]
    fn a_404_names_the_model_and_says_where_to_change_it_instead_of_dumping_json() {
        let event = error_event(
            AgentType::LiteLlm,
            "vertex_ai/claude-sonnet-5",
            "en",
            REAL_VERTEX_404,
        )
        .expect("a 404 on a listed model is a structured event");

        assert_eq!(event["kind"], "model_error");
        assert_eq!(event["status"], 404);
        let summary = event["summary"].as_str().unwrap();
        assert_eq!(
            summary,
            "Model “vertex_ai/claude-sonnet-5” is not accessible through this proxy (HTTP 404: not found or access denied). Choose another model in Settings › Agents and models › LiteLLM."
        );
        // What the user reads is the sentence, never the proxy's JSON …
        assert!(!summary.contains("Publisher"));
        assert!(!summary.contains('{'));
        // … which stays one click away, verbatim.
        assert_eq!(event["detail"], REAL_VERTEX_404);
    }

    #[test]
    fn the_explanation_is_written_in_the_discussions_language() {
        let fr = error_event(
            AgentType::LiteLlm,
            "vertex_ai/claude-sonnet-5",
            "fr",
            REAL_VERTEX_404,
        )
        .unwrap();
        assert_eq!(
            fr["summary"],
            "Le modèle « vertex_ai/claude-sonnet-5 » n'est pas accessible via ce proxy (HTTP 404 : introuvable ou accès refusé). Choisissez un autre modèle dans Réglages › Agents et modèles › LiteLLM."
        );
        for language in ["es", "zh"] {
            let event = error_event(
                AgentType::LiteLlm,
                "vertex_ai/claude-sonnet-5",
                language,
                REAL_VERTEX_404,
            )
            .unwrap();
            let summary = event["summary"].as_str().unwrap();
            assert!(summary.contains("vertex_ai/claude-sonnet-5"), "{summary}");
            assert!(summary.contains("LiteLLM"), "{summary}");
            assert!(summary.contains("404"), "{summary}");
        }
    }

    #[test]
    fn a_tag_denial_from_the_proxy_is_a_model_error_but_a_bad_key_is_not() {
        let denied = error_event(
            AgentType::LiteLlm,
            "vertex_ai/claude-fable-5",
            "en",
            REAL_TAGS_401,
        )
        .expect("the proxy's allow-list refusal names the model");
        assert_eq!(denied["kind"], "model_error");
        assert_eq!(denied["status"], 401);
        assert!(denied["summary"]
            .as_str()
            .unwrap()
            .contains("Choose another model in Settings › Agents and models › LiteLLM"));

        // A rejected key is not the model's fault: it must not tell the user
        // to swap models.
        let bad_key = error_event(
            AgentType::LiteLlm,
            "claude-sonnet-4-6",
            "en",
            r#"LiteLLM error 401: Provider response: {"error":{"message":"Authentication Error, Invalid proxy server token passed"}}"#,
        )
        .unwrap();
        assert_eq!(bad_key["kind"], "agent_error");
        assert!(!bad_key["summary"]
            .as_str()
            .unwrap()
            .contains("Choose another model"));
    }

    #[test]
    fn the_new_wording_is_litellm_only_other_agents_keep_theirs() {
        let ollama = error_event(
            AgentType::Ollama,
            "qwen3:8b",
            "en",
            "Ollama error 404: Provider response: model not found",
        )
        .unwrap();
        let summary = ollama["summary"].as_str().unwrap();
        assert!(!summary.contains("LiteLLM"), "{summary}");
        assert!(summary.contains("Ollama returned HTTP 404"), "{summary}");
    }

    #[test]
    fn unreachable_http_agent_is_a_structured_retryable_event() {
        let content = agent_start_error_content(
            &AgentType::LiteLlm,
            Some("model-a"),
            crate::models::ModelTier::Default,
            "en",
            "LiteLLM unreachable at http://proxy: connection refused",
            Some("job-lite"),
        )
        .expect("HTTP runtime failures must stay visible");
        let payload: serde_json::Value =
            serde_json::from_str(content.strip_prefix("[kronn:agent-error]\n").unwrap()).unwrap();
        assert_eq!(payload["kind"], "agent_error");
        assert_eq!(payload["status"], serde_json::Value::Null);
        assert_eq!(payload["retry_dispatch_id"], "job-lite");
        assert!(payload["summary"]
            .as_str()
            .unwrap()
            .contains("temporarily unreachable"));
    }

    /// KT-2462 — a request the proxy took and never answered is not reported
    /// as an unreachable proxy.
    #[test]
    fn an_unanswered_request_is_not_summarised_as_unreachable() {
        let raw = "LiteLLM request to http://proxy ended without an answer: Kronn's own request \
                   timeout ended it after 30 min 0 s (error sending request: operation timed out)";
        let payload = error_event(AgentType::LiteLlm, "model-a", "en", raw).unwrap();
        let summary = payload["summary"].as_str().unwrap();
        assert!(!summary.contains("unreachable"), "{summary}");
        assert!(summary.contains("ended without an answer"), "{summary}");
        assert_eq!(payload["detail"], raw);
        assert_eq!(payload["status"], serde_json::Value::Null);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod truncate_tool_args_tests {
    use super::truncate_tool_args;

    #[test]
    fn short_input_passes_through_unchanged() {
        assert_eq!(truncate_tool_args("hello", 120), "hello");
        assert_eq!(
            truncate_tool_args(r#"{"file":"a.rs"}"#, 120),
            r#"{"file":"a.rs"}"#
        );
    }

    #[test]
    fn long_input_truncates_with_ellipsis() {
        let raw = "x".repeat(200);
        let out = truncate_tool_args(&raw, 50);
        // 50 chars + 1 ellipsis = 51
        assert_eq!(out.chars().count(), 51);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn collapses_newlines_to_spaces() {
        // Native tools like `Edit` or `Write` carry multi-line content
        // in their JSON args. We persist as a one-liner so the disc
        // transcript stays readable.
        let raw = "line1\nline2\nline3";
        assert_eq!(truncate_tool_args(raw, 120), "line1 line2 line3");
    }

    #[test]
    fn char_boundary_safe_with_multibyte() {
        // French accents + emoji are multi-byte ; naive [..N] slicing
        // would panic. .chars().take() is boundary-safe by definition.
        let raw = "écoutez 🦀 ".repeat(30);
        let out = truncate_tool_args(&raw, 20);
        assert_eq!(out.chars().count(), 21); // 20 + ellipsis
    }

    #[test]
    fn empty_input_returns_empty() {
        assert_eq!(truncate_tool_args("", 120), "");
    }

    #[test]
    fn input_exactly_at_limit_not_truncated() {
        // Boundary case : input length == max chars → no ellipsis.
        let raw = "x".repeat(50);
        assert_eq!(truncate_tool_args(&raw, 50), "x".repeat(50));
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod run_agent_collect_tests {
    //! Unit tests for the silent-collection loop, driven by a scripted
    //! `AgentIo` (no real subprocess). Pins the raw-vs-stream-json branch,
    //! line accumulation, trimming, and empty-stream handling — the logic
    //! that was previously untestable because it required spawning a CLI.
    use super::run_agent_collect;
    use crate::agents::runner::ScriptedProcess;
    use std::time::Duration;

    const TEST_GLOBAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

    /// Helper: a claude `--output-format stream-json` text-delta line.
    fn text_delta(s: &str) -> String {
        format!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_delta","index":0,"delta":{{"type":"text_delta","text":{}}}}}}}"#,
            serde_json::to_string(s).unwrap()
        )
    }

    #[tokio::test]
    async fn raw_mode_joins_lines_with_newline_and_trims() {
        let proc = ScriptedProcess::raw(["  first", "second", "third  "]);
        let out = run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await;
        assert_eq!(out, "first\nsecond\nthird");
    }

    #[tokio::test]
    async fn empty_stream_yields_empty_string() {
        let proc = ScriptedProcess::raw(Vec::<String>::new());
        let out = run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await;
        assert_eq!(out, "");
    }

    #[tokio::test]
    async fn stream_json_accumulates_only_text_events() {
        // Mix text deltas with a tool-use line + a non-text event ; only the
        // text must survive into the collected summary.
        let proc = ScriptedProcess::stream_json([
            text_delta("Hello "),
            // A tool-start / non-text event the parser classifies as non-Text:
            r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"x","name":"Read","input":{}}}}"#.to_string(),
            text_delta("world"),
        ]);
        let out = run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await;
        assert_eq!(out, "Hello world");
    }

    #[tokio::test]
    async fn stream_json_non_json_falls_back_to_raw_text() {
        // CONTRACT (parse_claude_stream_line, runner.rs): in stream-json mode
        // a NON-JSON line is passed through as raw Text — a deliberate
        // "never silently lose agent output" choice. A valid JSON object with
        // no recognized `type` (e.g. `{}`) IS skipped. This test pins both so
        // the fallback isn't accidentally "fixed" into dropping real output.
        let proc = ScriptedProcess::stream_json([
            "plain log noise".to_string(), // non-JSON → kept as text
            text_delta("real"),            // text_delta → kept
            "{}".to_string(),              // typeless JSON → skipped
        ]);
        let out = run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await;
        assert_eq!(out, "plain log noisereal");
    }

    #[tokio::test]
    async fn a_second_text_block_never_shares_the_closing_fence_line() {
        // Issue #223, collected without SSE.
        let proc = ScriptedProcess::stream_json([
            text_delta("```kronn-question\n{}\n```"),
            r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#
                .to_string(),
            text_delta("Suite du tour relancé."),
        ]);
        let out = run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await;
        assert_eq!(out, "```kronn-question\n{}\n```\n\nSuite du tour relancé.");
    }

    #[tokio::test]
    async fn the_fragments_of_an_http_agent_are_not_split_by_line_breaks() {
        let proc = ScriptedProcess::raw_tokens(["Bon", "jour ", "à tous"]);
        let out = run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await;
        assert_eq!(out, "Bonjour à tous");
    }

    #[tokio::test]
    async fn raw_mode_single_line_no_leading_newline() {
        let proc = ScriptedProcess::raw(["only"]);
        assert_eq!(run_agent_collect(proc, TEST_GLOBAL_TIMEOUT).await, "only");
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod run_agent_streaming_tests {
    //! Unit tests for the SSE-producing agent loop, driven by a scripted
    //! `AgentIo`. These pin the bug-prone paths the 2026-05-28 QA audit
    //! flagged as untested : tool-call event → Log emission, terminal-signal
    //! truncation, decoder-loop abort, and the error-exit message — all
    //! without spawning a CLI or burning tokens.
    use super::{
        run_agent_streaming, stderr_log_line, tool_finished_log, tool_started_log, AgentStreamMeta,
        STDERR_DIAGNOSTIC_LOG,
    };
    use crate::agents::runner::ScriptedProcess;
    use crate::api::discussions::AgentStreamEvent;
    use crate::models::AgentType;
    use std::time::Duration;

    const TEST_GLOBAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

    fn text_delta(s: &str) -> String {
        format!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":{}}}}}}}"#,
            serde_json::to_string(s).unwrap()
        )
    }
    fn tool_start(name: &str) -> String {
        format!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_start","content_block":{{"type":"tool_use","name":"{}"}}}}}}"#,
            name
        )
    }
    fn tool_input(partial: &str) -> String {
        format!(
            r#"{{"type":"stream_event","event":{{"delta":{{"type":"input_json_delta","partial_json":{}}}}}}}"#,
            serde_json::to_string(partial).unwrap()
        )
    }
    fn tool_end() -> String {
        r#"{"type":"stream_event","event":{"type":"content_block_stop"}}"#.to_string()
    }

    fn meta() -> AgentStreamMeta {
        AgentStreamMeta {
            agent_name: "TestAgent".into(),
            agent_type: AgentType::ClaudeCode,
            round_label: serde_json::json!("round-1"),
        }
    }

    /// Drain a finished channel into a Vec for assertions.
    fn drain(mut rx: tokio::sync::mpsc::Receiver<AgentStreamEvent>) -> Vec<AgentStreamEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// KT-80 — the orchestration loop had the same hole as the send path: a
    /// round killed at the configured global deadline produced
    /// `[Agent exited with error] (exit code: None)`, which describes the signal
    /// and hides the cause. Paused clock so the deadline is reached instantly.
    #[tokio::test(start_paused = true)]
    async fn an_orchestration_round_killed_at_the_deadline_says_so() {
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        let proc = ScriptedProcess::hanging();
        let timeout = Duration::from_secs(120 * 60);
        let res = run_agent_streaming(proc, &tx, &meta(), &AgentType::ClaudeCode, timeout).await;

        assert!(
            res.response.contains("120-minute global execution limit"),
            "the round must name the deadline it hit, got {:?}",
            res.response
        );
        assert!(
            !res.response.contains("exit code"),
            "an exit code must not stand in for the explanation: {:?}",
            res.response
        );
    }

    #[tokio::test]
    async fn raw_accumulates_and_sends_chunks() {
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        let proc = ScriptedProcess::raw(["line one", "line two"]);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        assert_eq!(res.response, "line one\nline two");
        assert!(res.success);
        let chunks = drain(rx)
            .into_iter()
            .filter(|e| matches!(e, AgentStreamEvent::Chunk { .. }))
            .count();
        assert_eq!(chunks, 2, "one Chunk per raw line");
    }

    /// KT-2338 — an answer the CLI cut stays, once, with the reason after it, and
    /// its own words get no error hint.
    #[tokio::test]
    async fn a_cut_answer_stays_with_its_reason_and_no_provider_hint() {
        let answer = "The API answers 401 unauthorized";
        let notice = format!(
            "{} Claude Code reached its turn limit. (terminal_reason=max_turns)",
            crate::agents::runner::AGENT_STOPPED_EARLY
        );
        let acp = ScriptedProcess::raw([answer])
            .with_exit(false, Some(1))
            .with_stderr([format!("ACP prompt failed: {notice}")]);
        let result = serde_json::json!({
            "type": "result", "is_error": true, "result": answer, "terminal_reason": "max_turns",
        });
        // The direct route streamed all of it, or only its start.
        let direct = [answer, "The API answers 4"].map(|streamed| {
            ScriptedProcess::stream_json([text_delta(streamed), result.to_string()])
                .with_exit(false, Some(1))
        });
        for proc in std::iter::once(acp).chain(direct) {
            let (tx, _rx) = tokio::sync::mpsc::channel(100);
            let res = run_agent_streaming(
                proc,
                &tx,
                &meta(),
                &AgentType::ClaudeCode,
                TEST_GLOBAL_TIMEOUT,
            )
            .await;
            assert_eq!(res.response.matches(answer).count(), 1, "{}", res.response);
            assert!(
                res.response.starts_with(&format!(
                    "{answer}\n\n---\n{}",
                    crate::agents::runner::AGENT_STOPPED_EARLY
                )),
                "{}",
                res.response
            );
            assert!(!res.success, "a cut answer is no proof the model works");
            assert!(!res.response.contains("/login"), "{}", res.response);
            assert!(!res.response.contains("provider error"), "{}", res.response);
        }
    }

    #[tokio::test]
    async fn stream_json_text_accumulates() {
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        let proc = ScriptedProcess::stream_json([text_delta("Hello "), text_delta("world")]);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        assert_eq!(res.response, "Hello world");
        assert!(drain(rx)
            .iter()
            .any(|e| matches!(e, AgentStreamEvent::Chunk { .. })));
    }

    #[tokio::test]
    async fn a_second_text_block_is_separated_in_the_reply_and_in_the_stream_alike() {
        // Issue #223: a turn relaunched by a Stop hook was glued after the
        // closing fence of the first, so the question card never closed.
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        let proc = ScriptedProcess::stream_json([
            text_delta("```kronn-question\n{}\n```"),
            tool_end(),
            text_delta("Suite du tour relancé."),
        ]);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        let expected = "```kronn-question\n{}\n```\n\nSuite du tour relancé.";
        assert_eq!(res.response, expected);
        let streamed: String = drain(rx)
            .into_iter()
            .filter_map(|event| match event {
                AgentStreamEvent::Chunk { data } => data["text"].as_str().map(str::to_string),
                _ => None,
            })
            .collect();
        assert_eq!(streamed, expected, "the stream must show what is stored");
    }

    #[tokio::test]
    async fn tool_call_emits_a_log_event() {
        // ToolStart → ToolInputDelta → ToolEnd produces TWO Log events — the
        // tool starting, then finishing, both as its category (KT-1120) —
        // and neither pollutes the response text.
        //
        // The start event was added deliberately: emitting only on ToolEnd
        // left the UI frozen for the entire duration of a call (80 s at worst
        // in issue 202) while Kronn already knew which tool was running.
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        let proc = ScriptedProcess::stream_json([
            text_delta("Reading file. "),
            tool_start("Read"),
            tool_input("{\"path\":\"src/lib.rs\"}"),
            tool_end(),
            text_delta("Done."),
        ]);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        // Tool JSON must NOT leak into the prose response. The text after the
        // tool call is a new block, so it starts on a line of its own (#223).
        assert_eq!(res.response, "Reading file. \n\nDone.");
        let logs: Vec<_> = drain(rx)
            .into_iter()
            .filter(|e| matches!(e, AgentStreamEvent::Log { .. }))
            .collect();
        assert_eq!(
            logs.len(),
            2,
            "one Log when the Read tool starts, one when it completes"
        );
        if let AgentStreamEvent::Log { text } = &logs[0] {
            assert_eq!(
                text, "→ Read",
                "the start event announces the tool and nothing else yet"
            );
        }
        if let AgentStreamEvent::Log { text } = &logs[1] {
            assert_eq!(text, "✓ Read", "the completion names the category only");
        }
    }

    /// KT-1120 — the log panel follows the progress frames' no-leak rule: a
    /// tool call whose name and input carry a path, a URL and a token leaves
    /// as its category, and only that.
    #[tokio::test]
    async fn a_tool_call_with_targets_leaves_the_log_as_its_category_only() {
        const PATH: &str = "/Users/alice/secret-project/.env";
        const URL: &str = "https://internal.example.com/admin?key=1";
        const TOKEN: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
        let input = serde_json::json!({
            "file_path": PATH, "command": format!("curl {URL} -H 'Authorization: {TOKEN}'"),
            "url": URL, "description": TOKEN, "pattern": TOKEN, "path": PATH,
        })
        .to_string();
        let tools = [
            "Read",
            "Bash",
            "WebFetch",
            "Agent",
            "mcp__github__create_issue",
            "read_secret_file",
        ];
        let mut script = Vec::new();
        for tool in tools {
            script.extend([tool_start(tool), tool_input(&input), tool_end()]);
        }
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        run_agent_streaming(
            ScriptedProcess::stream_json(script),
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        let logs: Vec<String> = drain(rx)
            .into_iter()
            .filter_map(|event| match event {
                AgentStreamEvent::Log { text } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(
            logs,
            [
                "→ Read",
                "✓ Read",
                "→ Execute",
                "✓ Execute",
                "→ Web",
                "✓ Web",
                "→ Think",
                "✓ Think",
                "→ Mcp",
                "✓ Mcp",
                "→ Other",
                "✓ Other",
            ]
        );
        // The discussion stream builds its lines with the same two helpers.
        for tool in tools {
            for line in [tool_started_log(tool), tool_finished_log(tool)] {
                for leak in [PATH, URL, TOKEN, "github", "secret", "/", "http"] {
                    assert!(!line.contains(leak), "{line:?} leaks {leak:?}");
                }
            }
        }
    }

    /// A stderr diagnostic reaches the log as a fixed notice, once: its text can
    /// name a path, a URL or a token.
    #[test]
    fn a_stderr_diagnostic_reaches_the_log_as_a_fixed_notice_only() {
        let lines = [
            "Could not open /Users/alice/private/project/src/lib.rs; endpoint https://internal.example.com/admin unavailable",
            "auth failed for ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        ]
        .map(String::from);
        let mut announced = false;
        let text = stderr_log_line(&lines, &mut announced).expect("the diagnostic is announced");
        assert_eq!(text, STDERR_DIAGNOSTIC_LOG);
        for leak in ["/", "http", "alice", "internal", "ghp_"] {
            assert!(!text.contains(leak), "{text:?} leaks {leak:?}");
        }
        assert_eq!(
            stderr_log_line(&lines, &mut announced),
            None,
            "once per run"
        );
        let mut fresh = false;
        assert_eq!(stderr_log_line(&[String::new()], &mut fresh), None);
        let marker = format!("{} Bash", crate::agents::runner::ACP_TOOL_MARKER);
        assert_eq!(stderr_log_line(&[marker], &mut fresh), None);
        assert!(!fresh, "a tool marker alone is no diagnostic");
    }

    #[tokio::test]
    async fn terminal_signal_stops_and_truncates() {
        // A KRONN:* terminal marker mid-stream must stop the loop and
        // truncate everything after the signal — the agent hands back to
        // the user instead of streaming on.
        let (tx, rx) = tokio::sync::mpsc::channel(100);
        let proc = ScriptedProcess::raw([
            "Architecture proposed.",
            "KRONN:ARCHITECTURE_READY",
            "this trailing line must never be reached",
        ]);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        assert!(res.response.contains("Architecture proposed."));
        assert!(
            !res.response.contains("trailing line must never be reached"),
            "content after the terminal signal must be truncated: {:?}",
            res.response
        );
        let _ = drain(rx);
    }

    #[tokio::test]
    async fn decoder_loop_is_detected_and_aborted() {
        // The same text delta repeated past MAX_REPEAT_DELTAS (50) is the
        // extended-thinking decoder-loop failure (EW-7189). The loop must
        // kill the agent and append a marker rather than stream forever.
        let mut lines = Vec::new();
        for _ in 0..60 {
            lines.push(text_delta("RepeatedChunk")); // ≥3 chars, non-empty
        }
        let (tx, rx) = tokio::sync::mpsc::channel(500);
        let proc = ScriptedProcess::stream_json(lines);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        assert!(
            res.response.contains("Decoder loop detected"),
            "expected decoder-loop abort marker, got: {:?}",
            res.response.chars().rev().take(80).collect::<String>()
        );
        let _ = drain(rx);
    }

    #[tokio::test]
    async fn failed_fable_result_surfaces_structured_quota_instead_of_no_output() {
        let fable_429 = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"You've hit your org's monthly spend limit · run /usage-credits to manage your plan.","api_error_status":429,"terminal_reason":"api_error","cost_usd":0,"usage":{"input_tokens":0,"output_tokens":0}}"#;
        let (tx, rx) = tokio::sync::mpsc::channel(10);
        let proc = ScriptedProcess::stream_json([fable_429]).with_exit(false, Some(1));
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);

        assert!(
            res.response.contains("monthly spend limit"),
            "got: {:?}",
            res.response
        );
        assert!(res.response.contains("HTTP 429"), "got: {:?}", res.response);
        assert!(
            res.response.contains("terminal_reason=api_error"),
            "got: {:?}",
            res.response
        );
        assert!(
            !res.response.contains("No output captured"),
            "got: {:?}",
            res.response
        );
        let _ = drain(rx);
    }

    #[tokio::test]
    async fn empty_response_with_failed_exit_formats_error() {
        // No output + non-zero exit → the "[Agent exited with error]" message
        // so the user sees a diagnostic instead of a blank reply.
        let (tx, rx) = tokio::sync::mpsc::channel(10);
        let proc = ScriptedProcess::stream_json(Vec::<String>::new())
            .with_exit(false, Some(1))
            .with_stderr(["boom: something failed"]);
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        assert!(
            res.response.contains("[Agent exited with error]"),
            "got: {:?}",
            res.response
        );
        assert!(
            res.response.contains("boom: something failed"),
            "stderr should surface: {:?}",
            res.response
        );
        let _ = drain(rx);
    }

    #[tokio::test]
    async fn empty_response_clean_exit_is_no_response() {
        let (tx, rx) = tokio::sync::mpsc::channel(10);
        let proc = ScriptedProcess::stream_json(Vec::<String>::new()); // success, no output
        let res = run_agent_streaming(
            proc,
            &tx,
            &meta(),
            &AgentType::ClaudeCode,
            TEST_GLOBAL_TIMEOUT,
        )
        .await;
        drop(tx);
        assert_eq!(res.response, "[No response]");
        let _ = drain(rx);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod resume_delta_tests {
    //! KT-562 — what a resumed turn actually sends. Every wrong answer here is
    //! an invisible one: the agent replies confidently to a history it was
    //! never given.
    use super::runner;
    use super::{messages_not_yet_seen, resume_with_delta_if_possible, settle_turn_continuity};
    use crate::agents::runner::AcpSessionStore;
    use crate::models::{AgentType, DiscussionMessage, MessageChannel, MessageRole};
    use chrono::Utc;

    #[test]
    fn http_tool_duration_requires_an_adjacent_matching_execution() {
        let marker = r#"kronn_http_tool_exec:{"version":1,"turn":1,"name":"read_file","ok":true,"duration_ms":17}"#;
        let old = r#"kronn_http_tool_exec:{"version":1,"turn":1,"name":"read_file","ok":true}"#;
        let read = "[kronn-internal: read_file() → ok]";
        let lines = [
            marker,
            read,
            read,
            old,
            read,
            marker,
            "[kronn-internal: qa_list() → ok]",
            marker,
            "diagnostic",
            read,
        ]
        .map(String::from);
        let calls = super::http_tool_calls(&lines, &Default::default());
        assert_eq!(
            calls
                .iter()
                .map(|call| call.duration_ms)
                .collect::<Vec<_>>(),
            [Some(17), None, None, None, None]
        );
    }

    #[test]
    fn tool_duration_is_saved_on_the_matching_system_message_only() {
        use crate::agents::tool_trace::{from_codex, ToolCallTimer};
        let mut timer = ToolCallTimer::default();
        let mut event = |id, status, ms| {
            let trace = from_codex(&serde_json::json!({
                "id":id, "type":"command_execution", "command":"pwd", "status":status,
            }))
            .unwrap();
            timer.marker(trace, ms)
        };
        let lines = [
            event("a", "in_progress", 1),
            event("b", "completed", 25),
            event("a", "completed", 86),
        ];
        let mut native = Vec::new();
        super::lift_acp_tool_calls(&lines, &mut Vec::new(), &mut native);
        let mut reply = message("a", MessageRole::Agent);
        reply.duration_ms = Some(999);
        let first = super::saved_tool_call(&reply, &native[0]);
        let second = super::saved_tool_call(&reply, &native[1]);
        assert_eq!(first.content, second.content);
        assert_eq!(first.duration_ms, Some(85));
        assert_eq!(second.duration_ms, None);
    }

    #[test]
    fn saved_tool_calls_identify_the_reply_when_two_agents_share_a_trigger() {
        for (id, body) in [
            ("a", "[agent-native: Bash()]"),
            ("b", "[kronn-internal: list_files()]"),
        ] {
            let mut reply = message(id, MessageRole::Agent);
            reply.reply_to_message_id = Some("shared-prompt".into());
            let trace = super::saved_tool_call(&reply, &body.to_owned().into());
            assert_eq!(trace.role, MessageRole::System);
            assert_eq!(trace.content, body);
            assert_eq!(trace.reply_to_message_id.as_deref(), Some(id));
        }
    }

    fn message(id: &str, role: MessageRole) -> DiscussionMessage {
        DiscussionMessage {
            id: id.to_string(),
            role,
            channel: MessageChannel::Main,
            content: format!("content of {id}"),
            agent_type: Some(AgentType::ClaudeCode),
            timestamp: Utc::now(),
            tokens_used: 0,
            session_tokens_at_message: None,
            recovered_partial: false,
            auth_mode: None,
            model_tier: None,
            model: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            source_msg_id: None,
            duration_ms: None,
            lint_report: None,
            target_agent: None,
            reply_to_message_id: None,
        }
    }

    fn seed_completed_checkpoint(
        conn: &rusqlite::Connection,
        discussion_id: &str,
        agent_type: &str,
        runtime: &str,
        scope: &str,
        session_id: &str,
    ) -> anyhow::Result<()> {
        use crate::db::acp_runtime_sessions::{self, SessionKey, TurnCompletion};
        let key = SessionKey {
            discussion_id: discussion_id.into(),
            agent_type: agent_type.into(),
            runtime: runtime.into(),
            project_scope: scope.into(),
        };
        acp_runtime_sessions::begin_turn(conn, &key, session_id, "fixture-completed-turn")?;
        assert!(acp_runtime_sessions::complete_turn(
            conn,
            &TurnCompletion {
                key,
                turn_id: "fixture-completed-turn".into(),
                input_message_id: "m1".into(),
                output_message_id: "own-reply".into(),
            }
        )?);
        Ok(())
    }

    #[test]
    fn delta_rendering_preserves_peer_messages_and_ignores_old_summary_offsets() {
        let disc: crate::models::Discussion = serde_json::from_value(serde_json::json!({
            "id": "render-delta", "title": "Delta", "agent": "OpenCode", "language": "en",
            "participants": ["OpenCode"], "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
            "messages": [message("peer", MessageRole::Agent), message("human", MessageRole::User)],
            "pin_first_message": true, "summary_cache": "OLD_ALREADY_SEEN_SUMMARY", "summary_up_to_msg_idx": 90
        })).unwrap();
        let prompt =
            crate::api::disc_prompts::build_agent_delta_prompt(&disc, &AgentType::OpenCode, 0);
        assert!(prompt.contains("content of peer"));
        assert!(prompt.contains("content of human"));
        assert!(!prompt.contains("OLD_ALREADY_SEEN_SUMMARY"));
        assert!(!prompt.contains("INSTRUCTIONS DU PROTOCOLE"));
    }

    #[test]
    fn delta_rendering_does_not_silently_truncate_an_unseen_message_to_fit_the_budget() {
        let mut first = message("unseen-first", MessageRole::User);
        first.content.push_str(&"x".repeat(1000));
        let disc: crate::models::Discussion = serde_json::from_value(serde_json::json!({
            "id": "render-delta", "title": "Delta", "agent": "OpenCode", "language": "en",
            "participants": ["OpenCode"], "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
            "messages": [first, message("unseen-last", MessageRole::User)]
        })).unwrap();
        let full = super::build_agent_prompt(&disc, &AgentType::OpenCode, usize::MAX);
        let delta = crate::api::disc_prompts::build_agent_delta_prompt(
            &disc,
            &AgentType::OpenCode,
            usize::MAX,
        );
        assert!(!full.contains("content of unseen-first"));
        assert!(delta.contains("content of unseen-first"));
        assert!(delta.contains("content of unseen-last"));
        // The discussion's size gate must reject this oversized delta and
        // use the honest bounded full prompt, not certify omitted input.
        assert!(delta.len() >= full.len());
    }

    #[test]
    fn everything_written_since_the_marker_travels_not_only_the_last_message() {
        // The case that makes "just send the new message" wrong: between the
        // agent's own reply and its next turn, the human AND another agent
        // wrote. Both must reach it.
        let history = vec![
            message("m1", MessageRole::User),
            message("m2", MessageRole::Agent),
            message("m3", MessageRole::User),
            message("m4", MessageRole::Agent),
            message("m5", MessageRole::User),
        ];
        let unseen = messages_not_yet_seen(&history, "m2").expect("a delta exists");
        let ids: Vec<_> = unseen.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m3", "m4", "m5"]);
    }

    #[test]
    fn a_marker_that_left_the_history_forces_the_full_prompt() {
        // Edited away, pruned, discussion rebuilt: the slice would be a guess,
        // so there must be no slice at all.
        let history = vec![message("m1", MessageRole::User)];
        assert!(messages_not_yet_seen(&history, "gone").is_none());
        assert!(messages_not_yet_seen(&[], "m1").is_none());
    }

    #[test]
    fn nothing_new_since_the_marker_is_not_a_delta() {
        // Resuming here would send an empty turn.
        let history = vec![
            message("m1", MessageRole::User),
            message("m2", MessageRole::Agent),
        ];
        assert!(messages_not_yet_seen(&history, "m2").is_none());
    }

    #[test]
    fn the_marker_itself_is_never_repeated() {
        // It is the last message the agent SAW, so re-sending it would show it
        // its own reply a second time.
        let history = vec![
            message("m1", MessageRole::User),
            message("m2", MessageRole::Agent),
            message("m3", MessageRole::User),
        ];
        let unseen = messages_not_yet_seen(&history, "m2").expect("a delta exists");
        assert_eq!(unseen.len(), 1);
        assert_eq!(unseen[0].id, "m3");
    }

    #[tokio::test]
    async fn delta_decision_checkpoints_the_input_boundary_not_the_future_reply() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let store = AcpSessionStore::new(db.clone(), "delta-discussion");
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('delta-discussion', 'Delta', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let scope = crate::agents::runner::resolve_agent_work_dir(Some("."), ".").unwrap();
        let scope_for_db = scope.to_string_lossy().into_owned();
        db.with_conn(move |conn| {
            seed_completed_checkpoint(
                conn,
                "delta-discussion",
                "OpenCode",
                "opencode_acp_v1",
                &scope_for_db,
                "native-id",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let discussion: crate::models::Discussion = serde_json::from_value(serde_json::json!({
            "id": "delta-discussion",
            "project_id": null,
            "title": "Delta",
            "agent": "OpenCode",
            "language": "en",
            "participants": ["OpenCode"],
            "messages": [message("m1", MessageRole::User), message("own-reply", MessageRole::Agent), message("m2", MessageRole::User)],
            "message_count": 3,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let (prompt, resume_id, checkpoint, continuity) = resume_with_delta_if_possible(
            &store,
            &AgentType::OpenCode,
            Some("."),
            ".",
            &discussion,
            0,
            "full prompt with m1 and m2 ".repeat(200),
            false,
        )
        .await;
        assert_eq!(resume_id.as_deref(), Some("native-id"));
        assert_eq!(checkpoint.as_deref(), Some("m2"));
        assert!(prompt.contains("content of m2"));
        assert_eq!(
            continuity,
            Some(crate::models::SessionContinuity::resumed())
        );
    }

    #[tokio::test]
    async fn delta_without_a_size_gain_keeps_the_full_prompt_and_declines_resume() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let store = AcpSessionStore::new(db.clone(), "delta-no-gain");
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('delta-no-gain', 'Delta', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let scope = crate::agents::runner::resolve_agent_work_dir(Some("."), ".").unwrap();
        let scope_for_db = scope.to_string_lossy().into_owned();
        db.with_conn(move |conn| {
            seed_completed_checkpoint(
                conn,
                "delta-no-gain",
                "OpenCode",
                "opencode_acp_v1",
                &scope_for_db,
                "native-id",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let discussion: crate::models::Discussion = serde_json::from_value(serde_json::json!({
            "id": "delta-no-gain",
            "project_id": null,
            "title": "Delta",
            "agent": "OpenCode",
            "language": "en",
            "participants": ["OpenCode"],
            "messages": [message("m1", MessageRole::User), message("own-reply", MessageRole::Agent), message("m2", MessageRole::User)],
            "message_count": 3,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let full_prompt = "short full prompt".to_owned();
        let (prompt, resume_id, checkpoint, continuity) = resume_with_delta_if_possible(
            &store,
            &AgentType::OpenCode,
            Some("."),
            ".",
            &discussion,
            0,
            full_prompt.clone(),
            false,
        )
        .await;
        assert_eq!(prompt, full_prompt);
        assert_eq!(resume_id, None);
        assert_eq!(checkpoint.as_deref(), Some("m2"));
        assert_eq!(
            continuity,
            Some(crate::models::SessionContinuity::new_because(
                crate::models::SessionContinuityReason::DeltaNotSmaller
            ))
        );
    }

    /// KT-1202 — a resume the runtime refused is what the reply records, not
    /// the "resumed" the launch had planned; without a refusal the plan stands.
    #[test]
    fn a_refused_resume_overrides_the_planned_continuity() {
        use crate::models::{SessionContinuity, SessionContinuityReason as Reason};
        assert_eq!(
            settle_turn_continuity(
                Some(Reason::SessionExpired),
                Some(SessionContinuity::resumed())
            ),
            Some(SessionContinuity::fallback_because(Reason::SessionExpired))
        );
        assert_eq!(
            settle_turn_continuity(None, Some(SessionContinuity::resumed())),
            Some(SessionContinuity::resumed())
        );
        assert_eq!(settle_turn_continuity(None, None), None);
    }

    /// KT-1202 — a turn that cannot resume records why: nothing stored yet,
    /// or a conversation recorded for another directory.
    #[tokio::test]
    async fn a_fresh_turn_records_why_it_did_not_resume() {
        use crate::models::{SessionContinuity, SessionContinuityReason as Reason};
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let store = AcpSessionStore::new(db.clone(), "fresh-turn");
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('fresh-turn', 'Fresh', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let discussion: crate::models::Discussion = serde_json::from_value(serde_json::json!({
            "id": "fresh-turn", "project_id": null, "title": "Fresh", "agent": "OpenCode",
            "language": "en", "participants": ["OpenCode"],
            "messages": [message("m1", MessageRole::User), message("own-reply", MessageRole::Agent), message("m2", MessageRole::User)],
            "message_count": 3,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let decide = || {
            resume_with_delta_if_possible(
                &store,
                &AgentType::OpenCode,
                Some("."),
                ".",
                &discussion,
                0,
                "full prompt with m1 and m2 ".repeat(200),
                false,
            )
        };
        let (_, resume_id, _, continuity) = decide().await;
        assert_eq!(resume_id, None);
        assert_eq!(
            continuity,
            Some(SessionContinuity::new_because(Reason::NoStoredId))
        );

        db.with_conn(|conn| {
            seed_completed_checkpoint(
                conn,
                "fresh-turn",
                "OpenCode",
                "opencode_acp_v1",
                "/another/worktree",
                "native-id",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let (_, resume_id, _, continuity) = decide().await;
        assert_eq!(resume_id, None);
        assert_eq!(
            continuity,
            Some(SessionContinuity::new_because(Reason::ScopeChanged))
        );

        // A runtime that never resumes records nothing.
        let (_, _, _, continuity) = resume_with_delta_if_possible(
            &store,
            &AgentType::Ollama,
            Some("."),
            ".",
            &discussion,
            0,
            "full".into(),
            false,
        )
        .await;
        assert_eq!(continuity, None);
    }

    /// KT-621 review — the CLI-print resumability probe checks for a
    /// `--print --resume` `<id>.jsonl` file, which an ACP-adapter session id
    /// never has. Before the fix that probe still ran whenever
    /// `AcpSessionStore::tracks_cli_print` was true (Claude), regardless of
    /// which route actually produced the id, so it always missed for an
    /// adapted Claude session and silently forced a full prompt on every
    /// turn — the adapter's delta continuation never fired.
    #[tokio::test]
    #[serial_test::serial(acp_adapter_env_toggle)]
    async fn adapted_claude_resume_is_not_gated_by_the_print_resume_file_probe() {
        struct RestoreAdapterEnv(Option<std::ffi::OsString>);
        impl Drop for RestoreAdapterEnv {
            fn drop(&mut self) {
                if let Some(value) = self.0.as_ref() {
                    crate::core::child_env::set_var("KRONN_ACP_ADAPTER_CLAUDE", value);
                } else {
                    crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
                }
            }
        }
        let _restore =
            RestoreAdapterEnv(crate::core::child_env::var_os("KRONN_ACP_ADAPTER_CLAUDE"));
        crate::core::child_env::set_var("KRONN_ACP_ADAPTER_CLAUDE", "1");

        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let store = AcpSessionStore::new(db.clone(), "adapted-claude-disc");
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('adapted-claude-disc', 'Adapted', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let scope = crate::agents::runner::resolve_agent_work_dir(Some("."), ".").unwrap();
        let scope_for_db = scope.to_string_lossy().into_owned();
        db.with_conn(move |conn| {
            seed_completed_checkpoint(
                conn,
                "adapted-claude-disc",
                "ClaudeCode",
                "claude_cli_adapter_v1",
                &scope_for_db,
                // Never a real `--print --resume` conversation id — an
                // adapter-minted id has no matching `.jsonl` file anywhere,
                // by construction, so this proves the probe was skipped
                // rather than having happened to pass.
                "adapter-session-with-no-print-file",
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let discussion: crate::models::Discussion = serde_json::from_value(serde_json::json!({
            "id": "adapted-claude-disc", "project_id": null, "title": "Adapted", "agent": "ClaudeCode",
            "language": "en", "participants": ["ClaudeCode"],
            "messages": [message("m1", MessageRole::User), message("own-reply", MessageRole::Agent), message("m2", MessageRole::User)],
            "message_count": 3,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let (prompt, resume_id, checkpoint, _) = resume_with_delta_if_possible(
            &store,
            &AgentType::ClaudeCode,
            Some("."),
            ".",
            &discussion,
            0,
            "full prompt with m1 and m2 ".repeat(200),
            false,
        )
        .await;

        assert_eq!(
            resume_id.as_deref(),
            Some("adapter-session-with-no-print-file"),
            "the adapter's own recorded session must be resumed without a --print file probe"
        );
        assert_eq!(checkpoint.as_deref(), Some("m2"));
        assert!(prompt.contains("content of m2"));
        assert!(!prompt.contains("content of m1"));
    }

    /// KT-621 — the production chain, not the helper in isolation: the exact
    /// decision function above, feeding the exact `start_agent_with_config`
    /// NativeAcp route (only its I/O boundary is a fixture), against an
    /// on-disk database closed and reopened between turns — the way a
    /// backend restart or a second HTTP request actually behaves. A peer
    /// message written between turns must survive the delta untouched, and
    /// the runtime's own reply from turn 1 must never come back.
    #[tokio::test]
    async fn two_turns_through_the_real_decision_and_spawn_chain_survive_a_db_reopen() {
        use crate::acp::{
            AcpAgent, AcpCapability, AcpConfigOption, AcpError as TransportError, AcpInitialize,
            AcpNegotiatedCapabilities, AcpSessionEvent, AcpSessionTarget, AcpTransport,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Mutex as StdMutex;

        struct ChainTransport {
            created: AtomicUsize,
            resumed: AtomicUsize,
            prompts: StdMutex<Vec<String>>,
        }

        #[async_trait::async_trait]
        impl AcpTransport for ChainTransport {
            async fn initialize(
                &self,
                _: AcpInitialize,
            ) -> Result<AcpNegotiatedCapabilities, TransportError> {
                Ok(AcpNegotiatedCapabilities {
                    protocol_version: 1,
                    capabilities: std::collections::BTreeSet::from([
                        AcpCapability::Sessions,
                        AcpCapability::Resume,
                        AcpCapability::Streaming,
                        AcpCapability::Cancellation,
                        AcpCapability::McpInjection,
                    ]),
                })
            }
            async fn create_session(&self) -> Result<AcpSessionTarget, TransportError> {
                self.created.fetch_add(1, Ordering::SeqCst);
                AcpSessionTarget::new(AcpAgent::OpenCode, "chain-native-session")
            }
            async fn config_options(&self) -> Vec<AcpConfigOption> {
                Vec::new()
            }
            async fn set_config_option(
                &self,
                _: &AcpSessionTarget,
                _: &str,
                _: &str,
            ) -> Result<(), TransportError> {
                Ok(())
            }
            async fn resume_session(&self, _: &AcpSessionTarget) -> Result<(), TransportError> {
                self.resumed.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            async fn prompt(
                &self,
                _: &AcpSessionTarget,
                prompt: &str,
                events: tokio::sync::mpsc::Sender<AcpSessionEvent>,
            ) -> Result<(), TransportError> {
                self.prompts.lock().unwrap().push(prompt.to_owned());
                events
                    .send(AcpSessionEvent::TextDelta("kt621-own-native-answer".into()))
                    .await
                    .unwrap();
                events.send(AcpSessionEvent::Completed).await.unwrap();
                Ok(())
            }
            async fn cancel(&self, _: &AcpSessionTarget) -> Result<(), TransportError> {
                Ok(())
            }
            async fn shutdown(&self) -> Result<(), TransportError> {
                Ok(())
            }
        }

        let fixture = std::sync::Arc::new(ChainTransport {
            created: AtomicUsize::new(0),
            resumed: AtomicUsize::new(0),
            prompts: StdMutex::new(Vec::new()),
        });
        let transport: std::sync::Arc<dyn AcpTransport> = fixture.clone();

        let project = tempfile::tempdir().unwrap();
        let project_path = project.path().to_str().unwrap();
        let db_dir = tempfile::tempdir().unwrap();
        let db_path = db_dir.path().join("chain.db");
        let tokens = crate::models::setup::TokensConfig {
            anthropic: None,
            openai: None,
            google: None,
            keys: Vec::new(),
            disabled_overrides: Vec::new(),
        };
        let scope = runner::resolve_agent_work_dir(Some(project_path), project_path).unwrap();

        let db = std::sync::Arc::new(crate::db::Database::open_path(&db_path).unwrap());
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, created_at, updated_at)
                 VALUES ('chain-disc', 'Chain', 'OpenCode', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            let mut first = message("m1", MessageRole::User);
            first.content = "content of m1 ".repeat(200);
            crate::db::discussions::insert_message(conn, "chain-disc", &first)?;
            Ok(())
        })
        .await
        .unwrap();
        let store = AcpSessionStore::new(db.clone(), "chain-disc");

        // --- Turn 1: nothing recorded yet — must send the full transcript
        // and create a fresh native session.
        let discussion_t1 = db
            .with_conn(|conn| crate::db::discussions::get_discussion(conn, "chain-disc"))
            .await
            .unwrap()
            .unwrap();
        let full_prompt_t1 = super::build_agent_prompt(&discussion_t1, &AgentType::OpenCode, 0);
        let (prompt1, resume_id1, checkpoint1, _) = resume_with_delta_if_possible(
            &store,
            &AgentType::OpenCode,
            Some(project_path),
            project_path,
            &discussion_t1,
            0,
            full_prompt_t1,
            false,
        )
        .await;
        assert_eq!(resume_id1, None);
        assert_eq!(checkpoint1.as_deref(), Some("m1"));

        let _saved = crate::core::config::test_saved_access::set(&AgentType::OpenCode, true);

        let mut turn1 = runner::start_agent_with_config(runner::AgentStartConfig {
            cli_resume_id: resume_id1.as_deref(),
            acp_session_store: Some(store.clone()),
            discussion_id: Some("chain-disc"),
            test_acp_transport: Some(transport.clone()),
            full_access: true,
            // KT-2451 — OpenCode is launched at Accès complet only.
            access: crate::core::access_launch::native_step_access(&AgentType::OpenCode, true)
                .as_ref(),
            ..runner::AgentStartConfig::new(
                &AgentType::OpenCode,
                project_path,
                &prompt1,
                &tokens,
                crate::agents::runner::RegisteredProjects::Known(Vec::new()),
            )
        })
        .await
        .unwrap();
        while turn1.next_line().await.is_some() {}
        assert!(turn1.child.wait().await.unwrap().success());
        let completion1 = store
            .completion_checkpoint(
                &AgentType::OpenCode,
                &scope,
                false,
                checkpoint1.as_deref().unwrap(),
                "own-reply-1",
            )
            .unwrap();
        db.with_conn(move |conn| {
            // Another agent writes after the input snapshot, but before our
            // reply is persisted. A cursor at the reply would lose this peer.
            let mut peer = message("peer-before-reply", MessageRole::Agent);
            // A different CLI of the same provider is still unseen input.
            peer.agent_type = Some(AgentType::OpenCode);
            crate::db::discussions::insert_message(conn, "chain-disc", &peer)?;
            let mut reply = message("own-reply-1", MessageRole::Agent);
            reply.agent_type = Some(AgentType::OpenCode);
            reply.content = "kt621-own-native-answer".into();
            crate::db::discussions::insert_native_agent_message_with_checkpoint(
                conn,
                "chain-disc",
                &reply,
                true,
                None,
                &AgentType::OpenCode,
                &[],
                false,
                None,
                Some(&completion1),
            )?;
            crate::db::discussions::insert_message(
                conn,
                "chain-disc",
                &message("m2", MessageRole::User),
            )?;
            Ok(())
        })
        .await
        .unwrap();
        // This is the same atomic response/checkpoint writer used by the
        // streaming handler, not an independently mirrored cursor update.
        assert_eq!(fixture.created.load(Ordering::SeqCst), 1);
        assert_eq!(fixture.resumed.load(Ordering::SeqCst), 0);

        // --- Reopen the database from disk: the session id and the cursor
        // must both survive a reconnect, not just live in the open handle.
        drop(turn1);
        drop(store);
        assert_eq!(std::sync::Arc::strong_count(&db), 1);
        drop(db);
        let db2 = std::sync::Arc::new(crate::db::Database::open_path(&db_path).unwrap());
        let store2 = AcpSessionStore::new(db2.clone(), "chain-disc");

        // --- Turn 2: carry both the interleaved peer and the next human
        // message, but never our own reply already held by the runtime.
        let discussion_t2 = db2
            .with_conn(|conn| crate::db::discussions::get_discussion(conn, "chain-disc"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(discussion_t2.messages.len(), 4);
        let full_prompt_t2 = super::build_agent_prompt(&discussion_t2, &AgentType::OpenCode, 0);
        let (prompt2, resume_id2, checkpoint2, _) = resume_with_delta_if_possible(
            &store2,
            &AgentType::OpenCode,
            Some(project_path),
            project_path,
            &discussion_t2,
            0,
            full_prompt_t2.clone(),
            false,
        )
        .await;
        assert_eq!(resume_id2.as_deref(), Some("chain-native-session"));
        assert_eq!(checkpoint2.as_deref(), Some("m2"));
        assert!(prompt2.contains("content of m2"));
        assert!(
            prompt2.contains("content of peer-before-reply"),
            "interleaved peer must survive: {prompt2}"
        );
        assert!(
            !prompt2.contains("kt621-own-native-answer"),
            "the real transcript includes our reply, but the resumed runtime already has it"
        );
        assert!(
            !prompt2.contains("content of m1"),
            "the delta must not resend what the runtime already saw"
        );

        let _saved = crate::core::config::test_saved_access::set(&AgentType::OpenCode, true);

        let mut turn2 = runner::start_agent_with_config(runner::AgentStartConfig {
            cli_resume_id: resume_id2.as_deref(),
            native_acp_full_prompt: Some(&full_prompt_t2),
            acp_session_store: Some(store2.clone()),
            discussion_id: Some("chain-disc"),
            test_acp_transport: Some(transport.clone()),
            full_access: true,
            access: crate::core::access_launch::native_step_access(&AgentType::OpenCode, true)
                .as_ref(),
            ..runner::AgentStartConfig::new(
                &AgentType::OpenCode,
                project_path,
                &prompt2,
                &tokens,
                crate::agents::runner::RegisteredProjects::Known(Vec::new()),
            )
        })
        .await
        .unwrap();
        while turn2.next_line().await.is_some() {}
        assert!(turn2.child.wait().await.unwrap().success());
        let completion2 = store2
            .completion_checkpoint(
                &AgentType::OpenCode,
                &scope,
                false,
                checkpoint2.as_deref().unwrap(),
                "own-reply-2",
            )
            .unwrap();
        db2.with_conn(move |conn| {
            let mut reply = message("own-reply-2", MessageRole::Agent);
            reply.agent_type = Some(AgentType::OpenCode);
            reply.content = "kt621-own-native-answer".into();
            crate::db::discussions::insert_native_agent_message_with_checkpoint(
                conn,
                "chain-disc",
                &reply,
                true,
                None,
                &AgentType::OpenCode,
                &[],
                false,
                None,
                Some(&completion2),
            )
        })
        .await
        .unwrap();

        assert_eq!(
            fixture.created.load(Ordering::SeqCst),
            1,
            "a resumed turn must not create a stranger session"
        );
        assert_eq!(fixture.resumed.load(Ordering::SeqCst), 1);
        {
            let prompts = fixture.prompts.lock().unwrap();
            assert_eq!(prompts.len(), 2);
            assert!(prompts[1].ends_with(prompt2.as_str()));
            assert!(!prompts[1].contains("content of m1"));
            assert!(!prompts[1].contains("kt621-own-native-answer"));
            assert!(prompts[1].contains("content of peer-before-reply"));
        }

        // --- Reopen once more: the durable cursor after turn 2 is exactly
        // "m2", not the reply that turn 2 itself produced.
        drop(turn2);
        drop(store2);
        assert_eq!(std::sync::Arc::strong_count(&db2), 1);
        drop(db2);
        let db3 = std::sync::Arc::new(crate::db::Database::open_path(&db_path).unwrap());
        let store3 = AcpSessionStore::new(db3.clone(), "chain-disc");
        let loaded = store3
            .load_completed_checkpoint(&AgentType::OpenCode, &scope, false)
            .await
            .unwrap();
        assert_eq!(
            loaded,
            Some(crate::db::acp_runtime_sessions::CompletedCheckpoint {
                conversation_id: "chain-native-session".into(),
                input_message_id: "m2".into(),
                output_message_id: "own-reply-2".into(),
            })
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod stream_helpers_tests {
    //! Pure helpers extracted (0.8.8) from the two streaming loops so they're
    //! tested once instead of living as byte-identical copies.
    use super::{classify_tool_call, is_decoder_loop, ToolRecord, DECODER_LOOP_MAX_REPEATS};

    // ── is_decoder_loop ────────────────────────────────────────────────

    #[test]
    fn decoder_loop_fires_after_threshold_repeats() {
        let (mut last, mut count) = (String::new(), 0u32);
        let mut fired_at = None;
        for i in 1..=DECODER_LOOP_MAX_REPEATS + 5 {
            if is_decoder_loop("</thinking>\n", &mut last, &mut count) {
                fired_at = Some(i);
                break;
            }
        }
        // First call sets count=1, so the Nth identical delta makes count==N ;
        // fires exactly when count reaches the threshold.
        assert_eq!(fired_at, Some(DECODER_LOOP_MAX_REPEATS));
    }

    #[test]
    fn decoder_loop_resets_on_different_delta() {
        let (mut last, mut count) = (String::new(), 0u32);
        // 40 of "aaa", then a different delta, then 40 of "bbb" — neither run
        // reaches 50, so it never fires.
        for _ in 0..40 {
            assert!(!is_decoder_loop("aaa", &mut last, &mut count));
        }
        assert!(!is_decoder_loop("bbb", &mut last, &mut count));
        assert_eq!(count, 1, "counter resets when the delta changes");
        for _ in 0..40 {
            assert!(!is_decoder_loop("bbb", &mut last, &mut count));
        }
    }

    #[test]
    fn decoder_loop_ignores_short_and_whitespace_deltas() {
        // Deltas < 3 chars OR whitespace-only repeat legitimately in formatted
        // output (". ", "\n") and must NEVER trip the detector.
        let (mut last, mut count) = (String::new(), 0u32);
        for _ in 0..200 {
            assert!(
                !is_decoder_loop(". ", &mut last, &mut count),
                "short delta must not fire"
            );
            assert!(
                !is_decoder_loop("\n\n\n", &mut last, &mut count),
                "whitespace delta must not fire"
            );
            assert!(
                !is_decoder_loop("a", &mut last, &mut count),
                "1-char delta must not fire"
            );
        }
        assert_eq!(count, 0, "ignored deltas never increment the counter");
    }

    #[test]
    fn decoder_loop_does_not_fire_just_below_threshold() {
        let (mut last, mut count) = (String::new(), 0u32);
        for _ in 0..(DECODER_LOOP_MAX_REPEATS - 1) {
            assert!(!is_decoder_loop("repeated", &mut last, &mut count));
        }
        assert_eq!(count, DECODER_LOOP_MAX_REPEATS - 1);
    }

    // ── classify_tool_call ─────────────────────────────────────────────

    #[test]
    fn kronn_internal_tool_goes_to_kronn_bucket_with_pretty_args() {
        let r = classify_tool_call("mcp__kronn-internal__disc_get_message", r#"{"idx":4}"#);
        match r {
            ToolRecord::Kronn(s) => {
                assert!(
                    s.starts_with("[kronn-internal: disc_get_message("),
                    "got {s}"
                );
                assert!(s.contains('4'), "pretty args should surface the idx: {s}");
            }
            ToolRecord::Native(_) => panic!("kronn-internal prefix must map to Kronn bucket"),
        }
    }

    #[test]
    fn native_tool_goes_to_native_bucket() {
        let r = classify_tool_call("Read", r#"{"path":"src/lib.rs"}"#);
        match r {
            ToolRecord::Native(s) => {
                assert!(s.starts_with("[agent-native: Read("), "got {s}");
                assert!(s.contains("src/lib.rs"));
            }
            ToolRecord::Kronn(_) => panic!("non-kronn tool must map to Native bucket"),
        }
    }

    #[test]
    fn native_tool_with_missing_metadata_reports_it_as_unknown() {
        let r = classify_tool_call("Bash", "");
        match r {
            ToolRecord::Native(s) => assert_eq!(
                s,
                "[agent-native: Bash(status=unknown; arguments not reported)]"
            ),
            ToolRecord::Kronn(_) => panic!("Bash is native"),
        }
    }

    #[test]
    fn native_tool_long_input_is_truncated() {
        // Edit/Write can carry huge content — the native record truncates to
        // keep the transcript banner compact (~120 chars + ellipsis).
        let big = format!(r#"{{"content":"{}"}}"#, "x".repeat(500));
        let r = classify_tool_call("Write", &big);
        match r {
            ToolRecord::Native(s) => {
                assert!(
                    s.contains('…'),
                    "long input should be truncated with ellipsis: {s}"
                );
                assert!(
                    s.len() < big.len(),
                    "record must be shorter than the raw input"
                );
            }
            ToolRecord::Kronn(_) => panic!("Write is native"),
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod connection_fallback_tests {
    use super::{agent_http_status, effective_connection_id};
    use crate::models::AgentType;

    #[test]
    fn dispatch_job_wins_over_the_room_default() {
        // An explicit one-off target must never be replaced by the sticky one.
        let job = "job-connection".to_string();
        let sticky = "room-connection".to_string();
        assert_eq!(
            effective_connection_id(Some(&job), Some(&sticky)),
            Some(&job)
        );
    }

    #[test]
    fn a_reply_without_a_dispatch_job_uses_the_discussion() {
        // Regression: such a reply lost the connection and failed with "the
        // selected external API connection is unavailable", although the
        // discussion recorded it as its durable target (KT-545 DoD #4).
        let sticky = "room-connection".to_string();
        assert_eq!(effective_connection_id(None, Some(&sticky)), Some(&sticky));
    }

    #[test]
    fn none_when_neither_side_carries_one() {
        assert_eq!(effective_connection_id(None, None), None);
    }

    #[tokio::test]
    async fn a_404_without_a_chosen_connection_flags_the_model_the_runner_called() {
        // A LiteLLM discussion with no connection runs on the canonical legacy
        // connection, whose catalogue holds the model: flagging it under the
        // agent's own id updated nothing and the next launch was let through.
        use crate::db::model_catalog::{self as catalog, DiscoveredModel};
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            crate::db::external_api_connections::backfill_legacy_config(
                conn,
                &crate::core::config::default_config(),
            )?;
            catalog::reconcile_live(
                conn,
                "http:external-api-litellm",
                &AgentType::LiteLlm,
                &[DiscoveredModel {
                    model_id: "vertex_ai/claude-opus-5".into(),
                    display_name: "vertex_ai/claude-opus-5".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec![],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                }],
            )?;
            Ok(())
        })
        .await
        .unwrap();

        let target = crate::core::model_catalog::legacy_runtime_target_id(&db, &AgentType::LiteLlm)
            .await
            .expect("the legacy LiteLLM connection exists");
        assert_eq!(target, "http:external-api-litellm");
        let error = "LiteLLM error 404 Not Found: Provider response: \
            Publisher model `claude-opus-5` was not found or your project does not have access to it";
        let status = agent_http_status(error).expect("the runner's status is parsed");
        assert!(
            crate::api::lite_llm::flag_unreachable_model(
                &db,
                &target,
                "vertex_ai/claude-opus-5",
                status,
                error,
            )
            .await
        );

        let refusal = crate::core::model_catalog::preflight_resolve(
            &db,
            Some(&target),
            AgentType::LiteLlm,
            crate::models::ModelTier::Default,
            Some("vertex_ai/claude-opus-5"),
            None,
        )
        .await
        .expect_err("a model the proxy refused is refused before the next call");
        assert_eq!(
            refusal.reason,
            crate::models::ModelUnavailableReason::NotFound
        );
        assert!(
            crate::core::model_catalog::legacy_runtime_target_id(&db, &AgentType::Ollama)
                .await
                .is_none()
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod native_acp_start_timeout_tests {
    use super::{agent_start_failure_outcome, silent_native_prompt_notice, AgentExecutionOutcome};
    use crate::agents::acp_start::{AcpStartFailure, AcpStartPhase};
    use crate::models::{AgentType, MessageRole};
    use std::time::Duration;

    /// Never answers `session/new`; records its pid and its child's.
    const MUTE_SESSION_AGENT: &str = r#"
import json, os, subprocess, sys
child = subprocess.Popen(["sleep", "3600"])
open(os.environ["PIDS"], "w").write("%d %d" % (os.getpid(), child.pid))
for line in sys.stdin:
    message = json.loads(line)
    if message.get("method") == "initialize":
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": {
            "protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {}}}}) + "\n")
        sys.stdout.flush()
"#;

    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// A discussion whose native ACP agent never opens its session ends with a
    /// message in the user's language, settled as failed, the agent killed.
    #[cfg(unix)] // relies on POSIX process groups and signals
    #[tokio::test]
    #[serial_test::serial(acp_adapter_env_toggle)]
    async fn a_session_that_never_opens_is_settled_with_a_message_and_killed() {
        use axum::response::IntoResponse;
        use std::sync::Arc;

        let project = tempfile::tempdir().unwrap();
        let project_path = project.path().to_str().unwrap().to_owned();
        let pids = project.path().join("pids");
        let mut command = tokio::process::Command::new("python3");
        command.args(["-c", MUTE_SESSION_AGENT]).env("PIDS", &pids);
        let transport =
            crate::acp::AcpJsonRpcTransport::spawn(crate::acp::AcpAgent::OpenCode, command, true)
                .await
                .unwrap()
                .with_request_timeouts(crate::acp::AcpRequestTimeouts {
                    control: Duration::from_secs(1),
                    session_setup: Duration::from_secs(1),
                    prompt: Duration::from_secs(60),
                });
        let work_dir =
            crate::agents::runner::resolve_agent_work_dir(Some(&project_path), &project_path)
                .unwrap();
        let _route = crate::agents::runner::test_acp_routes::route(&work_dir, Arc::new(transport));

        let mut config = crate::core::config::default_config();
        config.agents.open_code.full_access = true;
        let _saved = crate::core::config::test_saved_access::set(&AgentType::OpenCode, true);
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let project_row: crate::models::Project = serde_json::from_value(serde_json::json!({
            "id": "proj", "name": "proj", "path": project_path,
            "repo_url": null, "token_override": null, "ai_config": {"detected": false, "configs": []},
            "created_at": chrono::Utc::now().to_rfc3339(), "updated_at": chrono::Utc::now().to_rfc3339()
        }))
        .unwrap();
        db.with_conn(move |conn| {
            crate::db::projects::insert_project(conn, &project_row)?;
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, project_id, created_at, updated_at, awaiting_agent)
                 VALUES ('mute', 'mute', 'OpenCode', 'fr', 'proj', datetime('now'), datetime('now'), 1)",
                [],
            )?;
            // KT-2451 — OpenCode starts only at Accès complet.
            let full = crate::models::TrustLevel::Full;
            crate::db::trust::set_level_for_tests(conn, crate::models::TrustScope::Room, Some("mute"), full, "t")?;
            let user = crate::models::DiscussionMessage {
                id: "u1".into(),
                role: MessageRole::User,
                channel: crate::models::MessageChannel::Main,
                content: "bonjour".into(),
                agent_type: None,
                timestamp: chrono::Utc::now(),
                tokens_used: 0,
                session_tokens_at_message: None,
                recovered_partial: false,
                auth_mode: None,
                model_tier: None,
                model: None,
                cost_usd: None,
                author_pseudo: None,
                author_avatar_email: None,
                author_cli_ordinal: None,
                session_continuity: None,
                access: None,
                kind: Default::default(),
                source_msg_id: None,
                duration_ms: None,
                lint_report: None,
                target_agent: None,
                reply_to_message_id: None,
            };
            crate::db::discussions::insert_message(conn, "mute", &user)?;
            Ok(())
        })
        .await
        .unwrap();
        let state = crate::AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(config)),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );

        let mut ws = state.ws_broadcast.subscribe();
        let started = std::time::Instant::now();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let response =
            super::make_agent_stream_inner(state, "mute".into(), None, None, None, None, Some(tx))
                .await
                .into_response();
        let body = axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        assert!(
            matches!(
                rx.await.unwrap(),
                AgentExecutionOutcome::PreflightFailed { .. }
            ),
            "settled as failed, never deferred to be retried in silence"
        );
        assert!(started.elapsed() < Duration::from_secs(20));
        let body = String::from_utf8_lossy(&body);
        assert!(
            body.contains("OpenCode n'a pas ouvert sa session en 1 s"),
            "{body}"
        );

        // KT-1108 — the bubble saw the startup phases in order, for this run
        // of this discussion, and then the stop on the session bound.
        let mut frames = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while frames.last().is_none_or(
            |(_, _, progress): &(String, u32, crate::models::AgentRunProgress)| {
                progress.stopped.is_none()
            },
        ) {
            let message = tokio::time::timeout_at(deadline, ws.recv())
                .await
                .expect("a stopped frame")
                .unwrap();
            if let crate::models::WsMessage::AgentRunProgress {
                discussion_id,
                agent_type,
                run_id,
                seq,
                progress,
                ..
            } = message
            {
                assert_eq!(discussion_id, "mute");
                assert_eq!(agent_type, AgentType::OpenCode);
                frames.push((run_id, seq, progress));
            }
        }
        assert!(frames.iter().all(|(run, _, _)| *run == frames[0].0));
        assert!(frames.windows(2).all(|pair| pair[0].1 < pair[1].1));
        let last = &frames.last().unwrap().2;
        assert_eq!(
            last.timeline
                .iter()
                .map(|mark| mark.phase)
                .collect::<Vec<_>>(),
            vec![
                crate::models::AgentRunPhase::Preparing,
                crate::models::AgentRunPhase::Initializing,
                crate::models::AgentRunPhase::OpeningSession,
            ]
        );
        assert_eq!(last.stopped, Some(crate::models::AgentRunStop::TimedOut));

        let messages = db
            .with_read_conn(|conn| crate::db::discussions::list_messages(conn, "mute"))
            .await
            .unwrap();
        let posted = messages.last().unwrap();
        assert_eq!(posted.role, MessageRole::System);
        assert!(
            posted
                .content
                .starts_with("⚠️ OpenCode n'a pas ouvert sa session en 1 s."),
            "{}",
            posted.content
        );

        let recorded = std::fs::read_to_string(&pids).unwrap();
        for pid in recorded.split_whitespace() {
            let pid: i32 = pid.parse().unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while alive(pid) && std::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(!alive(pid), "process {pid} outlived the failed start");
        }
    }

    /// KT-2451 — a refusal Claude's adapter meets at its spawn (a NUL byte in an
    /// argument) is the turn's reply in its own words, never framed as a crash:
    /// once on the live stream, a warning in the log, and stored as streamed,
    /// though its words match an error hint (the program's folder).
    #[cfg(unix)] // copies /bin/sh as the adapter, a program Windows lacks
    #[tokio::test]
    #[serial_test::serial(acp_adapter_env_toggle)]
    async fn a_refusal_at_claudes_adapter_spawn_is_shown_in_its_own_words() {
        use axum::response::IntoResponse;
        use std::sync::Arc;
        #[derive(Clone, Default)]
        struct Sink(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(move || writer.clone())
            .finish();
        let _log = tracing::subscriber::set_default(subscriber);

        let project = tempfile::tempdir().unwrap();
        let project_path = project.path().to_str().unwrap().to_owned();
        let work_dir =
            crate::agents::runner::resolve_agent_work_dir(Some(&project_path), &project_path)
                .unwrap();
        let bin = tempfile::tempdir().unwrap();
        let program = bin.path().join("unauthorized/sh");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy("/bin/sh", &program).unwrap();
        let adapter = crate::acp::ClaudeAcpAdapter::new_with_program(
            program.to_str().unwrap(),
            Some("m\0".into()),
            false,
        );
        let _route = crate::agents::runner::test_acp_routes::route(&work_dir, Arc::new(adapter));
        let mut config = crate::core::config::default_config();
        config.agents.claude_code.full_access = true;
        let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        let project_row: crate::models::Project = serde_json::from_value(serde_json::json!({
            "id": "proj", "name": "proj", "path": project_path,
            "repo_url": null, "token_override": null, "ai_config": {"detected": false, "configs": []},
            "created_at": chrono::Utc::now().to_rfc3339(), "updated_at": chrono::Utc::now().to_rfc3339()
        }))
        .unwrap();
        db.with_conn(move |conn| {
            crate::db::projects::insert_project(conn, &project_row)?;
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, project_id, created_at, updated_at, awaiting_agent)
                 VALUES ('refused', 'refused', 'ClaudeCode', 'fr', 'proj', datetime('now'), datetime('now'), 1)",
                [],
            )?;
            let user = crate::models::DiscussionMessage {
                id: "u1".into(),
                role: MessageRole::User,
                channel: crate::models::MessageChannel::Main,
                content: "bonjour".into(),
                agent_type: None,
                timestamp: chrono::Utc::now(),
                tokens_used: 0,
                session_tokens_at_message: None,
                recovered_partial: false,
                auth_mode: None,
                model_tier: None,
                model: None,
                cost_usd: None,
                author_pseudo: None,
                author_avatar_email: None,
                author_cli_ordinal: None,
                session_continuity: None,
                access: None,
                kind: Default::default(),
                source_msg_id: None,
                duration_ms: None,
                lint_report: None,
                target_agent: None,
                reply_to_message_id: None,
            };
            crate::db::discussions::insert_message(conn, "refused", &user)?;
            Ok(())
        })
        .await
        .unwrap();
        let state = crate::AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(config)),
            db.clone(),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        let response = super::make_agent_stream_inner(
            state,
            "refused".into(),
            None,
            None,
            None,
            None,
            Some(tx),
        )
        .await
        .into_response();
        let body = axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        let outcome = rx.await.unwrap();
        let messages = db
            .with_read_conn(|conn| crate::db::discussions::list_messages(conn, "refused"))
            .await
            .unwrap();
        let shown: Vec<&str> = messages
            .iter()
            .map(|message| message.content.as_str())
            .filter(|content| content.contains("NUL byte"))
            .collect();
        assert_eq!(shown.len(), 1, "{outcome:?}: {messages:?}");
        assert!(shown[0].contains("cannot start"), "{}", shown[0]);
        let body = String::from_utf8_lossy(&body);
        for text in [shown[0], body.as_ref()] {
            assert!(!text.contains("[Agent exited with error]"), "{text}");
        }
        let hinted = super::detect_agent_error_hint(shown[0], &AgentType::ClaudeCode);
        assert!(hinted.is_some(), "{}", shown[0]);
        let chunk = serde_json::json!({ "text": shown[0] }).to_string();
        assert!(
            body.contains(&chunk),
            "stored {:?}, streamed:\n{body}",
            shown[0]
        );
        let streamed = body.matches("NUL byte").count();
        let log = String::from_utf8_lossy(&sink.0.lock().unwrap()).into_owned();
        let warned = log
            .lines()
            .any(|line| line.contains("WARN") && line.contains("NUL byte"));
        let crashed = log.contains("exited with error");
        assert!(
            streamed == 1 && warned && !crashed,
            "streamed {streamed}, warned {warned}, logged as a crash {crashed}:\n{body}\n{log}"
        );
    }

    #[test]
    fn a_start_timeout_is_settled_not_deferred() {
        let error = AcpStartFailure::new(AcpStartPhase::Session, Duration::from_secs(90), vec![])
            .to_error(&AgentType::OpenCode);
        assert!(matches!(
            agent_start_failure_outcome(&AgentType::OpenCode, &error),
            AgentExecutionOutcome::PreflightFailed { .. }
        ));
        let refused = AcpStartFailure::failed(AcpStartPhase::Session, "JSON-RPC -32603: rejected")
            .to_error(&AgentType::OpenCode);
        assert!(matches!(
            agent_start_failure_outcome(&AgentType::OpenCode, &refused),
            AgentExecutionOutcome::PreflightFailed { .. }
        ));
        assert!(matches!(
            agent_start_failure_outcome(&AgentType::OpenCode, "OpenCode ACP spawn failed: x"),
            AgentExecutionOutcome::RuntimeUnavailable { .. }
        ));
    }

    /// KT-1758 — the launch path's refusal of a native ACP agent as a task
    /// worker never changes by waiting: it is settled, not deferred (it used to
    /// be deferred every 30 s for 1h35 on the live run). A runtime that is only
    /// absent for now still defers.
    #[test]
    fn a_task_worker_refusal_is_settled_not_deferred() {
        let refusal = format!(
            "{} {}",
            crate::agents::runner::TASK_WORKER_REFUSED_PREFIX,
            crate::agents::runner::NATIVE_ACP_TASK_WORKER_REFUSAL
        );
        assert_eq!(
            agent_start_failure_outcome(&AgentType::OpenCode, &refusal),
            AgentExecutionOutcome::PreflightFailed {
                diagnostic: refusal.clone(),
                refused: false,
            },
            "the whole sentence reaches the rooms"
        );
        assert!(matches!(
            agent_start_failure_outcome(&AgentType::OpenCode, "OpenCode ACP spawn failed: x"),
            AgentExecutionOutcome::RuntimeUnavailable { .. }
        ));
    }

    #[test]
    fn a_native_prompt_that_never_answered_gets_its_own_message() {
        let reason = crate::agents::idle_watchdog::stall_reason(
            "OpenCode",
            Duration::from_secs(300),
            crate::agents::idle_watchdog::NO_FIRST_TOKEN,
        );
        let stderr = vec![reason.clone()];
        let notice = silent_native_prompt_notice(
            &AgentType::OpenCode,
            &stderr,
            "",
            Duration::from_secs(300),
            "fr",
        )
        .expect("a native silent prompt is explained");
        assert!(
            notice.starts_with("⚠️ OpenCode n'a rien renvoyé pendant 5 min"),
            "{notice}"
        );
        assert!(
            silent_native_prompt_notice(
                &AgentType::OpenCode,
                &stderr,
                "partial",
                Duration::from_secs(300),
                "fr"
            )
            .is_none(),
            "a reply that started keeps the generic stall notice"
        );
        assert!(
            silent_native_prompt_notice(
                &AgentType::Codex,
                &stderr,
                "",
                Duration::from_secs(300),
                "fr"
            )
            .is_none(),
            "only native ACP runtimes"
        );
    }

    #[test]
    fn the_consumer_stands_down_when_the_run_watches_its_own_activity() {
        let stall = Duration::from_secs(300);
        assert_eq!(super::consumer_text_stall(false, stall), Some(stall));
        assert_eq!(super::consumer_text_stall(true, stall), None);
    }

    #[test]
    fn a_native_acp_runtime_gets_the_configured_stall_without_the_floor() {
        let configured = Duration::from_secs(5 * 60);
        let native = crate::acp::resolve_acp_route(&AgentType::OpenCode)
            == crate::acp::AcpProductionRoute::NativeAcp;
        assert!(native);
        assert_eq!(
            super::effective_stall_timeout(native, configured, super::NON_STREAMING_STALL_TIMEOUT),
            configured
        );
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod http_run_progress_tests {
    use crate::models::{AgentRunPhase, AgentRunStop, MessageRole, WsMessage};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Notify;

    /// A LiteLLM proxy whose chat answer is held at two gates the test opens:
    /// before the headers, and after one reasoning-only chunk.
    async fn gated_proxy(gate: Arc<Notify>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let gate = gate.clone();
                tokio::spawn(async move {
                    let mut buffer = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let head_end = loop {
                        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at + 4;
                        }
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
                    let length = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|v| v.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    while buffer.len() < head_end + length {
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                        }
                    }
                    if !head.starts_with("POST /v1/chat/completions") {
                        let _ = stream
                            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .await;
                        return;
                    }
                    gate.notified().await;
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
                        .await;
                    let _ = stream
                        .write_all(b"data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"secret-plan /etc/hunter2\"}}]}\n\n")
                        .await;
                    let _ = stream.flush().await;
                    gate.notified().await;
                    let _ = stream
                        .write_all(b"data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"done\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
                        .await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        base
    }

    async fn next_frame(
        ws: &mut tokio::sync::broadcast::Receiver<WsMessage>,
        mut wanted: impl FnMut(&crate::models::AgentRunProgress) -> bool,
    ) -> crate::models::AgentRunProgress {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(WsMessage::AgentRunProgress {
                    discussion_id,
                    progress,
                    ..
                }) = ws.recv().await
                {
                    assert_eq!(discussion_id, "http-disc");
                    let json = serde_json::to_string(&progress).unwrap();
                    assert!(
                        !json.contains("secret-plan") && !json.contains("hunter2"),
                        "{json}"
                    );
                    if wanted(&progress) {
                        return progress;
                    }
                }
            }
        })
        .await
        .expect("the frame came")
    }

    async fn discussion_at_proxy(base: String) -> crate::AppState {
        let mut config = crate::core::config::default_config();
        config.agents.lite_llm.base_url = Some(base);
        config.agents.model_tiers.lite_llm.default = Some("proxy-model".into());
        config.agents.model_tiers.lite_llm.reasoning = Some("proxy-model".into());
        let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
        db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at, awaiting_agent)
                 VALUES ('http-disc', 'http', 'LiteLlm', 'fr', datetime('now'), datetime('now'), 1)",
                [],
            )?;
            let user = crate::models::DiscussionMessage {
                id: "u1".into(),
                role: MessageRole::User,
                channel: crate::models::MessageChannel::Main,
                content: "bonjour".into(),
                agent_type: None,
                timestamp: chrono::Utc::now(),
                tokens_used: 0,
                session_tokens_at_message: None,
                recovered_partial: false,
                auth_mode: None,
                model_tier: None,
                model: None,
                cost_usd: None,
                author_pseudo: None,
                author_avatar_email: None,
                author_cli_ordinal: None,
                session_continuity: None,
                access: None,
                kind: Default::default(),
                source_msg_id: None,
                duration_ms: None,
                lint_report: None,
                target_agent: None,
                reply_to_message_id: None,
            };
            crate::db::discussions::insert_message(conn, "http-disc", &user)?;
            Ok(())
        })
        .await
        .unwrap();
        crate::AppState::new_defaults(
            Arc::new(tokio::sync::RwLock::new(config)),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    /// KT-2058 — a model answered, ran a tool, then was refused: the refusal is
    /// remembered like the one of a first request.
    #[tokio::test]
    #[serial_test::serial]
    async fn a_model_refused_after_a_tool_is_remembered_as_unavailable() {
        use crate::db::model_catalog as catalog;
        use axum::response::IntoResponse;
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let _home = crate::agents::runner::ScratchHome::enter();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|request: &wiremock::Request| {
                if String::from_utf8_lossy(&request.body).contains("\"role\":\"tool\"") {
                    return ResponseTemplate::new(410).set_body_string("reached its end of life");
                }
                let delta = serde_json::json!({"tool_calls":[{"index":0,"id":"call","function":{"name":"mcp_list","arguments":"{}"}}]});
                let frame = serde_json::json!({"choices":[{"index":0,"delta":delta}]});
                ResponseTemplate::new(200).set_body_string(format!("data: {frame}\n\ndata: [DONE]\n\n"))
            })
            .mount(&server)
            .await;
        let state = discussion_at_proxy(server.uri()).await;
        let db = state.db.clone();
        let agent = crate::models::AgentType::LiteLlm;
        let target = crate::core::model_catalog::legacy_runtime_target_id(&db, &agent)
            .await
            .unwrap_or_else(|| catalog::agent_runtime_target_id(&agent));
        let listed = target.clone();
        db.with_conn(move |conn| {
            let model = catalog::DiscoveredModel {
                model_id: "proxy-model".into(),
                display_name: "proxy-model".into(),
                resolved_model: None,
                description: None,
                capabilities: vec!["chat".into()],
                reasoning_modes: Vec::new(),
                default_reasoning_mode: None,
            };
            catalog::reconcile_live(conn, &listed, &agent, &[model])
        })
        .await
        .unwrap();
        let response =
            super::make_agent_stream_inner(state, "http-disc".into(), None, None, None, None, None)
                .await
                .into_response();
        axum::body::to_bytes(response.into_body(), 256 * 1024)
            .await
            .unwrap();
        let entries = db
            .with_conn(move |conn| catalog::list_for_target(conn, &target))
            .await
            .unwrap();
        assert_eq!(
            entries[0].unavailable_reason,
            Some(crate::models::ModelUnavailableReason::NotFound),
            "{entries:?}"
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn http_error_after_tool_rounds_keeps_the_reason_usage_and_partial_text() {
        use axum::response::IntoResponse;
        use wiremock::{
            matchers::{method, path},
            Mock, MockServer, ResponseTemplate,
        };
        let _home = crate::agents::runner::ScratchHome::enter();
        for partial in [false, true] {
            let server = MockServer::start().await;
            Mock::given(method("POST")).and(path("/v1/chat/completions"))
                .respond_with(move |request: &wiremock::Request| {
                    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                    let rounds = body["messages"].as_array().unwrap().iter().filter(|m| m["role"] == "tool").count();
                    if rounds >= 2 {
                        return ResponseTemplate::new(504).set_body_json(serde_json::json!({
                            "error":{"message":"Gateway Timeout at the upstream model"},
                            "request":{"irrelevant":"private-request"}
                        }));
                    }
                    let name = ["mcp_list","qe_list"][rounds];
                    let mut delta = serde_json::json!({"tool_calls":[{"index":0,"id":format!("call-{rounds}"),"function":{"name":name,"arguments":"{}"}}]});
                    if partial && rounds == 0 { delta["content"] = serde_json::json!("First observation."); }
                    let frame = serde_json::json!({"choices":[{"index":0,"delta":delta}]});
                    let usage = serde_json::json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3}});
                    ResponseTemplate::new(200).set_body_string(format!("data: {frame}\n\ndata: {usage}\n\ndata: [DONE]\n\n"))
                }).mount(&server).await;
            let state = discussion_at_proxy(server.uri()).await;
            let db = state.db.clone();
            db.with_conn(|conn| {
                use crate::db::agent_dispatch::{claim, enqueue, NewAgentDispatchJob};
                enqueue(
                    conn,
                    NewAgentDispatchJob {
                        id: "job",
                        discussion_id: "http-disc",
                        trigger_message_id: "u1",
                        trigger_sort_order: 1,
                        dedupe_key: "message:u1",
                        agent_override: None,
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
                assert!(claim(conn, "job")?.is_some());
                Ok(())
            })
            .await
            .unwrap();
            let response = super::make_agent_stream_inner(
                state,
                "http-disc".into(),
                None,
                None,
                Some("job".into()),
                None,
                None,
            )
            .await
            .into_response();
            let bytes = axum::body::to_bytes(response.into_body(), 256 * 1024)
                .await
                .unwrap();
            let sse = String::from_utf8_lossy(&bytes);
            assert!(
                sse.contains("Gateway Timeout at the upstream model") && sse.contains("504"),
                "{sse}"
            );
            assert!(!sse.contains("private-request"), "{sse}");
            assert_eq!(
                server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .filter(|r| r.method.as_str() == "POST")
                    .count(),
                5
            );
            let rows = db
                .with_read_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT role, content, tokens_used FROM messages
                     WHERE discussion_id='http-disc' ORDER BY sort_order",
                    )?;
                    let rows = stmt
                        .query_map([], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, i64>(2)?,
                            ))
                        })?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    Ok(rows)
                })
                .await
                .unwrap();
            let cards: Vec<_> = rows
                .iter()
                .filter(|(role, _, _)| role == "System")
                .filter_map(|(_, body, _)| body.strip_prefix("[kronn:agent-error]\n"))
                .collect();
            assert_eq!(cards.len(), 1, "{rows:?}");
            let card: serde_json::Value = serde_json::from_str(cards[0]).unwrap();
            assert_eq!(card["status"], 504);
            assert_eq!(card["detail"], "Gateway Timeout at the upstream model");
            assert_eq!(card["tokens_used"], 30);
            assert_eq!(card["attempts"], 3);
            assert_eq!(card["retry_dispatch_id"], "job");
            db.with_conn(|conn| {
                use crate::db::agent_dispatch::{enqueue_retry, mark_error_retried, mark_failed};
                assert!(mark_failed(conn, "job", "HTTP 504")?);
                let (retry, duplicate) = enqueue_retry(conn, "http-disc", "job", "manual", "new-job")?;
                assert!(!duplicate);
                let (same, duplicate) = enqueue_retry(conn, "http-disc", "job", "manual", "unused")?;
                assert!(duplicate);
                assert_eq!(same.id, retry.id);
                assert_eq!(retry.trigger_message_id, "u1");
                assert_eq!(retry.agent_override, Some(crate::models::AgentType::LiteLlm));
                mark_error_retried(conn, "job")?;
                let linked: String = conn.query_row(
                    "SELECT content FROM messages WHERE agent_dispatch_job_id='job' AND role='System'",
                    [], |row| row.get(0),
                )?;
                assert!(linked.contains(r#""retried":true"#));
                Ok(())
            }).await.unwrap();
            assert_eq!(card["tool_rounds"], 2);
            assert_eq!(rows.iter().map(|(_, _, tokens)| tokens).sum::<i64>(), 30);
            assert_eq!(
                rows.iter()
                    .any(|(role, body, _)| role == "Agent" && body.contains("First observation.")),
                partial
            );
            assert!(!rows
                .iter()
                .any(|(_, body, _)| body.contains("Agent exited with error")
                    || body.contains("Network error")
                    || body.contains("private-request")));
        }
    }

    /// A discussion turn on an HTTP agent, through the real consumer: the
    /// bubble waits for the model with its deadline before any header, shows
    /// a reasoning-only chunk as thinking, and ends on the run's own stop.
    #[tokio::test]
    #[serial_test::serial] // HOME is process-wide: the discussion folder must land in a scratch home
    async fn an_http_discussion_turn_reports_its_wait_its_reasoning_and_its_end() {
        use axum::response::IntoResponse;
        let _home = crate::agents::runner::ScratchHome::enter();
        let gate = Arc::new(Notify::new());
        let base = gated_proxy(gate.clone()).await;
        let state = discussion_at_proxy(base).await;
        let mut ws = state.ws_broadcast.subscribe();
        let snapshots = state.live_runs.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let response = super::make_agent_stream_inner(
            state,
            "http-disc".into(),
            None,
            None,
            None,
            None,
            Some(tx),
        )
        .await
        .into_response();
        let body = tokio::spawn(axum::body::to_bytes(response.into_body(), 256 * 1024));

        // Held before the headers: the model wait, with the transport's deadline.
        let waiting = next_frame(&mut ws, |p| p.phase == AgentRunPhase::WaitingModel).await;
        let limit = waiting
            .idle_limit_ms
            .expect("a deadline before the headers");
        assert!(limit > 0);
        assert!(
            !snapshots.snapshot("http-disc").is_empty(),
            "readable mid-run"
        );

        gate.notify_one();
        let thinking = next_frame(&mut ws, |p| p.phase == AgentRunPhase::Thinking).await;
        assert_eq!(
            thinking.idle_limit_ms,
            Some(limit),
            "the body's bound, fresh"
        );

        gate.notify_one();
        let last = next_frame(&mut ws, |p| p.stopped.is_some()).await;
        assert_eq!(last.stopped, Some(AgentRunStop::Finished));
        assert!(matches!(
            rx.await.unwrap(),
            super::AgentExecutionOutcome::Finished { success: true }
        ));
        let body = body.await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&body).contains("done"));
        tokio::time::timeout(Duration::from_secs(5), async {
            while !snapshots.snapshot("http-disc").is_empty() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the run leaves the snapshot with its stop");
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "streaming_pin_tests.rs"]
mod pinned_batch_child_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "streaming_access_record_tests.rs"]
mod access_record_tests;

#[cfg(all(test, feature = "full-tests", unix))] // a #!/bin/sh stand-in agent, chmod +x
#[path = "streaming_level_refusal_tests.rs"]
mod level_refusal_tests;
