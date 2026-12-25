//! KT-1408 — a worker stopped by the execution time limit must not lose its
//! turn's work.
//!
//! Three pieces share this module:
//! - the warning a worker reads before the limit (`time_limit_notice`), carried
//!   by the results of the Kronn tools it already calls;
//! - the WIP checkpoint taken when the limit stops a worker with a dirty
//!   worktree (`checkpoint_worktree`, recorded by `record_time_limit_stop`);
//! - the note the resume handoff reads back (`handoff_note`).

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::core::room_lang::RoomLang;
use crate::models::{AgentType, WorkerCommitHooks};

/// How long before the limit the first warning (`Near`) is due.
const NEAR_LEAD: Duration = Duration::from_secs(30 * 60);
/// How long before the limit the final warning (`Imminent`) is due.
const IMMINENT_LEAD: Duration = Duration::from_secs(10 * 60);
/// Largest patch kept in the execution evidence when no commit could be made.
const PATCH_MAX_BYTES: usize = 64 * 1024;
/// Event action carrying one limit stop; the resume handoff reads it back.
pub const TIME_LIMIT_EVENT: &str = "worker_time_limit";
/// First line of the checkpoint commit, so it is recognisable in `git log`.
pub const CHECKPOINT_SUBJECT_PREFIX: &str = "WIP checkpoint (Kronn)";

/// KT-2107 — which of Kronn's limits stopped a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopKind {
    /// The wall-clock limit of one run.
    TimeLimit,
    /// No output for the inactivity limit (the stream's or the model watchdog's).
    Inactivity,
}

impl StopKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::TimeLimit => "time_limit",
            Self::Inactivity => "inactivity",
        }
    }

    /// A stop recorded before kinds existed was a time-limit stop.
    fn read(stop: &Value) -> Self {
        match stop["kind"].as_str() {
            Some("inactivity") => Self::Inactivity,
            _ => Self::TimeLimit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitStage {
    /// The limit is about 30 minutes away (90 of 120).
    Near,
    /// The limit is about 10 minutes away (110 of 120).
    Imminent,
}

impl LimitStage {
    fn as_str(self) -> &'static str {
        match self {
            Self::Near => "near",
            Self::Imminent => "imminent",
        }
    }
}

/// The wall-clock budget of a run for this provider. Mirrors the choice the run
/// loop makes when it arms its deadline (hosted budget, except Ollama's own).
pub(crate) fn global_limit(agent: &AgentType, hosted_min: u32, local_min: u32) -> Duration {
    let minutes =
        crate::models::clamp_agent_global_timeout_min(u64::from(if *agent == AgentType::Ollama {
            local_min
        } else {
            hosted_min
        }));
    Duration::from_secs(u64::from(minutes) * 60)
}

/// Where `elapsed` stands against `limit`. The leads (30 and 10 minutes) shrink
/// with a short limit so a 20-minute budget is not warned from its first minute.
pub(crate) fn limit_stage(limit: Duration, elapsed: Duration) -> Option<LimitStage> {
    if limit.is_zero() {
        return None;
    }
    let near = limit.saturating_sub(NEAR_LEAD.min(limit / 4));
    let imminent = limit.saturating_sub(IMMINENT_LEAD.min(limit / 12));
    if elapsed >= imminent {
        Some(LimitStage::Imminent)
    } else if elapsed >= near {
        Some(LimitStage::Near)
    } else {
        None
    }
}

fn minutes(duration: Duration) -> u64 {
    duration.as_secs() / 60
}

/// The `time_limit` object a worker finds in a Kronn tool result, or `None`
/// while the limit is still far.
pub(crate) fn time_limit_notice(limit: Duration, elapsed: Duration) -> Option<Value> {
    let stage = limit_stage(limit, elapsed)?;
    let remaining = limit.saturating_sub(elapsed);
    let notice = match stage {
        LimitStage::Near => format!(
            "The execution time limit is near: {} of {} min used, about {} min left. Commit \
             what works now with `task_exec_commit`, then deliver with `task_exec_deliver` as \
             soon as the DoD is met.",
            minutes(elapsed),
            minutes(limit),
            minutes(remaining)
        ),
        LimitStage::Imminent => format!(
            "FINAL WARNING: {} of {} min used, about {} min left before Kronn stops you. Stop \
             exploring: commit your changes with `task_exec_commit` and call \
             `task_exec_deliver` NOW. Work left uncommitted at the limit is only checkpointed \
             (WIP), never delivered.",
            minutes(elapsed),
            minutes(limit),
            minutes(remaining)
        ),
    };
    Some(json!({
        "stage": stage.as_str(),
        "elapsed_min": minutes(elapsed),
        "limit_min": minutes(limit),
        "remaining_min": minutes(remaining),
        "notice": notice,
    }))
}

/// KT-2037 — the `time_limit` object of a tool result: the notice when the limit
/// is near, else the plain clock (`stage: ok`), always with the time the run ends.
pub(crate) fn time_limit_clock(
    limit: Duration,
    elapsed: Duration,
    started: DateTime<Utc>,
) -> Value {
    let mut clock = time_limit_notice(limit, elapsed).unwrap_or_else(|| {
        json!({
            "stage": "ok",
            "elapsed_min": minutes(elapsed),
            "limit_min": minutes(limit),
            "remaining_min": minutes(limit.saturating_sub(elapsed)),
        })
    });
    let ends_at = chrono::Duration::from_std(limit)
        .ok()
        .and_then(|limit| started.checked_add_signed(limit))
        .unwrap_or(started);
    // "Now" is the start plus the elapsed time, so the clock reads the same in a test.
    let now = chrono::Duration::from_std(elapsed)
        .ok()
        .and_then(|elapsed| started.checked_add_signed(elapsed))
        .unwrap_or(started);
    clock["ends_at"] = json!(crate::core::agent_fallback::stamp_from(ends_at, now));
    clock
}

/// The clock of the worker running `dispatch_job_id`, measured from the moment
/// its agent actually started (queue time is not worker time).
pub(crate) async fn worker_time_limit_notice(
    state: &crate::AppState,
    dispatch_job_id: &str,
    agent: &AgentType,
) -> Option<Value> {
    let id = dispatch_job_id.to_string();
    let dispatch = state
        .db
        .with_read_conn(move |conn| crate::db::agent_dispatch::get(conn, &id))
        .await
        .ok()
        .flatten()?;
    let started = dispatch.agent_started_at.or(dispatch.claimed_at)?;
    let elapsed = (Utc::now() - started).to_std().unwrap_or_default();
    let limit = {
        let config = state.config.read().await;
        global_limit(
            agent,
            config.server.agent_global_timeout_min,
            config.server.local_agent_global_timeout_min,
        )
    };
    Some(time_limit_clock(limit, elapsed, started))
}

/// KT-2037 — the brief's time budget, in minutes: a launch can wait in the worker
/// queue, so the end time is read from `task_exec_status`, not printed here.
pub fn brief_section(
    limit: Duration,
    local_agent: bool,
    spawned_cli: bool,
    lang: RoomLang,
) -> String {
    let budget = minutes(limit);
    // A local agent's limit is a setting of its own: name the field that holds it.
    let setting = if local_agent {
        lang.pick(
            "Durée maximale des agents locaux (Ollama)",
            "Maximum local-agent duration (Ollama)",
            "Duración máxima de agentes locales (Ollama)",
            "本地代理最长执行时间（Ollama）",
        )
    } else {
        lang.pick(
            "Durée maximale d'une exécution agent",
            "Maximum agent execution duration",
            "Duración máxima de una ejecución del agente",
            "代理单次执行最长时间",
        )
    };
    let mut section = lang.pick(
        format!(
            "## Limite de temps\n\
             Ce run peut durer {budget} min, comptées à partir du démarrage de votre processus \
             (Réglages › Agents et modèles › {setting}). Kronn arrête alors le processus, et une commande \
             encore en cours est tuée avec lui."
        ),
        format!(
            "## Time limit\n\
             This run may last {budget} min, counted from the start of your process (Settings › \
             Agents and models › {setting}). Kronn then stops the process, and a command still running is \
             killed with it."
        ),
        format!(
            "## Límite de tiempo\n\
             Esta ejecución puede durar {budget} min, contados desde el inicio de tu proceso \
             (Ajustes › Agentes y modelos › {setting}). Entonces Kronn detiene el proceso, y un \
             comando que siga en curso muere con él."
        ),
        format!(
            "## 时间限制\n\
             本次运行最长可持续 {budget} 分钟，从您的进程启动时开始计算\
             （设置 › 代理与模型 › {setting}）。届时 Kronn 会停止该进程，仍在运行的命令也会随之\
             被终止。"
        ),
    );
    // Only a spawned CLI worker has `task_exec_status`.
    if spawned_cli {
        section.push_str(lang.pick(
            " `task_exec_status` renvoie `time_limit` avec les minutes restantes et l'heure de \
             fin du run : lisez-le avant toute commande qui peut durer plus de 10 minutes, et ne \
             lancez jamais une commande qui ne peut pas finir dans le temps restant.",
            " `task_exec_status` returns `time_limit` with the minutes left and the time the run \
             ends: read it before any command that may run longer than 10 minutes, and never \
             start a command that cannot finish in the time left.",
            " `task_exec_status` devuelve `time_limit` con los minutos restantes y la hora en que \
             termina la ejecución: léelo antes de cualquier comando que pueda durar más de 10 \
             minutos, y nunca lances un comando que no pueda terminar en el tiempo restante.",
            "`task_exec_status` 会返回 `time_limit`，其中包含剩余分钟数和本次运行的结束时间：\
             在执行任何可能超过 10 分钟的命令之前请先读取它，并且绝不要启动无法在剩余时间内\
             完成的命令。",
        ));
    }
    section.push_str("\n\n");
    section
}

/// What the limit stop left in the worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Paths that were uncommitted when the worker was stopped.
    pub files: Vec<String>,
    /// The WIP commit on the task branch, when one could be made.
    pub commit: Option<String>,
    /// `git diff HEAD` kept as evidence when no commit could be made.
    pub patch: Option<String>,
    pub patch_truncated: bool,
    /// Why no commit was made.
    pub commit_error: Option<String>,
}

fn checkpoint_message(
    reference: &str,
    files: usize,
    kind: StopKind,
    elapsed: Duration,
    limit: Duration,
) -> String {
    let (stopped_by, trailer) = match kind {
        StopKind::TimeLimit => (
            format!("the {}-minute execution limit", minutes(limit)),
            "execution-time-limit",
        ),
        StopKind::Inactivity => (
            format!("{} min without output", minutes(limit)),
            "inactivity-timeout",
        ),
    };
    format!(
        "{CHECKPOINT_SUBJECT_PREFIX}: {reference} worker stopped by {stopped_by}\n\n\
         Uncommitted work of a worker stopped after {} min ({files} path(s)). This is not a \
         delivery: the resumed worker reviews it and builds on it.\n\n\
         Kronn-Checkpoint: {trailer}",
        minutes(elapsed),
    )
}

fn diff_patch(root: &Path) -> Option<(String, bool)> {
    let output = crate::core::lane_git::git(root)
        .ok()?
        .args([
            "diff",
            "--ignore-submodules=dirty",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
            "--binary",
        ])
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let mut patch = output.stdout;
    let truncated = patch.len() > PATCH_MAX_BYTES;
    patch.truncate(PATCH_MAX_BYTES);
    Some((String::from_utf8_lossy(&patch).into_owned(), truncated))
}

/// Checkpoint a worktree whose worker the limit just stopped. `None` when it is
/// clean. The WIP commit is signed off like every Kronn-mediated commit; when it
/// cannot be made (an unfinished merge, a hook refusing it…) the worktree stays
/// as it is and a patch of the tracked changes goes into the evidence instead.
pub fn checkpoint_worktree(
    root: &Path,
    reference: &str,
    elapsed: Duration,
    limit: Duration,
    data_dir_lock: Option<&std::fs::File>,
) -> Result<Option<Checkpoint>, String> {
    checkpoint_worktree_with_hooks(
        root,
        reference,
        StopKind::TimeLimit,
        elapsed,
        limit,
        data_dir_lock,
        WorkerCommitHooks::default(),
    )
}

/// [`checkpoint_worktree`] under the project's worker commit hook policy
/// (KT-1745).
pub(crate) fn checkpoint_worktree_with_hooks(
    root: &Path,
    reference: &str,
    kind: StopKind,
    elapsed: Duration,
    limit: Duration,
    data_dir_lock: Option<&std::fs::File>,
    hooks: WorkerCommitHooks,
) -> Result<Option<Checkpoint>, String> {
    let dirty = crate::core::worktree::worktree_dirty_files(root)?;
    if dirty.is_empty() {
        return Ok(None);
    }
    let files: Vec<String> = dirty.into_iter().map(|file| file.path).collect();
    let message = checkpoint_message(reference, files.len(), kind, elapsed, limit);
    let committed = if crate::api::git_ops::merge_in_progress(root) {
        Err("a merge is in progress in the worktree".to_string())
    } else {
        crate::api::git_ops::run_git_commit_for_worker(
            root,
            &files,
            &message,
            false,
            false,
            data_dir_lock,
            hooks,
        )
    };
    Ok(Some(match committed {
        Ok(commit) => Checkpoint {
            files,
            commit: Some(commit.hash),
            patch: None,
            patch_truncated: false,
            commit_error: None,
        },
        Err(error) => {
            let patch = diff_patch(root);
            Checkpoint {
                files,
                commit: None,
                patch_truncated: patch.as_ref().is_some_and(|(_, truncated)| *truncated),
                patch: patch.map(|(text, _)| text),
                commit_error: Some(error),
            }
        }
    }))
}

/// Record that the limit stopped the worker of `dispatch_job_id`: how long that
/// generation ran and what was checkpointed. Returns whether an execution was
/// found for the dispatch.
pub(crate) fn record_time_limit_stop(
    conn: &Connection,
    dispatch_job_id: &str,
    kind: StopKind,
    elapsed: Duration,
    limit: Duration,
    checkpoint: Option<&Checkpoint>,
) -> Result<bool> {
    let Some(execution) =
        crate::db::orchestration::get_execution_for_dispatch(conn, dispatch_job_id)?
    else {
        return Ok(false);
    };
    record_stop(
        conn,
        &execution.id,
        dispatch_job_id,
        kind,
        elapsed,
        limit,
        checkpoint,
    )?;
    Ok(true)
}

/// A stop of the run time limit; see [`record_stop`].
pub fn record_stop_event(
    conn: &Connection,
    execution_id: &str,
    dispatch_job_id: &str,
    elapsed: Duration,
    limit: Duration,
    checkpoint: Option<&Checkpoint>,
) -> Result<()> {
    record_stop(
        conn,
        execution_id,
        dispatch_job_id,
        StopKind::TimeLimit,
        elapsed,
        limit,
        checkpoint,
    )
}

/// Journals a stop of `kind`: `limit` is the bound that fired (the run limit, or
/// the silence allowed), `elapsed` how long the run had lasted.
pub fn record_stop(
    conn: &Connection,
    execution_id: &str,
    dispatch_job_id: &str,
    kind: StopKind,
    elapsed: Duration,
    limit: Duration,
    checkpoint: Option<&Checkpoint>,
) -> Result<()> {
    let previous: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = ?2",
        rusqlite::params![execution_id, TIME_LIMIT_EVENT],
        |row| row.get(0),
    )?;
    let mut changes = json!({
        "generation": previous + 1,
        "kind": kind.as_str(),
        "dispatch_job_id": dispatch_job_id,
        "elapsed_secs": elapsed.as_secs(),
        "limit_secs": limit.as_secs(),
    });
    if let Some(checkpoint) = checkpoint {
        changes["files"] = json!(checkpoint.files);
        changes["checkpoint_commit"] = json!(checkpoint.commit);
        changes["patch"] = json!(checkpoint.patch);
        changes["patch_truncated"] = json!(checkpoint.patch_truncated);
        changes["commit_error"] = json!(checkpoint.commit_error);
    }
    crate::db::orchestration::record_execution_event(
        conn,
        execution_id,
        TIME_LIMIT_EVENT,
        // Not a transition: one into `Working` would end a delivery refusal's
        // validity (`latest_delivery_refusal`) that the stop does not.
        None,
        None,
        &crate::models::PlanningActor {
            kind: crate::models::PlanningActorKind::Backend,
            id: Some("orchestrator".to_string()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        },
        changes,
    )
}

/// The run loop's hook: the limit has just stopped the worker of
/// `dispatch_job_id`, whose process is already dead. Checkpoints its worktree and
/// records the stop. Best effort — a failure is logged, never raised: the
/// worker's dispatch must settle either way.
pub async fn checkpoint_stopped_worker(
    state: &crate::AppState,
    dispatch_job_id: &str,
    kind: StopKind,
    elapsed: Duration,
    limit: Duration,
) {
    let id = dispatch_job_id.to_string();
    let lookup = state
        .db
        .with_read_conn(move |conn| {
            let Some(execution) = crate::db::orchestration::get_execution_for_dispatch(conn, &id)?
            else {
                return Ok(None);
            };
            let workspace =
                crate::db::discussion_workspaces::get_managed_for_execution(conn, &execution.id)?;
            let hooks = crate::db::projects::worker_commit_hooks(
                conn,
                workspace
                    .as_ref()
                    .map(|workspace| workspace.project_id.as_str()),
            );
            let root = workspace.and_then(|workspace| workspace.canonical_path);
            let task_number: i64 = conn.query_row(
                "SELECT t.task_number FROM task_executions e \
                 JOIN planning_tasks t ON t.id = e.task_id WHERE e.id = ?1",
                [&execution.id],
                |row| row.get(0),
            )?;
            let reference = format!("KT-{task_number}");
            Ok(Some((root, reference, hooks)))
        })
        .await;
    let (root, reference, hooks) = match lookup {
        Ok(Some(found)) => found,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(
                dispatch_job_id,
                "time-limit checkpoint lookup failed: {error}"
            );
            return;
        }
    };
    let checkpoint = match root {
        Some(root) => {
            let lock = state.data_dir_lock.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                checkpoint_worktree_with_hooks(
                    Path::new(&root),
                    &reference,
                    kind,
                    elapsed,
                    limit,
                    lock.as_deref(),
                    hooks,
                )
            })
            .await;
            match outcome {
                Ok(Ok(checkpoint)) => checkpoint,
                Ok(Err(error)) => {
                    tracing::warn!(dispatch_job_id, "time-limit checkpoint failed: {error}");
                    Some(unread_checkpoint())
                }
                Err(error) => {
                    tracing::warn!(
                        dispatch_job_id,
                        "time-limit checkpoint task failed: {error}"
                    );
                    Some(unread_checkpoint())
                }
            }
        }
        None => Some(no_worktree_checkpoint()),
    };
    let id = dispatch_job_id.to_string();
    if let Err(error) = state
        .db
        .with_conn(move |conn| {
            record_time_limit_stop(conn, &id, kind, elapsed, limit, checkpoint.as_ref())
        })
        .await
    {
        tracing::warn!(dispatch_job_id, "time-limit stop not recorded: {error}");
    }
}

/// What a stop journals when the worktree could not be looked at: without it the
/// record reads back as "the worktree was clean".
fn unread_checkpoint() -> Checkpoint {
    Checkpoint {
        files: Vec::new(),
        commit: None,
        patch: None,
        patch_truncated: false,
        commit_error: Some(UNREAD_WORKTREE.to_string()),
    }
}

/// The stop of a worker that has no managed worktree to look at.
fn no_worktree_checkpoint() -> Checkpoint {
    Checkpoint {
        commit_error: Some(NO_WORKTREE.to_string()),
        ..unread_checkpoint()
    }
}

const UNREAD_WORKTREE: &str = "worktree not inspected";
const NO_WORKTREE: &str = "no managed worktree";

/// Whether a journaled stop records an uninspected worktree.
fn unread_stop(stop: &Value) -> bool {
    matches!(
        stop["commit_error"].as_str(),
        Some(UNREAD_WORKTREE | NO_WORKTREE)
    )
}

fn no_worktree_stop(stop: &Value) -> bool {
    stop["commit_error"].as_str() == Some(NO_WORKTREE)
}

/// KT-2037 — a limit stop read back from the journal for one run of a dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitStop {
    pub kind: StopKind,
    pub elapsed: Duration,
    pub limit: Duration,
    /// How many paths were uncommitted when the worker was stopped.
    pub files: usize,
    /// The WIP commit that holds them, when one could be made.
    pub checkpoint_commit: Option<String>,
    /// The worktree could not be inspected: `files` says nothing about it.
    pub unread: bool,
    /// There was no managed worktree at all (a subset of `unread`).
    pub no_worktree: bool,
}

impl LimitStop {
    /// What the stop left of the worker's work, as one sentence.
    pub fn kept(&self, lang: RoomLang) -> String {
        let files = self.files;
        if self.no_worktree {
            return lang
                .pick(
                    "Ses commits sont conservés ; ce worker n'avait pas de worktree géré.",
                    "Its commits are kept; this worker had no managed worktree.",
                    "Sus commits se conservan; este worker no tenía un worktree gestionado.",
                    "其提交已保留；该 worker 没有受管理的工作树。",
                )
                .to_string();
        }
        if self.unread {
            return lang
                .pick(
                    "Ses commits sont conservés ; le worktree n'a pas pu être inspecté, des fichiers non commités peuvent y rester.",
                    "Its commits are kept; the worktree could not be inspected, so uncommitted files may remain in it.",
                    "Sus commits se conservan; no se pudo inspeccionar el worktree, así que pueden quedar archivos sin commit.",
                    "其提交已保留；无法检查工作树，其中可能仍有未提交的文件。",
                )
                .to_string();
        }
        match (self.checkpoint_commit.as_deref(), files) {
            (Some(commit), _) => lang.pick(
                format!(
                    "Ses commits sont conservés et ses {files} fichier(s) non commités sont dans le \
                     commit WIP `{commit}`."
                ),
                format!(
                    "Its commits are kept and its {files} uncommitted file(s) are saved in WIP \
                     commit `{commit}`."
                ),
                format!(
                    "Sus commits se conservan y sus {files} archivo(s) sin commit están en el \
                     commit WIP `{commit}`."
                ),
                format!("其提交已保留，其 {files} 个未提交的文件已保存在 WIP 提交 `{commit}` 中。"),
            ),
            (None, 0) => lang
                .pick(
                    "Ses commits sont conservés ; le worktree était propre.",
                    "Its commits are kept; the worktree was clean.",
                    "Sus commits se conservan; el worktree estaba limpio.",
                    "其提交已保留；工作树是干净的。",
                )
                .to_string(),
            (None, _) => lang.pick(
                format!(
                    "Ses commits sont conservés ; {files} fichier(s) non commités sont restés dans \
                     le worktree."
                ),
                format!(
                    "Its commits are kept; {files} uncommitted file(s) stayed in the worktree (no \
                     WIP commit could be made)."
                ),
                format!(
                    "Sus commits se conservan; {files} archivo(s) sin commit quedaron en el \
                     worktree (no se pudo hacer un commit WIP)."
                ),
                format!("其提交已保留；{files} 个未提交的文件仍留在工作树中（无法创建 WIP 提交）。"),
            ),
        }
    }
}

/// KT-2115 item 21 — the stop is read in the journal of the dispatch's own
/// execution (the one [`record_time_limit_stop`] journals it on), through the
/// journal's per-execution index: every failed dispatch asks, and the whole
/// journal is tens of thousands of rows. `CROSS JOIN` fixes the join order:
/// left to itself, the planner may walk the journal first.
/// Both stamps are `to_rfc3339()` of UTC: their string order is time order.
pub(crate) const LIMIT_STOP_OF_DISPATCH_SQL: &str = "SELECT e.changes_json \
     FROM agent_dispatch_jobs j \
     CROSS JOIN task_executions x \
     CROSS JOIN task_execution_events e \
     WHERE j.id = ?1 AND x.dispatch_job_id = j.id AND e.task_execution_id = x.id \
       AND e.action = ?2 \
       AND json_extract(e.changes_json, '$.dispatch_job_id') = ?1 \
       AND e.created_at >= j.claimed_at \
     ORDER BY e.created_at DESC, e.rowid DESC LIMIT 1";

/// The limit stop of the current run of `dispatch_job_id`, when the limit is what
/// ended it. A stop older than the dispatch's claim belongs to an earlier run of
/// the same dispatch (a requeue) and is not this run's.
pub fn limit_stop_of_dispatch(
    conn: &Connection,
    dispatch_job_id: &str,
) -> Result<Option<LimitStop>> {
    let changes: Option<String> = conn
        .query_row(
            LIMIT_STOP_OF_DISPATCH_SQL,
            rusqlite::params![dispatch_job_id, TIME_LIMIT_EVENT],
            |row| row.get(0),
        )
        .optional()?;
    let Some(changes) = changes else {
        return Ok(None);
    };
    let stop: Value = serde_json::from_str(&changes)?;
    Ok(Some(LimitStop {
        kind: StopKind::read(&stop),
        elapsed: Duration::from_secs(stop["elapsed_secs"].as_u64().unwrap_or(0)),
        limit: Duration::from_secs(stop["limit_secs"].as_u64().unwrap_or(0)),
        files: stop["files"].as_array().map_or(0, Vec::len),
        checkpoint_commit: stop["checkpoint_commit"].as_str().map(str::to_string),
        unread: unread_stop(&stop),
        no_worktree: no_worktree_stop(&stop),
    }))
}

/// The dispatch `last_error` of a run the limit stopped. The cause sits in the
/// first 160 characters, which is all the compact status shows.
pub fn stop_diagnostic(stop: &LimitStop) -> String {
    if stop.kind == StopKind::Inactivity {
        return format!(
            "task worker stopped by Kronn: failure_kind=inactivity_timeout; {} min without output \
             after {} min of run (Settings › Agents and models, Agent inactivity timeout). The worker reported \
             no failure and had not delivered. {} Use `task_exec_resume`, or `task_exec_reassign` \
             with a `reason` that says what was running when the output stopped.",
            minutes(stop.limit),
            minutes(stop.elapsed),
            stop.kept(RoomLang::En),
        );
    }
    format!(
        "task worker stopped by Kronn: failure_kind=execution_time_limit; ran {} of {} min, the \
         limit of one run of its agent (Settings › Agents and models). The worker reported no failure and \
         had not delivered. {} A resumed worker gets the same limit again: use \
         `task_exec_resume`, or `task_exec_reassign` with a `reason` that tells it which long \
         command not to run again.",
        minutes(stop.elapsed),
        minutes(stop.limit),
        stop.kept(RoomLang::En),
    )
}

/// The budget, in minutes, of the run the execution's current agent starts: a
/// reassignment or a fallback may have moved it to an agent with another limit.
/// `None` for a joined CLI worker: Kronn runs no process for it and stops none.
pub(crate) fn run_budget_minutes(
    conn: &Connection,
    execution_id: &str,
    (hosted_min, local_min): (u32, u32),
) -> Option<u64> {
    let agent: Option<String> = conn
        .query_row(
            "SELECT worker_agent_type FROM task_executions \
             WHERE id = ?1 AND worker_target_kind IS NOT 'cli'",
            [execution_id],
            |row| row.get(0),
        )
        .ok()?;
    let agent = crate::db::orchestration::agent_type_from_db(&agent?).ok()?;
    Some(minutes(global_limit(&agent, hosted_min, local_min)))
}

/// The handoff line that restates the budget: the pinned brief states the one of
/// the agent the execution was launched with.
pub(crate) fn run_budget_line(
    conn: &Connection,
    execution_id: &str,
    lang: RoomLang,
) -> Option<String> {
    let budget = run_budget_minutes(
        conn,
        execution_id,
        crate::core::config::saved_agent_global_timeouts(),
    )?;
    Some(lang.pick(
        format!("**Limite de temps** — ce run peut durer {budget} min."),
        format!("**Time limit** — this run may last {budget} min."),
        format!("**Límite de tiempo** — esta ejecución puede durar {budget} min."),
        format!("**时间限制** — 本次运行最长可持续 {budget} 分钟。"),
    ))
}

/// What the resume handoff says about the earlier generations: how long each
/// ran and what the limit left behind. `None` when no limit ever stopped this
/// execution.
pub(crate) fn handoff_note(
    conn: &Connection,
    execution_id: &str,
    lang: RoomLang,
) -> Option<String> {
    let mut statement = conn
        .prepare(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 ORDER BY created_at, rowid",
        )
        .ok()?;
    let stops: Vec<Value> = statement
        .query_map(rusqlite::params![execution_id, TIME_LIMIT_EVENT], |row| {
            row.get::<_, String>(0)
        })
        .ok()?
        .filter_map(|row| row.ok())
        .filter_map(|text| serde_json::from_str(&text).ok())
        .collect();
    if stops.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    for stop in &stops {
        let generation = stop["generation"].as_i64().unwrap_or(0);
        let elapsed = stop["elapsed_secs"].as_u64().unwrap_or(0) / 60;
        let limit = stop["limit_secs"].as_u64().unwrap_or(0) / 60;
        let count = stop["files"].as_array().map_or(0, Vec::len);
        let outcome = match (
            stop["checkpoint_commit"].as_str(),
            stop["patch"].as_str().is_some(),
            count,
        ) {
            (Some(commit), _, count) => lang.pick(
                format!(
                    "ses {count} fichier(s) non commités ont été sauvegardés dans le commit \
                     WIP `{commit}` de la branche de la tâche (message « {CHECKPOINT_SUBJECT_PREFIX} »)"
                ),
                format!(
                    "its {count} uncommitted file(s) were saved in WIP commit `{commit}` on \
                     the task branch (message \"{CHECKPOINT_SUBJECT_PREFIX}\")"
                ),
                format!(
                    "sus {count} archivo(s) sin commit se guardaron en el commit WIP `{commit}` \
                     de la rama de la tarea (mensaje «{CHECKPOINT_SUBJECT_PREFIX}»)"
                ),
                format!(
                    "其 {count} 个未提交的文件已保存到任务分支上的 WIP 提交 `{commit}` 中\
                     （提交信息为“{CHECKPOINT_SUBJECT_PREFIX}”）"
                ),
            ),
            (None, true, count) => lang.pick(
                format!(
                    "aucun commit n'a pu être fait ; {count} fichier(s) non commités sont \
                     restés dans le worktree et un patch est conservé dans les preuves de \
                     l'exécution (événement `{TIME_LIMIT_EVENT}`)"
                ),
                format!(
                    "no commit could be made; {count} uncommitted file(s) stayed in the \
                     worktree and a patch is kept in the execution evidence (`{TIME_LIMIT_EVENT}` \
                     event)"
                ),
                format!(
                    "no se pudo hacer ningún commit; {count} archivo(s) sin commit se quedaron \
                     en el worktree y se conserva un parche en las evidencias de la ejecución \
                     (evento `{TIME_LIMIT_EVENT}`)"
                ),
                format!(
                    "未能创建提交；{count} 个未提交的文件留在了工作树中，执行证据中保留了一个补丁\
                     （事件 `{TIME_LIMIT_EVENT}`）"
                ),
            ),
            (None, false, 0) if no_worktree_stop(stop) => lang
                .pick(
                    "ce worker n'avait pas de worktree géré",
                    "this worker had no managed worktree",
                    "este worker no tenía un worktree gestionado",
                    "此 worker 没有受管理的工作树",
                )
                .to_string(),
            (None, false, 0) if unread_stop(stop) => lang
                .pick(
                    "le worktree n'a pas pu être inspecté",
                    "the worktree could not be inspected",
                    "no se pudo inspeccionar el worktree",
                    "无法检查工作树",
                )
                .to_string(),
            (None, false, 0) => lang
                .pick(
                    "le worktree était propre",
                    "the worktree was clean",
                    "el worktree estaba limpio",
                    "工作树是干净的",
                )
                .to_string(),
            (None, false, count) => lang.pick(
                format!("{count} fichier(s) non commités sont restés dans le worktree"),
                format!("{count} uncommitted file(s) stayed in the worktree"),
                format!("{count} archivo(s) sin commit se quedaron en el worktree"),
                format!("{count} 个未提交的文件留在了工作树中"),
            ),
        };
        lines.push(match StopKind::read(stop) {
            StopKind::TimeLimit => lang.pick(
                format!(
                    "- génération {generation} : {elapsed} min sur {limit} min de limite, arrêtée par \
                     la limite ; {outcome}."
                ),
                format!(
                    "- generation {generation}: {elapsed} min of the {limit}-min limit, stopped by \
                     the limit; {outcome}."
                ),
                format!(
                    "- generación {generation}: {elapsed} min de un límite de {limit} min, detenida \
                     por el límite; {outcome}."
                ),
                format!(
                    "- 第 {generation} 轮：已运行 {elapsed} 分钟（限制为 {limit} 分钟），因达到限制而被\
                     停止；{outcome}。"
                ),
            ),
            StopKind::Inactivity => lang.pick(
                format!(
                    "- génération {generation} : arrêtée après {limit} min sans sortie, au bout de \
                     {elapsed} min ; {outcome}."
                ),
                format!(
                    "- generation {generation}: stopped after {limit} min without output, {elapsed} \
                     min into the run; {outcome}."
                ),
                format!(
                    "- generación {generation}: detenida tras {limit} min sin salida, a los \
                     {elapsed} min de ejecución; {outcome}."
                ),
                format!(
                    "- 第 {generation} 轮：连续 {limit} 分钟没有输出后被停止，此时已运行 {elapsed} \
                     分钟；{outcome}。"
                ),
            ),
        });
    }
    // KT-1775 — a WIP commit takes the whole worktree, unfinished edits included.
    if stops
        .iter()
        .any(|stop| stop["checkpoint_commit"].as_str().is_some())
    {
        lines.push(
            lang.pick(
                "Un commit WIP prend tout le worktree, y compris une modification en cours sans \
                 rapport avec la tâche : relisez chaque bloc de son diff et, pour ceux hors du \
                 périmètre du ticket, confirmez-les dans votre livraison ou annulez-les.",
                "A WIP commit takes the whole worktree, even an unfinished edit unrelated to the \
                 task: read every hunk of its diff and, for those outside the ticket's scope, \
                 confirm them in your delivery or revert them.",
                "Un commit WIP recoge todo el worktree, incluso una modificación a medias sin \
                 relación con la tarea: lee cada bloque de su diff y, para los que queden fuera \
                 del alcance del ticket, confírmalos en tu entrega o reviértelos.",
                "WIP 提交会包含整个工作树，甚至包括与任务无关的未完成修改：请逐块检查其 diff，\
                 对超出任务范围的部分，在交付中予以确认或将其还原。",
            )
            .to_string(),
        );
    }
    let list = lines.join("\n");
    let budget = run_budget_minutes(
        conn,
        execution_id,
        crate::core::config::saved_agent_global_timeouts(),
    );
    // No budget is stated to a worker Kronn does not stop (a joined CLI).
    let advice = match budget {
        Some(budget) => lang.pick(
            format!("Ce run peut durer {budget} min : ne relancez pas"),
            format!("This run may last {budget} min: do not start again"),
            format!("Esta ejecución puede durar {budget} min: no vuelvas a lanzar"),
            format!("本次运行最长可持续 {budget} 分钟：不要再次启动"),
        ),
        None => lang
            .pick(
                "Ne relancez pas",
                "Do not start again",
                "No vuelvas a lanzar",
                "不要再次启动",
            )
            .to_string(),
    };
    // KT-2107 — a generation stopped for lack of output did not reach any limit.
    if stops
        .iter()
        .any(|stop| StopKind::read(stop) == StopKind::Inactivity)
    {
        return Some(lang.pick(
            format!(
                "**Arrêts par Kronn** — les générations précédentes ont été arrêtées par Kronn \
                 :\n{list}\n\
                 Relisez ce travail (`git show` du commit WIP, ou `git diff`), poursuivez-le sans \
                 réécrire l'historique, commitez avec l'outil de commit déclaré et livrez avec \
                 `task_exec_deliver`. {advice} la commande qui tournait, ou restait muette, quand \
                 une génération a été arrêtée ; lancez seulement les tests ciblés, puis livrez."
            ),
            format!(
                "**Stopped by Kronn** — earlier generations were stopped by Kronn:\n{list}\n\
                 Review that work (`git show` of the WIP commit, or `git diff`), carry on without \
                 rewriting history, commit with the declared commit tool and deliver with \
                 `task_exec_deliver`. {advice} the command that was running, or silent, when a \
                 generation was stopped; run the targeted tests only, then deliver."
            ),
            format!(
                "**Detenciones por Kronn** — Kronn detuvo las generaciones anteriores:\n{list}\n\
                 Revisa ese trabajo (`git show` del commit WIP, o `git diff`), continúalo sin \
                 reescribir el historial, haz commit con la herramienta de commit declarada y \
                 entrega con `task_exec_deliver`. {advice} el comando que se estaba ejecutando, o \
                 que se quedó en silencio, cuando se detuvo una generación; ejecuta solo las \
                 pruebas específicas y luego entrega."
            ),
            format!(
                "**被 Kronn 停止** — 之前的几轮运行被 Kronn 停止：\n{list}\n\
                 请检查这些工作（WIP 提交的 `git show`，或 `git diff`），在不改写历史的前提下继续，\
                 用声明的提交工具提交，并通过 `task_exec_deliver` 交付。{advice}某一轮被停止时\
                 正在运行或一直没有输出的命令；只运行有针对性的测试，然后交付。"
            ),
        ));
    }
    Some(lang.pick(
        format!(
            "**Limite de temps** — les générations précédentes ont été arrêtées par la limite \
             d'exécution :\n{list}\n\
             Relisez ce travail (`git show` du commit WIP, ou `git diff`), poursuivez-le sans \
             réécrire l'historique, commitez avec l'outil de commit déclaré et livrez avec \
             `task_exec_deliver` bien avant la limite. {advice} la commande longue qui \
             tournait quand une génération a été arrêtée par la limite ; lancez seulement les \
             tests ciblés, puis livrez."
        ),
        format!(
            "**Time limit** — earlier generations were stopped by the execution limit:\n{list}\n\
             Review that work (`git show` of the WIP commit, or `git diff`), carry on without \
             rewriting history, commit with the declared commit tool and deliver with \
             `task_exec_deliver` well before the limit. {advice} the long command that was \
             running when a generation was stopped by the limit; run the targeted tests only, \
             then deliver."
        ),
        format!(
            "**Límite de tiempo** — el límite de ejecución detuvo las generaciones anteriores:\
             \n{list}\n\
             Revisa ese trabajo (`git show` del commit WIP, o `git diff`), continúalo sin \
             reescribir el historial, haz commit con la herramienta de commit declarada y entrega \
             con `task_exec_deliver` mucho antes del límite. {advice} el comando largo que se \
             estaba ejecutando cuando el límite detuvo una generación; ejecuta solo las pruebas \
             específicas y luego entrega."
        ),
        format!(
            "**时间限制** — 之前的几轮运行被执行时间限制停止：\n{list}\n\
             请检查这些工作（WIP 提交的 `git show`，或 `git diff`），在不改写历史的前提下继续，\
             用声明的提交工具提交，并在达到限制之前尽早通过 `task_exec_deliver` 交付。{advice}\
             某一轮因达到限制被停止时正在运行的长命令；只运行有针对性的测试，然后交付。"
        ),
    ))
}

#[cfg(test)]
#[path = "worker_time_limit_tests.rs"]
mod tests;
