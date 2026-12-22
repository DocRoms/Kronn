use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use super::parse_dt;
use crate::models::{ModelTier, *};

/// Stable, language-neutral tombstone persisted in place of deleted content.
/// Keeping the row preserves chronology and reply links; the explanatory text
/// also reaches agent prompts so a missing turn is never silently inferred.
pub const DELETED_MESSAGE_CONTENT: &str = "[kronn:message-deleted] Original message removed by the user. Keep this timeline marker and do not infer or reconstruct the missing content.";

// ─── Discussions ────────────────────────────────────────────────────────────

/// Count total discussions (for pagination).
pub fn count_discussions(conn: &Connection) -> Result<u32> {
    let count: u32 = conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| row.get(0))?;
    Ok(count)
}

/// KT-1656 — the text of a turn still streaming is agent output too: it is kept in
/// `discussions.partial_response` until the turn completes or boot recovery turns
/// it into a message, so it is masked like a stored message
/// ([`mask_agent_output`]), not only when it becomes one.
///
/// KT-2285 — a caller that masked the text ahead ([`checkpoint_partial_response`])
/// leaves only a lookup here.
fn mask_partial_response(conn: &Connection, disc_id: &str, text: &str) -> Result<String> {
    let masked = crate::db::assistant_conversations::mask_for_discussion(conn, disc_id, text)?;
    Ok(agent_output_masked(masked))
}

/// The agent pass of a text: the one masked ahead for exactly this text
/// ([`crate::core::stored_redaction::AgentOutputAhead`]), else masked here.
fn agent_output_masked(text: String) -> String {
    match crate::core::stored_redaction::redact_agent_output_ahead(&text) {
        std::borrow::Cow::Owned(masked) => masked,
        std::borrow::Cow::Borrowed(_) => text,
    }
}

/// The exact durable dispatch a streaming checkpoint belongs to.
pub struct CheckpointDispatch {
    pub dispatch_id: String,
    pub trigger_message_id: String,
    pub connection_id: Option<String>,
}

/// A streaming checkpoint, masked on a blocking thread before the closure that
/// stores it (KT-2285): a long turn re-masks its whole partial reply each time.
pub async fn checkpoint_partial_response(
    db: &crate::db::Database,
    disc_id: String,
    partial: String,
    provenance: (AgentType, Option<String>),
    dispatch: Option<CheckpointDispatch>,
) -> Result<()> {
    let ahead = crate::core::stored_redaction::AgentOutputAhead::mask(vec![partial.clone()]).await;
    db.with_conn(move |conn| {
        ahead.scope(|| {
            let (agent, model) = (&provenance.0, provenance.1.as_deref());
            match &dispatch {
                Some(dispatch) => set_partial_response_for_dispatch(
                    conn,
                    &disc_id,
                    &partial,
                    (agent, model),
                    &dispatch.dispatch_id,
                    &dispatch.trigger_message_id,
                    dispatch.connection_id.as_deref(),
                )
                .map(|_| ()),
                None => set_partial_response(conn, &disc_id, Some(&partial), Some((agent, model))),
            }
        })
    })
    .await
}

/// Checkpoint the in-flight agent response. Called periodically from
/// `make_agent_stream` (every ~30s or ~100 chunks) so a backend restart
/// preserves what the agent has produced so far.
///
/// - Setting a non-null `partial` sets `partial_response_started_at` to NOW()
///   only if the column is currently NULL (first checkpoint of this run).
///   Subsequent checkpoints preserve the original timestamp — critical for
///   `recover_partial_responses` to place the recovered Agent message
///   chronologically before any later user message posted after restart.
/// - Setting `None` clears ALL checkpoint columns (normal completion).
///
/// `provenance` (KT-37) carries the agent + concrete attempted model so a
/// recovery after restart reconstructs the message WITH its provenance instead
/// of an anonymous, model-less bubble. `None` (or a legacy pre-089 checkpoint)
/// leaves both NULL — `recover_partial_responses` degrades gracefully.
pub fn set_partial_response(
    conn: &Connection,
    disc_id: &str,
    partial: Option<&str>,
    provenance: Option<(&AgentType, Option<&str>)>,
) -> Result<()> {
    match partial {
        Some(text) => {
            let masked = mask_partial_response(conn, disc_id, text)?;
            let text = masked.as_str();
            let agent_type = provenance.map(|(agent, _)| format_agent_type(agent));
            let model = provenance.and_then(|(_, model)| model);
            conn.execute(
                // KT-251 — the id is minted on the FIRST checkpoint and pinned by
                // COALESCE, like the timestamp beside it. An answer therefore has
                // one identity from its first streamed token to the salvaged
                // message, instead of being named only once it is already dead.
                "UPDATE discussions \
                 SET partial_response = ?2, \
                     partial_response_started_at = COALESCE(partial_response_started_at, ?3), \
                     partial_response_agent_type = ?4, \
                     partial_response_model = ?5, \
                     partial_response_message_id = \
                         COALESCE(partial_response_message_id, ?6), \
                     partial_response_dispatch_id = NULL, \
                     partial_response_trigger_message_id = NULL, \
                     partial_response_connection_id = NULL \
                 WHERE id = ?1",
                params![
                    disc_id,
                    text,
                    Utc::now().to_rfc3339(),
                    agent_type,
                    model,
                    uuid::Uuid::new_v4().to_string(),
                ],
            )?;
        }
        None => {
            conn.execute(
                "UPDATE discussions \
                 SET partial_response = NULL, partial_response_started_at = NULL, \
                     partial_response_agent_type = NULL, partial_response_model = NULL, \
                     partial_response_message_id = NULL, \
                     partial_response_dispatch_id = NULL, \
                     partial_response_trigger_message_id = NULL, \
                     partial_response_connection_id = NULL \
                 WHERE id = ?1",
                params![disc_id],
            )?;
        }
    }
    Ok(())
}

/// Checkpoint text for one exact durable dispatch.
///
/// The first writer owns the discussion's legacy single checkpoint slot until
/// it completes or boot recovery clears it. A newer queued follow-up therefore
/// cannot silently relabel a response that is already streaming.
pub fn set_partial_response_for_dispatch(
    conn: &Connection,
    disc_id: &str,
    partial: &str,
    provenance: (&AgentType, Option<&str>),
    dispatch_id: &str,
    trigger_message_id: &str,
    connection_id: Option<&str>,
) -> Result<bool> {
    let masked = mask_partial_response(conn, disc_id, partial)?;
    let partial = masked.as_str();
    let agent_type = format_agent_type(provenance.0);
    let changed = conn.execute(
        "UPDATE discussions
            SET partial_response = ?2,
                partial_response_started_at = COALESCE(partial_response_started_at, ?3),
                partial_response_agent_type = ?4,
                partial_response_model = ?5,
                partial_response_message_id = COALESCE(partial_response_message_id, ?6),
                partial_response_dispatch_id = ?7,
                partial_response_trigger_message_id = ?8,
                partial_response_connection_id = ?9
          WHERE id = ?1
            AND (partial_response_dispatch_id IS NULL OR partial_response_dispatch_id = ?7)",
        params![
            disc_id,
            partial,
            Utc::now().to_rfc3339(),
            agent_type,
            provenance.1,
            uuid::Uuid::new_v4().to_string(),
            dispatch_id,
            trigger_message_id,
            connection_id,
        ],
    )?;
    Ok(changed > 0)
}

/// Clear only the checkpoint owned by `dispatch_id`.
///
/// This prevents a late terminal callback from deleting a newer run's draft.
pub fn clear_partial_response_for_dispatch(
    conn: &Connection,
    disc_id: &str,
    dispatch_id: &str,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE discussions
            SET partial_response = NULL, partial_response_started_at = NULL,
                partial_response_agent_type = NULL, partial_response_model = NULL,
                partial_response_message_id = NULL,
                partial_response_dispatch_id = NULL,
                partial_response_trigger_message_id = NULL,
                partial_response_connection_id = NULL
          WHERE id = ?1 AND partial_response_dispatch_id = ?2",
        params![disc_id, dispatch_id],
    )?;
    Ok(changed > 0)
}

/// Recover any in-flight agent responses that were checkpointed but never
/// completed (process killed mid-stream). Called once at backend boot:
/// for each `discussion` with non-null `partial_response`, we save the
/// partial as an Agent message with a clear "interrupted" footer, then
/// clear the checkpoint.
///
/// Returns the list of recovered discussion ids so the caller can broadcast
/// a `PartialResponseRecovered` WS event — the frontend uses it to refetch
/// the affected discs + toast the user that their in-flight agents were
/// interrupted.
///
/// Chronology: each recovered message is timestamped with the discussion's
/// `partial_response_started_at` (when the agent began producing output),
/// NOT Utc::now(). Without this, a user who didn't see the partial
/// (frontend not yet connected) and resent their prompt would see the
/// recovered message appear AFTER their 2nd user message — confusing, and
/// the bug reported 2026-04-13.
///
/// Companion to the orphan workflow_runs scan in main.rs — together they
/// guarantee no fake-Running state survives a crash.
/// Mark/unmark a discussion as owing an agent run. Set at
/// enqueue (batch child creation, human message that will auto-reply);
/// cleared when the agent delivers. See `reconcile_awaiting_agents`.
pub fn set_awaiting_agent(conn: &Connection, disc_id: &str, awaiting: bool) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET awaiting_agent = ?2 WHERE id = ?1",
        rusqlite::params![disc_id, awaiting as i64],
    )?;
    Ok(())
}

/// Boot reconcile n°3. Finds discussions that were owed an agent
/// run which never produced any durable trace (queued batch child, or an
/// auto-reply never spawned) and were orphaned by a restart. Must run AFTER
/// `recover_partial_responses` (which converts in-flight partials into Agent
/// messages) so a disc that WAS streaming is already "answered" and skipped
/// here. Appends an interruption notice, then clears the flag — it NEVER
/// re-spawns (an interruption may be deliberate: the user shut the machine).
/// If the notice insert fails the flag is kept so the next boot retries
/// (retry can't duplicate: nothing was persisted). Returns the disc ids
/// marked, for a boot broadcast/toast.
pub fn reconcile_awaiting_agents(conn: &Connection) -> Result<Vec<String>> {
    // Candidates: flagged, and no partial left to recover. The last-message
    // check below is the precise guard (skip anything already answered).
    let candidates: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT id FROM discussions \
             WHERE awaiting_agent = 1
               AND partial_response IS NULL
               AND NOT EXISTS (
                   SELECT 1 FROM agent_dispatch_jobs
                   WHERE agent_dispatch_jobs.discussion_id = discussions.id
                     AND agent_dispatch_jobs.status IN ('Pending', 'Running')
               )",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.filter_map(|r| r.ok()).collect()
    };

    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    const FOOTER: &str = "⏸️ **Réponse interrompue** — le backend a redémarré avant qu'une \
        réponse de l'agent soit enregistrée pour cette discussion (interruption possiblement \
        volontaire). Relancez si besoin.\n\n\
        *Note pour l'agent relancé : ce message est un marqueur système, pas une réponse. \
        Ignorez-le et exécutez la demande du dernier message utilisateur ci-dessus — si c'est \
        un protocole à phases, reprenez à la première phase non complétée visible dans \
        l'historique.*";

    let mut marked = Vec::with_capacity(candidates.len());
    for disc_id in candidates {
        // Defensive: only act if the last message is still a User prompt with
        // no Agent answer after it. Anything else (already answered, or a
        // partial just recovered into an Agent message) → just clear the flag.
        let last_role: Option<String> = conn
            .query_row(
                "SELECT role FROM messages WHERE discussion_id = ?1 \
                 ORDER BY sort_order DESC LIMIT 1",
                rusqlite::params![&disc_id],
                |r| r.get(0),
            )
            .optional()?;
        let owed = matches!(last_role.as_deref(), Some("User"));
        if owed {
            let msg = DiscussionMessage {
                recovered_partial: false,
                session_tokens_at_message: None,
                model: None,
                lint_report: None,
                id: uuid::Uuid::new_v4().to_string(),
                role: MessageRole::Agent,
                channel: crate::models::MessageChannel::Main,
                content: FOOTER.to_string(),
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
                author_cli_ordinal: None,
                session_continuity: None,
                access: None,
                kind: Default::default(),
            };
            // If the notice can't be persisted, KEEP awaiting_agent=1 so the
            // next boot retries: no notice landed, so retrying can't duplicate
            // one, whereas clearing here loses the user's only signal forever.
            // Worst case of a persistent failure is one warn line per boot —
            // observable, unlike a silently dropped owed-run marker.
            if let Err(e) = insert_message(conn, &disc_id, &msg) {
                tracing::warn!(
                    "reconcile_awaiting_agents: failed to append notice for {}: {}",
                    disc_id,
                    e
                );
                continue;
            }
            marked.push(disc_id.clone());
        }
        if let Err(e) = set_awaiting_agent(conn, &disc_id, false) {
            tracing::warn!(
                "reconcile_awaiting_agents: failed to clear flag for {}: {}",
                disc_id,
                e
            );
        }
    }
    Ok(marked)
}

pub fn recover_partial_responses(conn: &Connection) -> Result<Vec<String>> {
    type PartialRow = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let triples: Vec<PartialRow> = {
        let mut stmt = conn.prepare(
            "SELECT id, partial_response, partial_response_started_at, \
                    partial_response_agent_type, partial_response_model, \
                    partial_response_message_id, partial_response_trigger_message_id, \
                    partial_response_dispatch_id \
             FROM discussions WHERE partial_response IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })?;
        rows.filter_map(|r| r.ok()).collect()
    };

    if triples.is_empty() {
        return Ok(Vec::new());
    }

    const FOOTER: &str = "\n\n---\n⚠️ **Réflexion interrompue** — le backend a été redémarré pendant que cet agent répondait. \
        Voici ce qu'il avait écrit jusque-là. Relancez la discussion pour reprendre.";

    let mut recovered = Vec::with_capacity(triples.len());
    for (
        disc_id,
        partial,
        started_at_str,
        agent_type_str,
        model,
        checkpoint_id,
        trigger_message_id,
        dispatch_id,
    ) in triples
    {
        let content = format!("{}{}", partial.trim_end(), FOOTER);
        // Restore the checkpoint's provenance (KT-37). Legacy pre-089
        // checkpoints have NULL agent/model → the recovered bubble stays
        // anonymous, exactly as before.
        let recovered_agent = agent_type_str
            .as_deref()
            .map(parse_agent_type)
            .transpose()?;
        // Use the checkpoint's start time so the recovered message sits
        // BEFORE any later user message. Fall back to now() only if the
        // column is empty (shouldn't happen after migration 032, but
        // defensive since legacy rows might have partial_response set
        // without a start timestamp).
        let ts = started_at_str
            .as_deref()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);
        let msg = DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            model,
            lint_report: None,
            // KT-251 — reuse the id the checkpoint carried, so the salvaged
            // message keeps the identity it had while streaming. A pre-109
            // checkpoint has none: mint one rather than refuse to recover.
            id: checkpoint_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            role: MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content,
            agent_type: recovered_agent,
            timestamp: ts,
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: None,
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: trigger_message_id,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
        };
        let recovery_result = (|| -> Result<()> {
            let transaction = conn.unchecked_transaction()?;
            insert_message(&transaction, &disc_id, &msg)?;
            transaction.execute(
                "UPDATE messages
                 SET recovered_partial = 1, agent_dispatch_job_id = ?2
                 WHERE id = ?1",
                params![&msg.id, dispatch_id],
            )?;
            set_partial_response(&transaction, &disc_id, None, None)?;
            transaction.commit()?;
            Ok(())
        })();
        match recovery_result {
            Ok(()) => {
                recovered.push(disc_id);
            }
            Err(e) => {
                tracing::warn!("Failed to recover partial for disc {}: {}", disc_id, e);
            }
        }
    }
    Ok(recovered)
}

/// Check if a discussion currently has an in-flight partial response
/// checkpoint (i.e. an agent started answering but hasn't finished).
/// Used by the POST message handler to refuse duplicate sends while a
/// previous partial is still pending recovery.
pub fn has_pending_partial(conn: &Connection, disc_id: &str) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM discussions \
         WHERE id = ?1 AND partial_response IS NOT NULL",
        params![disc_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Return the checkpointed response currently attached to one discussion.
/// This is a read-only projection: recovery remains the only path that turns
/// the snapshot into a durable transcript message.
pub fn get_in_flight_agent_response(
    conn: &Connection,
    disc_id: &str,
    default_agent: &AgentType,
) -> Result<Option<InFlightAgentResponse>> {
    conn.query_row(
        "SELECT d.partial_response_message_id, d.partial_response,
                d.partial_response_started_at, d.partial_response_agent_type,
                d.partial_response_model, d.partial_response_trigger_message_id,
                d.partial_response_connection_id,
                j.id, j.trigger_message_id, j.agent_override_json, j.status,
                j.attempts, j.last_error, j.connection_id, j.progress_phase
           FROM discussions d
           LEFT JOIN agent_dispatch_jobs j ON j.id = d.partial_response_dispatch_id
          WHERE d.id = ?1 AND d.partial_response IS NOT NULL",
        [disc_id],
        |row| {
            let checkpoint_agent = row
                .get::<_, Option<String>>(3)?
                .as_deref()
                .map(parse_agent_type)
                .transpose()?;
            let dispatch_id = row.get::<_, Option<String>>(7)?;
            let dispatch = if let Some(id) = dispatch_id {
                let override_json = row.get::<_, Option<String>>(9)?;
                let agent_type = override_json
                    .as_deref()
                    .and_then(|value| serde_json::from_str(value).ok())
                    .or_else(|| checkpoint_agent.clone())
                    .unwrap_or_else(|| default_agent.clone());
                Some(ActiveAgentDispatch {
                    id,
                    trigger_message_id: row.get(8)?,
                    agent_type,
                    status: row.get(10)?,
                    attempts: Some(row.get::<_, i64>(11)?.max(0) as u32),
                    last_error: row.get(12)?,
                    connection_id: row.get::<_, Option<String>>(13)?.or(row.get(6)?),
                    progress_phase: row.get(14)?,
                })
            } else {
                None
            };
            let started_at = row
                .get::<_, Option<String>>(2)?
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .map(|value| value.with_timezone(&Utc));
            Ok(InFlightAgentResponse {
                message_id: row
                    .get::<_, Option<String>>(0)?
                    .unwrap_or_else(|| format!("partial:{disc_id}")),
                content: row.get(1)?,
                started_at,
                agent_type: checkpoint_agent,
                model: row.get(4)?,
                trigger_message_id: row.get(5)?,
                connection_id: row.get(6)?,
                dispatch,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

/// Column list shared by every `SELECT ... FROM discussions d` that maps rows
/// via [`map_discussion_row`]. Keep the order in sync with the indices read there.
const DISC_SELECT_COLS: &str =
    "d.id, d.project_id, d.title, d.agent, d.language, d.participants_json,
                d.created_at, d.updated_at, d.archived, d.skill_ids_json,
                d.message_count,
                d.profile_ids_json, d.directive_ids_json,
                d.workspace_mode, d.workspace_path, d.worktree_branch,
                d.summary_cache, d.summary_up_to_msg_idx, d.model_tier,
                d.pin_first_message,
                d.shared_id, d.shared_with_json, d.workflow_run_id,
                d.pinned,
                d.test_mode_restore_branch, d.test_mode_stash_ref,
                d.summary_strategy, d.introspection_call_count,
                d.source_agent, d.source_session_id, d.imported_at, d.diverged_at,
                d.model,
                (SELECT COUNT(*) FROM messages m
                   WHERE m.discussion_id = d.id AND m.role != 'System'
                     AND NOT (m.kind IS 'orchestration'
                              OR (m.kind IS NULL
                                  AND (m.id LIKE 'orch-%' OR m.id LIKE 'delivery-summary:%')))
                ) AS non_system_count,
                d.awaiting_agent,
                EXISTS(SELECT 1 FROM agent_dispatch_jobs j
                        WHERE j.discussion_id = d.id
                          AND j.status = 'Running'
                          AND j.agent_started_at IS NOT NULL) AS agent_running,
                d.connection_id";

/// Map one `discussions` row (selected via [`DISC_SELECT_COLS`]) into a
/// [`Discussion`] without its messages (those are loaded separately).
fn map_discussion_row(row: &rusqlite::Row) -> rusqlite::Result<Discussion> {
    let agent_str: String = row.get(3)?;
    let participants_str: String = row.get(5)?;
    let skill_ids_str: String = row.get::<_, String>(9).unwrap_or_else(|_| "[]".into());
    let profile_ids_str: String = row.get::<_, String>(11).unwrap_or_else(|_| "[]".into());
    let directive_ids_str: String = row.get::<_, String>(12).unwrap_or_else(|_| "[]".into());

    Ok(Discussion {
        // KT-545 — Index 36, trailing column appended to DISC_SELECT_COLS.
        connection_id: row.get::<_, Option<String>>(36).unwrap_or(None),
        id: row.get(0)?,
        project_id: row.get(1)?,
        title: row.get(2)?,
        agent: parse_agent_type(&agent_str)?,
        language: row.get(4)?,
        participants: serde_json::from_str(&participants_str).unwrap_or_default(),
        messages: vec![],
        message_count: row.get::<_, u32>(10).unwrap_or(0),
        // Index 33 — trailing computed col from DISC_SELECT_COLS (subquery
        // counting non-System messages), now after d.model at 32. Used by the
        // unread badge so tool breadcrumbs don't inflate the "à lire" counter.
        non_system_message_count: row.get::<_, u32>(33).unwrap_or(0),
        // Index 35 — `awaiting_agent` (34) stays set for the WHOLE run, so it
        // cannot tell "queued behind the concurrency cap" from "computing right
        // now". This one reads the durable provider-start boundary, which is
        // what the sidebar needs to show a spinner rather than an hourglass.
        agent_running: row.get::<_, i32>(35).unwrap_or(0) != 0,
        skill_ids: serde_json::from_str(&skill_ids_str).unwrap_or_default(),
        profile_ids: serde_json::from_str(&profile_ids_str).unwrap_or_default(),
        directive_ids: serde_json::from_str(&directive_ids_str).unwrap_or_default(),
        archived: row.get::<_, i32>(8).unwrap_or(0) != 0,
        pinned: row.get::<_, i32>(23).unwrap_or(0) != 0,
        workspace_mode: row.get::<_, String>(13).unwrap_or_else(|_| "Direct".into()),
        workspace_path: row.get::<_, Option<String>>(14).unwrap_or(None),
        worktree_branch: row.get::<_, Option<String>>(15).unwrap_or(None),
        tier: parse_model_tier(
            &row.get::<_, String>(18)
                .unwrap_or_else(|_| "default".into()),
        ),
        model: row.get::<_, Option<String>>(32).unwrap_or(None),
        pin_first_message: row.get::<_, i32>(19).unwrap_or(0) != 0,
        summary_cache: row.get::<_, Option<String>>(16).unwrap_or(None),
        summary_up_to_msg_idx: row.get::<_, Option<u32>>(17).unwrap_or(None),
        shared_id: row.get::<_, Option<String>>(20).unwrap_or(None),
        shared_with: serde_json::from_str(
            &row.get::<_, String>(21).unwrap_or_else(|_| "[]".into()),
        )
        .unwrap_or_default(),
        workflow_run_id: row.get::<_, Option<String>>(22).unwrap_or(None),
        awaiting_agent: row.get::<_, i32>(34).unwrap_or(0) != 0,
        test_mode_restore_branch: row.get::<_, Option<String>>(24).unwrap_or(None),
        test_mode_stash_ref: row.get::<_, Option<String>>(25).unwrap_or(None),
        summary_strategy: parse_summary_strategy(
            row.get::<_, String>(26)
                .unwrap_or_else(|_| "OnDemand".into())
                .as_str(),
        ),
        introspection_call_count: row.get::<_, u32>(27).unwrap_or(0),
        created_at: parse_dt(row.get::<_, String>(6)?),
        updated_at: parse_dt(row.get::<_, String>(7)?),
    })
}

pub fn list_discussions(conn: &Connection) -> Result<Vec<Discussion>> {
    list_discussions_paginated(conn, None, None)
}

/// Discussions spawned by a batch / workflow run (linked via `workflow_run_id`).
/// Ordered oldest-first so MCP callers see them in creation order. Messages
/// are not loaded (use `get_discussion` for a single disc's body).
pub fn list_discussions_by_run(conn: &Connection, run_id: &str) -> Result<Vec<Discussion>> {
    let sql = format!(
        "SELECT {} FROM discussions d WHERE d.workflow_run_id = ?1 ORDER BY d.created_at ASC",
        DISC_SELECT_COLS
    );
    let mut stmt = conn.prepare(&sql)?;
    let discussions: Vec<Discussion> = stmt
        .query_map(params![run_id], map_discussion_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(discussions)
}

/// The discussions a run produced anywhere in its tree: its own, and those of
/// the runs it started. A `BatchQuickPrompt` step inside a workflow opens its
/// discussions under a child batch run, so a direct lookup finds nothing for
/// the workflow that caused them.
pub fn list_discussions_by_run_tree(conn: &Connection, run_id: &str) -> Result<Vec<Discussion>> {
    let sql = format!(
        "WITH RECURSIVE tree(id) AS (
             SELECT ?1
             UNION SELECT r.id FROM workflow_runs r JOIN tree t ON r.parent_run_id = t.id
         )
         SELECT {} FROM discussions d
         WHERE d.workflow_run_id IN (SELECT id FROM tree)
         ORDER BY d.created_at ASC",
        DISC_SELECT_COLS
    );
    let mut stmt = conn.prepare(&sql)?;
    let discussions: Vec<Discussion> = stmt
        .query_map(params![run_id], map_discussion_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(discussions)
}

pub fn list_discussions_paginated(
    conn: &Connection,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Discussion>> {
    let sql = format!(
        "SELECT {} FROM discussions d ORDER BY d.updated_at DESC{}",
        DISC_SELECT_COLS,
        match (limit, offset) {
            (Some(l), Some(o)) => format!(" LIMIT {} OFFSET {}", l, o),
            (Some(l), None) => format!(" LIMIT {}", l),
            _ => String::new(),
        }
    );
    let mut stmt = conn.prepare(&sql)?;

    let discussions: Vec<Discussion> = stmt
        .query_map([], map_discussion_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // Don't load messages for the list view — messages are only loaded
    // for individual discussions via get_discussion(). With 200+ discussions
    // each having 50+ messages, loading all messages here is a performance bomb.
    // message_count is populated via SQL subquery for display purposes.

    Ok(discussions)
}

/// The discussions a bridge token may list: its project's, plus the launch's
/// own (a project-less discussion is private to its launches). Filtered in the
/// query so pages are full and in order.
pub fn list_discussions_for_bridge(
    conn: &Connection,
    project: Option<&str>,
    own: &[String],
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Discussion>> {
    let own_json = serde_json::to_string(own)?;
    let sql = format!(
        "SELECT {} FROM discussions d \
         WHERE (?1 IS NOT NULL AND d.project_id = ?1) \
            OR d.id IN (SELECT value FROM json_each(?2)) \
         ORDER BY d.updated_at DESC{}",
        DISC_SELECT_COLS,
        match (limit, offset) {
            (Some(l), Some(o)) => format!(" LIMIT {} OFFSET {}", l, o),
            (Some(l), None) => format!(" LIMIT {}", l),
            _ => String::new(),
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let discussions: Vec<Discussion> = stmt
        .query_map(rusqlite::params![project, own_json], map_discussion_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(discussions)
}

/// Like list_discussions but also loads all messages (used for export).
pub fn list_discussions_with_messages(conn: &Connection) -> Result<Vec<Discussion>> {
    let mut discussions = list_discussions(conn)?;

    let all_messages = list_all_messages(conn)?;
    for disc in &mut discussions {
        if let Some(msgs) = all_messages.get(&disc.id) {
            disc.messages = msgs.clone();
            disc.message_count = disc.messages.len() as u32;
            disc.non_system_message_count = disc
                .messages
                .iter()
                .filter(|m| m.counts_as_unread())
                .count() as u32;
        }
    }

    Ok(discussions)
}

/// The language the orchestrator speaks in a room: the discussion's own
/// `language`. A missing discussion reads English, the language every reader has.
pub fn room_lang(conn: &Connection, id: &str) -> crate::core::room_lang::RoomLang {
    conn.query_row(
        "SELECT language FROM discussions WHERE id = ?1",
        [id],
        |row| row.get::<_, String>(0),
    )
    .map(|code| crate::core::room_lang::RoomLang::from_code(&code))
    .unwrap_or_default()
}

pub fn get_discussion(conn: &Connection, id: &str) -> Result<Option<Discussion>> {
    let mut stmt = conn.prepare(
        "SELECT id, project_id, title, agent, language, participants_json,
                created_at, updated_at, archived, skill_ids_json, profile_ids_json, directive_ids_json,
                workspace_mode, workspace_path, worktree_branch,
                summary_cache, summary_up_to_msg_idx, model_tier, pin_first_message,
                shared_id, shared_with_json, workflow_run_id, pinned,
                test_mode_restore_branch, test_mode_stash_ref,
                summary_strategy, introspection_call_count,
                source_agent, source_session_id, imported_at, diverged_at,
                model, awaiting_agent, connection_id
         FROM discussions WHERE id = ?1"
    )?;

    let disc = stmt
        .query_row(params![id], |row| {
            let agent_str: String = row.get(3)?;
            let participants_str: String = row.get(5)?;
            let skill_ids_str: String = row.get::<_, String>(9).unwrap_or_else(|_| "[]".into());
            let profile_ids_str: String = row.get::<_, String>(10).unwrap_or_else(|_| "[]".into());
            let directive_ids_str: String =
                row.get::<_, String>(11).unwrap_or_else(|_| "[]".into());

            Ok(Discussion {
                id: row.get(0)?,
                project_id: row.get(1)?,
                title: row.get(2)?,
                agent: parse_agent_type(&agent_str)?,
                language: row.get(4)?,
                participants: serde_json::from_str(&participants_str).unwrap_or_default(),
                messages: vec![],
                message_count: 0,
                non_system_message_count: 0,
                skill_ids: serde_json::from_str(&skill_ids_str).unwrap_or_default(),
                profile_ids: serde_json::from_str(&profile_ids_str).unwrap_or_default(),
                directive_ids: serde_json::from_str(&directive_ids_str).unwrap_or_default(),
                archived: row.get::<_, i32>(8).unwrap_or(0) != 0,
                pinned: row.get::<_, i32>(22).unwrap_or(0) != 0,
                workspace_mode: row.get::<_, String>(12).unwrap_or_else(|_| "Direct".into()),
                workspace_path: row.get::<_, Option<String>>(13).unwrap_or(None),
                worktree_branch: row.get::<_, Option<String>>(14).unwrap_or(None),
                tier: parse_model_tier(
                    &row.get::<_, String>(17)
                        .unwrap_or_else(|_| "default".into()),
                ),
                model: row.get::<_, Option<String>>(31).unwrap_or(None),
                pin_first_message: row.get::<_, i32>(18).unwrap_or(0) != 0,
                summary_cache: row.get::<_, Option<String>>(15).unwrap_or(None),
                summary_up_to_msg_idx: row.get::<_, Option<u32>>(16).unwrap_or(None),
                shared_id: row.get::<_, Option<String>>(19).unwrap_or(None),
                shared_with: serde_json::from_str(
                    &row.get::<_, String>(20).unwrap_or_else(|_| "[]".into()),
                )
                .unwrap_or_default(),
                workflow_run_id: row.get::<_, Option<String>>(21).unwrap_or(None),
                awaiting_agent: row.get::<_, i32>(32).unwrap_or(0) != 0,
                agent_running: false,
                test_mode_restore_branch: row.get::<_, Option<String>>(23).unwrap_or(None),
                test_mode_stash_ref: row.get::<_, Option<String>>(24).unwrap_or(None),
                summary_strategy: parse_summary_strategy(
                    row.get::<_, String>(25)
                        .unwrap_or_else(|_| "OnDemand".into())
                        .as_str(),
                ),
                introspection_call_count: row.get::<_, u32>(26).unwrap_or(0),
                created_at: parse_dt(row.get::<_, String>(6)?),
                updated_at: parse_dt(row.get::<_, String>(7)?),
                connection_id: row.get::<_, Option<String>>(33).unwrap_or(None),
            })
        })
        .optional()?;

    if let Some(mut d) = disc {
        d.messages = list_messages(conn, &d.id)?;
        d.message_count = d.messages.len() as u32;
        d.non_system_message_count =
            d.messages.iter().filter(|m| m.counts_as_unread()).count() as u32;
        Ok(Some(d))
    } else {
        Ok(None)
    }
}

pub fn insert_discussion(conn: &Connection, disc: &Discussion) -> Result<()> {
    conn.execute(
        "INSERT INTO discussions (id, project_id, title, agent, language, participants_json, created_at, updated_at, archived, pinned, skill_ids_json, profile_ids_json, directive_ids_json, workspace_mode, workspace_path, worktree_branch, model_tier, pin_first_message, shared_id, shared_with_json, workflow_run_id, test_mode_restore_branch, test_mode_stash_ref, model, connection_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
        params![
            disc.id,
            disc.project_id,
            disc.title,
            format_agent_type(&disc.agent),
            disc.language,
            serde_json::to_string(&disc.participants)?,
            disc.created_at.to_rfc3339(),
            disc.updated_at.to_rfc3339(),
            disc.archived as i32,
            disc.pinned as i32,
            serde_json::to_string(&disc.skill_ids)?,
            serde_json::to_string(&disc.profile_ids)?,
            serde_json::to_string(&disc.directive_ids)?,
            disc.workspace_mode,
            disc.workspace_path,
            disc.worktree_branch,
            format_model_tier(&disc.tier),
            disc.pin_first_message as i32,
            disc.shared_id,
            serde_json::to_string(&disc.shared_with)?,
            disc.workflow_run_id,
            disc.test_mode_restore_branch,
            disc.test_mode_stash_ref,
            disc.model,
            disc.connection_id,
        ],
    )?;
    Ok(())
}

/// KT-2371 — how this side makes its copy of a discussion a contact shared:
/// in this side's agent language, titled in its interface language, and with no
/// agent of its own (a peer's message never starts one, KT-1242), so the
/// operator can always type in it.
#[derive(Debug, Clone)]
pub struct MirrorSettings {
    /// The language agents answer in here (`AppConfig::language`).
    pub language: String,
    /// The interface language (`AppConfig::ui_language`), for the title.
    pub ui_language: String,
    /// The name this side goes by with its contacts.
    pub own_pseudo: String,
}

impl Default for MirrorSettings {
    fn default() -> Self {
        Self {
            language: "en".into(),
            ui_language: "en".into(),
            own_pseudo: String::new(),
        }
    }
}

/// The longest title a copy takes from its sharer.
pub const MIRROR_TITLE_MAX_CHARS: usize = 120;

/// A character that changes how the text around it reads without showing
/// itself: a control, a bidi embedding, override or isolate, a zero-width
/// space or joiner, a direction mark.
pub fn is_spoofing_char(c: char) -> bool {
    c.is_control()
        || ('\u{200B}'..='\u{200F}').contains(&c)
        || ('\u{202A}'..='\u{202E}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

/// What a peer sent as a title or a name, fit to show: no control or
/// invisible direction character, no surrounding blanks, and capped.
pub fn peer_text(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .chars()
        .map(|c| if is_spoofing_char(c) { ' ' } else { c })
        .collect();
    let trimmed = clean.trim();
    match trimmed.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", trimmed[..cut].trim_end()),
        None => trimmed.to_owned(),
    }
}

impl MirrorSettings {
    pub fn of(config: &crate::models::AppConfig) -> Self {
        Self {
            language: config.language.clone(),
            ui_language: config.ui_language.clone(),
            // The name this side's invite code carries (`api::contacts::invite_pseudo`).
            own_pseudo: config
                .server
                .pseudo
                .clone()
                .unwrap_or_else(|| "anonymous".into()),
        }
    }

    /// The copy's title, in the interface language: the sharer's title and who
    /// shared it. `from_pseudo` is the sharer as this side stored it. A chat
    /// the sharer opened with this side reads from this side: « Chat — <sharer> »
    /// (KT-2371). It is known by its `chat-` shared id, since the sharer titles
    /// it with its own name for us (KT-2369); a 0.15.3 chat, by its title.
    pub fn title(&self, shared_id: &str, title: &str, from_pseudo: &str) -> String {
        let title = peer_text(title, MIRROR_TITLE_MAX_CHARS);
        let from_pseudo = peer_text(from_pseudo, MIRROR_TITLE_MAX_CHARS);
        let titled_for_us = !self.own_pseudo.is_empty()
            && CHAT_TITLE_PREFIXES
                .iter()
                .any(|prefix| title == format!("{prefix}{}", self.own_pseudo));
        if shared_id.starts_with("chat-") || titled_for_us {
            return chat_title(&self.ui_language, &from_pseudo);
        }
        match self.ui_language.as_str() {
            "fr" => format!("{title} (partagée par {from_pseudo})"),
            "es" => format!("{title} (compartida por {from_pseudo})"),
            "zh" => format!("{title}（由 {from_pseudo} 共享）"),
            _ => format!("{title} (shared by {from_pseudo})"),
        }
    }
}

/// The title the interface gives a chat opened with a contact: this prefix and
/// the contact's name (`DiscussionsPage` « Démarrer un chat »).
pub const CHAT_TITLE_PREFIX: &str = "Chat — ";

/// The chat title in each interface language (en, fr, es, zh).
const CHAT_TITLE_PREFIXES: &[&str] = &[
    CHAT_TITLE_PREFIX,
    "Conversation — ",
    "Conversación — ",
    "聊天 — ",
];

/// The title of a chat with `pseudo`, in the interface language.
pub fn chat_title(ui_language: &str, pseudo: &str) -> String {
    let prefix = match ui_language {
        "fr" => CHAT_TITLE_PREFIXES[1],
        "es" => CHAT_TITLE_PREFIXES[2],
        "zh" => CHAT_TITLE_PREFIXES[3],
        _ => CHAT_TITLE_PREFIX,
    };
    format!("{prefix}{pseudo}")
}

/// KT-2369 — the author of a message the host of a copy relayed, when this side
/// does not know it: the host's word, marked as relayed by `host`.
pub fn relayed_author(ui_language: &str, author: &str, host: &str) -> String {
    let author = match peer_text(author, crate::db::contacts::MAX_PSEUDO_CHARS) {
        author if author.is_empty() => "?".to_owned(),
        author => author,
    };
    match ui_language {
        "es" => format!("{author} (vía {host})"),
        "zh" => format!("{author}（经 {host} 转发）"),
        _ => format!("{author} (via {host})"),
    }
}

/// KT-2410 — only a chat created by the contact action carries this shared
/// id on both sides. A room title is editable and is never proof of a chat.
/// A chat Kronn 0.15.3 made has an ordinary shared id: the upgrade listed it
/// once in `legacy_contact_chats` (migration 328). One hosted here still has
/// no agent; a received copy never had that flag. One hosted here comes
/// first, still titled as a chat (in any interface language) first, then the
/// oldest: a room a contact shares later, whatever its id or title, never
/// takes the place of a chat.
pub fn existing_chat(conn: &Connection, contact_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM discussions
         WHERE archived = 0
           AND ((no_agent = 1 AND shared_id GLOB 'chat-*')
                OR (id IN (SELECT discussion_id FROM legacy_contact_chats)
                    AND (no_agent = 1 OR shared_host_contact_id IS NOT NULL)))
           AND (shared_host_contact_id IS NULL OR shared_host_contact_id = ?1)
           AND json_array_length(shared_with_json) = 1
           AND json_extract(shared_with_json, '$[0]') = ?1
         ORDER BY shared_host_contact_id IS NULL DESC,
                  (shared_host_contact_id IS NULL AND EXISTS (SELECT 1 FROM json_each(?2)
                      WHERE substr(title, 1, length(value)) = value)) DESC,
                  created_at, id
         LIMIT 1",
            params![contact_id, serde_json::to_string(CHAT_TITLE_PREFIXES)?],
            |row| row.get(0),
        )
        .optional()?)
}

/// KT-2371 — a chat with one contact, created already shared with it: the
/// discussion, its members and its pending share are written together, so a
/// refusal or a cancel leaves no discussion behind. `(id, shared_id)`.
pub fn create_shared_chat(
    conn: &Connection,
    title: &str,
    language: &str,
    contact_id: &str,
) -> Result<(String, String)> {
    let tx = conn.unchecked_transaction()?;
    let now = Utc::now();
    let id = uuid::Uuid::new_v4().to_string();
    let shared_id = format!("chat-{}", uuid::Uuid::new_v4());
    let disc = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: id.clone(),
        project_id: None,
        title: title.to_owned(),
        agent: AgentType::ClaudeCode,
        language: language.to_owned(),
        participants: vec![],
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
        summary_strategy: SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };
    insert_discussion(&tx, &disc)?;
    tx.execute(
        "UPDATE discussions SET no_agent = 1 WHERE id = ?1",
        params![id],
    )?;
    let members = [contact_id.to_owned()];
    update_discussion_sharing(&tx, &id, &shared_id, &members)?;
    update_share_pending(&tx, &id, &members, &[])?;
    tx.commit()?;
    Ok((id, shared_id))
}

/// Ensure a local mirror of a shared discussion exists, returning its LOCAL
/// disc id (existing or freshly created). Idempotent on `shared_id`. The title
/// names the sharer (`MirrorSettings::title`), the same on the WS-invite
/// creation path (`api::ws::handle_discussion_invite`) so both routes converge
/// on the same local representation.
///
/// Used by the cross-instance "join by code" flow: `claim-by-token` returns
/// `shared_id` + `title` in its HTTP response, so the joiner creates the
/// mirror directly here instead of waiting for the WS `DiscussionInvite` to
/// arrive (fragile under NAT / WS lag). A late WS invite then finds the disc
/// already present and is a no-op. Races with that invite are absorbed: if the
/// insert trips the UNIQUE `shared_id` index, we re-resolve the existing row.
pub fn ensure_mirror_by_shared_id(
    conn: &Connection,
    shared_id: &str,
    title: &str,
    from_pseudo: &str,
    settings: &MirrorSettings,
) -> Result<String> {
    if let Some(existing) = find_discussion_by_shared_id(conn, shared_id)? {
        return Ok(existing);
    }
    let now = Utc::now();
    let disc = Discussion {
        connection_id: None,
        awaiting_agent: false,
        agent_running: false,
        id: uuid::Uuid::new_v4().to_string(),
        project_id: None,
        title: settings.title(shared_id, title, from_pseudo),
        agent: AgentType::ClaudeCode,
        language: settings.language.clone(),
        participants: vec![],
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
        summary_strategy: SummaryStrategy::OnDemand,
        introspection_call_count: 0,
        shared_id: Some(shared_id.to_string()),
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    };
    // The copy is never seen with an agent of its own: the row and its
    // `no_agent` land together or not at all.
    conn.execute_batch("SAVEPOINT kronn_mirror_insert")?;
    let inserted = insert_discussion(conn, &disc).and_then(|()| {
        conn.execute(
            "UPDATE discussions SET no_agent = 1 WHERE id = ?1",
            params![disc.id],
        )?;
        Ok(())
    });
    match inserted {
        Ok(()) => {
            conn.execute_batch("RELEASE kronn_mirror_insert")?;
            Ok(disc.id)
        }
        Err(e) => {
            conn.execute_batch("ROLLBACK TO kronn_mirror_insert; RELEASE kronn_mirror_insert")?;
            // Lost a race with the WS invite (UNIQUE shared_id) — re-resolve.
            if let Some(existing) = find_discussion_by_shared_id(conn, shared_id)? {
                Ok(existing)
            } else {
                Err(e)
            }
        }
    }
}

/// Whether native dispatch is disabled by F9 or durable CLI-worker ownership.
/// Keep this effective mode outside the big `Discussion` struct so every
/// routing site observes the current persisted assignment, not a stale flag.
pub fn disc_is_no_agent(conn: &Connection, disc_id: &str) -> Result<bool> {
    Ok(get_disc_no_agent(conn, disc_id)?.unwrap_or(false))
}

/// Read the effective native-agent mode, preserving "not found" for API callers.
/// A CLI-owned execution room also forbids native dispatch, independently of
/// its historical UI flag or the worker's transient presence. This is derived
/// from ownership, not a backfill that would outlive an explicit reassignment.
pub fn get_disc_no_agent(conn: &Connection, disc_id: &str) -> Result<Option<bool>> {
    let value = conn
        .query_row(
            "SELECT no_agent FROM discussions WHERE id = ?1",
            params![disc_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    value
        .map(|disabled| {
            Ok(disabled != 0
                || super::execution_activity::discussion_has_cli_worker(conn, disc_id)?)
        })
        .transpose()
}

/// Set/clear the F9 human-only flag on a disc. Disabling is one transaction
/// with retiring every queued native response, so a dispatcher cannot claim a
/// stale obligation after the UI has confirmed the mode. Returns true if the
/// discussion existed.
pub fn set_disc_no_agent(conn: &Connection, disc_id: &str, no_agent: bool) -> Result<bool> {
    let transaction = conn.unchecked_transaction()?;
    let changed = set_disc_no_agent_within_tx(&transaction, disc_id, no_agent)?;
    transaction.commit()?;
    Ok(changed)
}

pub fn set_disc_no_agent_within_tx(
    transaction: &rusqlite::Transaction<'_>,
    disc_id: &str,
    no_agent: bool,
) -> Result<bool> {
    if !no_agent && super::execution_activity::discussion_has_cli_worker(transaction, disc_id)? {
        anyhow::bail!("this room is owned by a CLI worker; reassign the execution before enabling a native agent");
    }
    let affected = transaction.execute(
        "UPDATE discussions SET no_agent = ?2, updated_at = ?3 WHERE id = ?1",
        params![disc_id, no_agent as i32, Utc::now().to_rfc3339()],
    )?;
    if affected > 0 && no_agent {
        super::agent_dispatch::cancel_pending_for_discussion(transaction, disc_id)?;
        if !super::agent_dispatch::has_active_for_discussion(transaction, disc_id)? {
            set_awaiting_agent(transaction, disc_id, false)?;
        }
    }
    Ok(affected > 0)
}

pub fn get_disc_agent_handoffs_disabled(conn: &Connection, disc_id: &str) -> Result<Option<bool>> {
    Ok(get_disc_agent_handoff_policy(conn, disc_id)?.map(|policy| policy.0))
}

pub fn get_disc_agent_handoff_policy(
    conn: &Connection,
    disc_id: &str,
) -> Result<Option<(bool, bool)>> {
    let value = conn
        .query_row(
            "SELECT agent_handoffs_disabled, agent_handoffs_unlimited
             FROM discussions WHERE id = ?1",
            params![disc_id],
            |row| Ok((row.get::<_, i64>(0)? != 0, row.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    Ok(value)
}

pub fn get_execution_variable_retention_days(
    conn: &Connection,
    disc_id: &str,
) -> Result<Option<Option<u32>>> {
    Ok(conn
        .query_row(
            "SELECT execution_variable_retention_days FROM discussions WHERE id = ?1",
            params![disc_id],
            |row| row.get::<_, Option<u32>>(0),
        )
        .optional()?)
}

pub fn set_disc_agent_handoffs_disabled(
    conn: &Connection,
    disc_id: &str,
    disabled: bool,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions
         SET agent_handoffs_disabled = ?2, updated_at = ?3
         WHERE id = ?1",
        params![disc_id, disabled as i32, Utc::now().to_rfc3339()],
    )?;
    Ok(affected > 0)
}

pub fn set_disc_agent_handoff_policy(
    conn: &Connection,
    disc_id: &str,
    disabled: Option<bool>,
    unlimited: Option<bool>,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions
         SET agent_handoffs_disabled = COALESCE(?2, agent_handoffs_disabled),
             agent_handoffs_unlimited = COALESCE(?3, agent_handoffs_unlimited),
             updated_at = ?4
         WHERE id = ?1",
        params![
            disc_id,
            disabled.map(i32::from),
            unlimited.map(i32::from),
            Utc::now().to_rfc3339()
        ],
    )?;
    Ok(affected > 0)
}

pub fn delete_discussion(conn: &Connection, id: &str) -> Result<bool> {
    // KT-1492: what the room's trust level approved is taken back in the same
    // transaction (the trigger drops its setting on every path that deletes it).
    let affected =
        crate::core::uplink::delete_and_withdraw(conn, "Kronn (the room was deleted)", |conn| {
            Ok(conn.execute("DELETE FROM discussions WHERE id = ?1", params![id])?)
        })?;
    Ok(affected > 0)
}

pub fn update_discussion(
    conn: &Connection,
    id: &str,
    title: Option<&str>,
    archived: Option<bool>,
    pinned: Option<bool>,
    project_id: Option<Option<&str>>,
) -> Result<bool> {
    update_discussion_fields(
        conn, id, title, archived, pinned, None, None, None, project_id,
    )
}

pub fn update_discussion_skill_ids(
    conn: &Connection,
    id: &str,
    skill_ids: &[String],
) -> Result<bool> {
    update_discussion_fields(
        conn,
        id,
        None,
        None,
        None,
        Some(skill_ids),
        None,
        None,
        None,
    )
}

pub fn update_discussion_profile_ids(
    conn: &Connection,
    id: &str,
    profile_ids: &[String],
) -> Result<bool> {
    update_discussion_fields(
        conn,
        id,
        None,
        None,
        None,
        None,
        Some(profile_ids),
        None,
        None,
    )
}

/// Primary target lookup without loading a potentially long message history.
pub fn get_discussion_agent(conn: &Connection, id: &str) -> Result<Option<AgentType>> {
    Ok(conn
        .query_row("SELECT agent FROM discussions WHERE id = ?1", [id], |row| {
            row.get::<_, String>(0)
        })
        .optional()?
        .map(|agent| parse_agent_type(&agent))
        .transpose()?)
}

pub fn update_discussion_tier(conn: &Connection, id: &str, tier: &ModelTier) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions
         SET model = CASE WHEN model_tier IS NOT ?1 THEN NULL ELSE model END,
             model_tier = ?1, updated_at = ?2 WHERE id = ?3",
        params![format_model_tier(tier), Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

/// Keep a durable task child room aligned with a reassigned worker.
///
/// The dispatch job stores only the provider. Runtime model/profile resolution
/// comes from the discussion, so updating only `task_executions.worker_*`
/// silently launches the previous model after reassignment. Update the room in
/// the same orchestration transaction and invalidate its provider-specific
/// summary cache.
pub fn update_task_worker_assignment(
    conn: &Connection,
    id: &str,
    agent: &AgentType,
    tier: &ModelTier,
    model: Option<&str>,
    profile_id: Option<&str>,
) -> Result<bool> {
    let participants = serde_json::to_string(&[agent])?;
    let profiles = serde_json::to_string(&profile_id.into_iter().collect::<Vec<_>>())?;
    let affected = conn.execute(
        "UPDATE discussions
            SET agent = ?2, participants_json = ?3, model_tier = ?4, model = ?5,
                profile_ids_json = ?6, summary_cache = NULL,
                summary_up_to_msg_idx = NULL, pending_agent_handoff_from = NULL,
                pin_first_message = 1,
                updated_at = ?7
          WHERE id = ?1",
        params![
            id,
            format_agent_type(agent),
            participants,
            format_model_tier(tier),
            model,
            profiles,
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(affected > 0)
}

pub fn update_discussion_agent(conn: &Connection, id: &str, agent: &AgentType) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let current = tx
        .query_row(
            "SELECT agent, pending_agent_handoff_from FROM discussions WHERE id = ?1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let Some((current_agent, pending_from)) = current else {
        return Ok(false);
    };

    let next_agent = format_agent_type(agent);
    let next_pending = if current_agent == next_agent {
        pending_from
    } else if pending_from.as_deref() == Some(next_agent.as_str()) {
        None
    } else {
        pending_from.or(Some(current_agent))
    };

    tx.execute(
        "UPDATE discussions
         SET model = CASE WHEN agent IS NOT ?1 THEN NULL ELSE model END,
             agent = ?1, pending_agent_handoff_from = ?2, updated_at = ?3
         WHERE id = ?4",
        params![next_agent, next_pending, Utc::now().to_rfc3339(), id],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Cheap read of just the sticky connection column, for dispatch resolution
/// paths that don't need the full `Discussion` (KT-545).
pub fn get_discussion_connection_id(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT connection_id FROM discussions WHERE id = ?1",
            [id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Set or clear the discussion's sticky named-connection target (KT-545).
/// `None` clears it — used when switching to a non-`Custom`/connectionless
/// agent so a stale connection id never lingers under a different agent.
pub fn update_discussion_connection(
    conn: &Connection,
    id: &str,
    connection_id: Option<&str>,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions
         SET model = CASE WHEN connection_id IS NOT ?1 THEN NULL ELSE model END,
             connection_id = ?1, updated_at = ?2 WHERE id = ?3",
        params![connection_id, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

/// Set or clear the exact model pinned to this discussion (KT-1993). `None`
/// clears it, so the tier applies again.
pub fn update_discussion_model(conn: &Connection, id: &str, model: Option<&str>) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions SET model = ?1, updated_at = ?2 WHERE id = ?3",
        params![model, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

fn content_with_agent_handoff(content: &str, from: &str, to: &str) -> String {
    format!(
        "<!-- KRONN_AGENT_HANDOFF: {from} -> {to}. Continue from the existing \
         conversation context; do not introduce yourself or summarize unless asked. -->\n{content}"
    )
}

/// Insert the first user message after an agent switch and consume the pending
/// handoff in the same transaction. The marker stays in the durable raw
/// message for local and MCP agents, while the frontend hides it from humans.
#[derive(Debug, Clone)]
pub enum InsertUserMessageOutcome {
    Inserted {
        message: Box<DiscussionMessage>,
        sort_order: i64,
        dispatch_job: Option<Box<super::agent_dispatch::AgentDispatchJob>>,
    },
    Duplicate {
        sort_order: i64,
    },
    PartialPending,
    MessageIdConflict,
}

// Compare the durable projection. A retry of a turn that consumed a handoff
// contains the user's text without the server-generated handoff marker.
fn existing_user_turn(
    conn: &Connection,
    room: &str,
    msg: &DiscussionMessage,
) -> Result<Option<InsertUserMessageOutcome>> {
    let existing = conn.query_row(
        "SELECT channel, content, reply_to_message_id, sort_order, discussion_id = ?2 AND role = 'User'
         FROM messages WHERE id = ?1",
        params![msg.id, room],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, bool>(4)?,
            ))
        },
    ).optional()?;
    let Some((channel, saved, reply, sort_order, same_owner)) = existing else {
        return Ok(None);
    };
    if !same_owner {
        anyhow::bail!("message id already belongs to another message");
    }
    let text = crate::db::assistant_conversations::mask_for_discussion(conn, room, &msg.content)?;
    let handoff_matches = channel == "main"
        && saved
            .strip_prefix("<!-- KRONN_AGENT_HANDOFF: ")
            .and_then(|tail| tail.split_once(". Continue from the existing conversation context;"))
            .and_then(|(names, _)| names.split_once(" -> "))
            .is_some_and(|(from, to)| saved == content_with_agent_handoff(&text, from, to));
    Ok(Some(
        if channel == format_message_channel(msg.channel)
            && reply == msg.reply_to_message_id
            && (saved == text || handoff_matches)
        {
            InsertUserMessageOutcome::Duplicate { sort_order }
        } else {
            InsertUserMessageOutcome::MessageIdConflict
        },
    ))
}

pub fn insert_user_message_with_agent_handoff(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
) -> Result<InsertUserMessageOutcome> {
    let targets = msg
        .target_agent
        .iter()
        .cloned()
        .map(MessageTarget::agent)
        .collect::<Vec<_>>();
    insert_user_message_with_agent_handoff_inner(
        conn,
        discussion_id,
        msg,
        &targets,
        &[],
        false,
        FirstDispatch::Claim(None),
    )
}

#[derive(Debug)]
pub struct UserDispatchSpec<'a> {
    pub job_id: &'a str,
    pub agent_override: Option<&'a AgentType>,
    /// KT-318 — an explicit attempt-scoped dedupe key
    /// (`orch-dispatch:{exec}:{attempt}`) so a re-dispatch of the same execution
    /// attempt is idempotent. `None` keeps the historical caller-scoped
    /// `peer:{msg}` scheme, so every non-orchestration caller stays unchanged.
    pub dedupe_key: Option<&'a str>,
    /// KT-2512 — the connection this dispatch runs on, from the target that
    /// produced it. A peer dispatch that carries none matches its turn's
    /// targets in order instead (KT-2515).
    pub connection_id: Option<&'a str>,
}

/// Same acceptance transaction as [`insert_user_message_with_agent_handoff`],
/// plus a durable agent-dispatch obligation. The message, sequence number,
/// handoff consumption, awaiting marker and Pending job commit together: a
/// process crash can therefore never leave an accepted user turn unowned.
pub fn insert_user_message_with_dispatch(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    dispatch_job_id: &str,
    agent_override: Option<&AgentType>,
) -> Result<InsertUserMessageOutcome> {
    let targets = msg
        .target_agent
        .iter()
        .cloned()
        .map(MessageTarget::agent)
        .collect::<Vec<_>>();
    let dispatches = [UserDispatchSpec {
        job_id: dispatch_job_id,
        agent_override,
        dedupe_key: None,
        connection_id: None,
    }];
    insert_user_message_with_agent_handoff_inner(
        conn,
        discussion_id,
        msg,
        &targets,
        &dispatches,
        false,
        FirstDispatch::Claim(None),
    )
}

/// Accept one human turn with every explicit target and every native dispatch
/// obligation in one transaction. The first job is claimed for the caller's
/// SSE stream; later jobs remain Pending and are drained sequentially.
pub fn insert_user_message_with_dispatches(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    native_fallback_candidate: bool,
) -> Result<InsertUserMessageOutcome> {
    insert_user_message_with_agent_handoff_inner(
        conn,
        discussion_id,
        msg,
        targets,
        dispatches,
        native_fallback_candidate,
        FirstDispatch::Claim(None),
    )
}

/// Same atomic acceptance contract as [`insert_user_message_with_dispatches`],
/// but leave every dispatch Pending for the scheduler. This is the durable
/// follow-up path: accepting a second human turn while the first is running
/// must never start a concurrent responder for the same discussion.
pub fn insert_user_message_with_pending_dispatches(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    native_fallback_candidate: bool,
) -> Result<InsertUserMessageOutcome> {
    insert_user_message_with_agent_handoff_inner(
        conn,
        discussion_id,
        msg,
        targets,
        dispatches,
        native_fallback_candidate,
        FirstDispatch::Pending,
    )
}

/// KT-580 — rewrite a note in place.
///
/// Deliberately NOT `revise_message_with_dispatch`. That path is built for a
/// conversational turn: it refuses anything but the last User message, archives
/// the replies that followed, and creates a dispatch job so the agent answers
/// again. A note has no replies, wakes nobody, and is worth correcting exactly
/// where it sits — often a hundred messages back. Applying the turn rules to it
/// would make every note but the newest uneditable.
///
/// What IS reused is the revision trail: the same `message_revision_events`
/// row, so an edited note can say it was edited and when, and the previous
/// content stays recoverable. The note's own `timestamp` is left alone — it is
/// when the note was written, and an edit does not change that.
pub fn revise_note_message(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    content: &str,
) -> Result<String> {
    let masked =
        crate::db::assistant_conversations::mask_for_discussion(conn, discussion_id, content)?;
    let content = masked.as_str();
    // The note and its audit trail are one write. A failed audit must not
    // leave changed content behind, nor consume the discussion sequence.
    let transaction = conn.unchecked_transaction()?;
    let conn = &transaction;
    let (previous, channel): (String, String) = conn
        .query_row(
            "SELECT content, channel FROM messages WHERE id = ?1 AND discussion_id = ?2",
            params![message_id, discussion_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("note not found"))?;
    if channel != "note" {
        anyhow::bail!("revise_note_message only rewrites notes");
    }

    let revision = Utc::now().to_rfc3339();
    let event_sort_order: i64 = conn.query_row(
        "UPDATE discussions
         SET next_message_seq = next_message_seq + 1
         WHERE id = ?1
         RETURNING next_message_seq - 1",
        [discussion_id],
        |row| row.get(0),
    )?;
    conn.execute(
        "UPDATE messages SET content = ?1 WHERE id = ?2 AND discussion_id = ?3",
        params![content, message_id, discussion_id],
    )?;
    conn.execute(
        "INSERT INTO message_revision_events (
             id, discussion_id, target_message_id, previous_content_hash,
             expected_revision, revision, content, target_agent_json,
             idempotency_key, sort_order, dispatch_job_id, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9, NULL, ?6)",
        params![
            uuid::Uuid::new_v4().to_string(),
            discussion_id,
            message_id,
            content_hash(&previous),
            // A note carries no CAS token: nothing else writes it, and there is
            // no reply projection to invalidate.
            revision,
            revision,
            content,
            uuid::Uuid::new_v4().to_string(),
            event_sort_order,
        ],
    )?;
    transaction.commit()?;
    Ok(revision)
}

/// Persist a human-authored out-of-context note without consuming an agent
/// handoff, creating a dispatch job or touching `awaiting_agent`.
pub fn insert_note_message(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
) -> Result<InsertUserMessageOutcome> {
    if !matches!(msg.channel, crate::models::MessageChannel::Note) {
        anyhow::bail!("insert_note_message requires channel=note");
    }
    let transaction = conn.unchecked_transaction()?;
    if let Some(result) = existing_user_turn(&transaction, discussion_id, msg)? {
        return Ok(result);
    }

    let sort_order = insert_message(&transaction, discussion_id, msg)?;
    transaction.commit()?;
    Ok(InsertUserMessageOutcome::Inserted {
        message: Box::new(msg.clone()),
        sort_order,
        dispatch_job: None,
    })
}

/// Persist any live turn (including a joined MCP peer's Agent reply) together
/// with the native principal's durable response obligation.
pub fn insert_message_with_dispatch(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    dispatch_job_id: &str,
) -> Result<i64> {
    let transaction = conn.unchecked_transaction()?;
    let sort_order = insert_message(&transaction, discussion_id, msg)?;
    let empty_chain = Vec::new();
    super::agent_dispatch::enqueue(
        &transaction,
        super::agent_dispatch::NewAgentDispatchJob {
            id: dispatch_job_id,
            discussion_id,
            trigger_message_id: &msg.id,
            trigger_sort_order: sort_order,
            dedupe_key: &format!("message:{}", msg.id),
            agent_override: None,
            chain_prompt_ids: &empty_chain,
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )?;
    set_awaiting_agent(&transaction, discussion_id, true)?;
    transaction.commit()?;
    Ok(sort_order)
}

/// Persist a live peer append together with a durable dispatch obligation for
/// an EXPLICITLY MENTIONED agent (`@agent` structured `target_agent`). Unlike
/// [`insert_message_with_dispatch`], the job carries an `agent_override` so the
/// mentioned agent answers even while the native principal is live — the fix
/// for a joined peer's `@ollama` being dropped. The `mention:{msg}:{target}`
/// dedupe key makes a re-posted mention idempotent and keeps exactly one job
/// per (message, target).
pub fn insert_message_with_targeted_dispatch(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    dispatch_job_id: &str,
    target_agent: &AgentType,
) -> Result<i64> {
    let transaction = conn.unchecked_transaction()?;
    // KT-58 — stamp the target on the row here rather than trusting callers to
    // pass it twice: the stored value then cannot disagree with the dispatch
    // job enqueued in this same transaction.
    let stored = DiscussionMessage {
        target_agent: Some(target_agent.clone()),
        reply_to_message_id: None,
        ..msg.clone()
    };
    let sort_order = insert_message(&transaction, discussion_id, &stored)?;
    let empty_chain = Vec::new();
    super::agent_dispatch::enqueue(
        &transaction,
        super::agent_dispatch::NewAgentDispatchJob {
            id: dispatch_job_id,
            discussion_id,
            trigger_message_id: &msg.id,
            trigger_sort_order: sort_order,
            dedupe_key: &format!("mention:{}:{:?}", msg.id, target_agent),
            agent_override: Some(target_agent),
            chain_prompt_ids: &empty_chain,
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )?;
    set_awaiting_agent(&transaction, discussion_id, true)?;
    transaction.commit()?;
    Ok(sort_order)
}

/// Persist one live peer turn with its typed responder identities and every
/// native response obligation in the same transaction. CLI targets create no
/// local job but remain durable in `message_targets`, so only the exact joined
/// session receives the User/Agent turn on its next wait.
pub fn insert_message_with_targets_and_dispatches(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
) -> Result<i64> {
    insert_message_with_targets_dispatches_and_cli_author(
        conn,
        discussion_id,
        msg,
        targets,
        dispatches,
        None,
    )
}

/// Persist a live CLI-authored peer turn atomically with its exact local
/// session provenance. The provider-level `messages.agent_type` is not enough
/// when two Codex (or ClaudeCode) CLIs are joined to the same room.
pub fn insert_cli_message_with_targets_and_dispatches(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    author_cli_session_id: i64,
) -> Result<i64> {
    insert_message_with_targets_dispatches_and_cli_author(
        conn,
        discussion_id,
        msg,
        targets,
        dispatches,
        Some(author_cli_session_id),
    )
}

/// KT-318 — transactional core of a live peer/agent turn, composable inside a
/// larger provisioning commit. Performs message → optional CLI-author → typed
/// targets → the UNIQUE native enqueue per dispatch spec → `awaiting_agent`,
/// and RETURNS the enqueued jobs (index-aligned with `dispatches`) so a caller
/// can bind their exact ids to a `TaskExecution`. It opens NO transaction and
/// commits nothing: the standalone wrappers own the BEGIN/COMMIT and discard
/// the returned jobs, so every existing caller stays behaviourally unchanged.
pub fn insert_message_with_targets_and_dispatches_within_tx(
    tx: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    author_cli_session_id: Option<i64>,
) -> Result<(i64, Vec<super::agent_dispatch::AgentDispatchJob>)> {
    let sort_order = insert_message_by(tx, discussion_id, msg, author_cli_session_id)?;
    // An empty typed list may still carry a legacy `target_agent`
    // compatibility projection on the freshly inserted message. Replacing it
    // with an empty list would erase that projection. With typed targets, the
    // plural table remains authoritative and updates the projection normally.
    if !targets.is_empty() {
        replace_message_targets(tx, &msg.id, targets)?;
    }
    let mut jobs = Vec::with_capacity(dispatches.len());
    if !dispatches.is_empty() {
        let empty_chain = Vec::new();
        let connections = dispatch_connections(targets, dispatches);
        for (dispatch, matched) in dispatches.iter().zip(connections) {
            let connection_id = dispatch.connection_id.or(matched);
            // An explicit orchestration key wins; otherwise the caller-scoped
            // `peer:` key, which names the connection too (KT-2515).
            let dedupe_key = match dispatch.dedupe_key {
                Some(explicit) => explicit.to_string(),
                None => dispatch_dedupe_key(
                    &format!("peer:{}", msg.id),
                    dispatch.agent_override,
                    connection_id,
                ),
            };
            // KT-1539 — a burst of live appends wakes the room's agent once:
            // a wake-up already waiting for this responder absorbs this one.
            let job = super::agent_dispatch::enqueue_coalescing_peer_wake(
                tx,
                super::agent_dispatch::NewAgentDispatchJob {
                    id: dispatch.job_id,
                    discussion_id,
                    trigger_message_id: &msg.id,
                    trigger_sort_order: sort_order,
                    dedupe_key: &dedupe_key,
                    agent_override: dispatch.agent_override,
                    chain_prompt_ids: &empty_chain,
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
                connection_id,
            )?;
            jobs.push(job);
        }
        set_awaiting_agent(tx, discussion_id, true)?;
    }
    Ok((sort_order, jobs))
}

/// The connection of each peer dispatch, read from the turn's typed targets.
/// Targets are claimed in order, so two `Custom` targets of one turn keep their
/// own. A dispatch that carries its connection uses that one instead.
fn dispatch_connections<'t>(
    targets: &'t [MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
) -> Vec<Option<&'t str>> {
    let mut claimed = vec![false; targets.len()];
    dispatches
        .iter()
        .map(|dispatch| {
            let position = (0..targets.len()).find(|&index| {
                let target = &targets[index];
                !claimed[index]
                    && match dispatch.agent_override {
                        Some(agent) => {
                            target.kind == MessageTargetKind::Agent && &target.agent_type == agent
                        }
                        None => target.kind == MessageTargetKind::DiscussionAgent,
                    }
            })?;
            claimed[position] = true;
            targets[position].connection_id.as_deref()
        })
        .collect()
}

/// KT-2512 — a human turn's dispatch runs on the connection it carries, never
/// on one matched from the turn's targets. Returns its dedupe key and that
/// connection.
fn human_turn_dispatch<'d>(
    prefix: &str,
    dispatch: &UserDispatchSpec<'d>,
) -> (String, Option<&'d str>) {
    let key = dispatch_dedupe_key(prefix, dispatch.agent_override, dispatch.connection_id);
    (key, dispatch.connection_id)
}

/// `{prefix}[:{agent}[:{connection}]]`: two connection agents of one turn keep
/// a job each.
fn dispatch_dedupe_key(
    prefix: &str,
    agent: Option<&AgentType>,
    connection: Option<&str>,
) -> String {
    match (agent, connection) {
        (None, _) => prefix.to_string(),
        (Some(agent), None) => format!("{prefix}:{}", format_agent_type(agent)),
        (Some(agent), Some(connection)) => {
            format!("{prefix}:{}:{connection}", format_agent_type(agent))
        }
    }
}

fn insert_message_with_targets_dispatches_and_cli_author(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    author_cli_session_id: Option<i64>,
) -> Result<i64> {
    let tx = conn.unchecked_transaction()?;
    let (sort_order, _jobs) = insert_message_with_targets_and_dispatches_within_tx(
        &tx,
        discussion_id,
        msg,
        targets,
        dispatches,
        author_cli_session_id,
    )?;
    tx.commit()?;
    Ok(sort_order)
}

pub const MAX_LOCAL_AGENT_HANDOFFS_PER_TURN: u32 = 8;
pub const MAX_AGENT_HANDOFF_DEPTH: u32 = 2;

#[derive(Debug)]
pub struct NativeAgentMessageOutcome {
    pub sort_order: i64,
    pub dispatched_agents: Vec<AgentType>,
}

fn agent_handoff_root(
    conn: &Connection,
    discussion_id: &str,
    reply_to_message_id: Option<&str>,
) -> Result<Option<(String, u32)>> {
    let Some(mut current_id) = reply_to_message_id.map(str::to_owned) else {
        return Ok(None);
    };
    let mut depth = 1;
    for _ in 0..16 {
        let parent = conn
            .query_row(
                "SELECT role, reply_to_message_id
                 FROM messages
                 WHERE discussion_id = ?1 AND id = ?2",
                params![discussion_id, current_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        let Some((role, reply_to)) = parent else {
            return Ok(None);
        };
        match role.as_str() {
            "User" => return Ok(Some((current_id, depth))),
            "Agent" if depth < MAX_AGENT_HANDOFF_DEPTH => {
                let Some(parent_id) = reply_to else {
                    return Ok(None);
                };
                current_id = parent_id;
                depth += 1;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn agent_handoff_counts_for_root(
    conn: &Connection,
    discussion_id: &str,
    root_user_id: &str,
) -> Result<(u32, u32)> {
    let prefix = format!("agent-handoff:{root_user_id}:%");
    let mut statement = conn.prepare(
        "SELECT agent_override_json
         FROM agent_dispatch_jobs
         WHERE discussion_id = ?1 AND dedupe_key LIKE ?2",
    )?;
    let existing = statement
        .query_map(params![discussion_id, prefix], |row| {
            row.get::<_, Option<String>>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut local_count = 0;
    let mut paid_count = 0;
    for agent_json in existing.into_iter().flatten() {
        if let Ok(agent) = serde_json::from_str::<AgentType>(&agent_json) {
            if agent == AgentType::Ollama {
                local_count += 1;
            } else {
                paid_count += 1;
            }
        }
    }
    Ok((local_count, paid_count))
}

/// Native agents already scheduled on the root turn.
///
/// This includes the user's typed targets and agents admitted by earlier
/// handoffs. A later reply may mention one of these aliases conversationally,
/// but that agent already owns a dispatch for the same root user message and
/// must not be launched a second time.
pub fn native_agents_scheduled_for_root_turn(
    conn: &Connection,
    discussion_id: &str,
    reply_to_message_id: Option<&str>,
) -> Result<Vec<AgentType>> {
    let Some((root_user_id, _)) = agent_handoff_root(conn, discussion_id, reply_to_message_id)?
    else {
        return Ok(Vec::new());
    };
    let mut agents = Vec::new();
    for target in list_message_targets(conn, &root_user_id)? {
        if matches!(
            target.kind,
            MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent
        ) && !agents.contains(&target.agent_type)
        {
            agents.push(target.agent_type);
        }
    }
    let prefix = format!("agent-handoff:{root_user_id}:%");
    let mut statement = conn.prepare(
        "SELECT agent_override_json
         FROM agent_dispatch_jobs
         WHERE discussion_id = ?1 AND dedupe_key LIKE ?2",
    )?;
    let handoff_agents = statement
        .query_map(params![discussion_id, prefix], |row| {
            row.get::<_, Option<String>>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for agent_json in handoff_agents.into_iter().flatten() {
        if let Ok(agent) = serde_json::from_str::<AgentType>(&agent_json) {
            if !agents.contains(&agent) {
                agents.push(agent);
            }
        }
    }
    Ok(agents)
}

pub fn agent_handoff_paid_count_for_reply(
    conn: &Connection,
    discussion_id: &str,
    reply_to_message_id: Option<&str>,
) -> Result<u32> {
    let Some((root_user_id, _)) = agent_handoff_root(conn, discussion_id, reply_to_message_id)?
    else {
        return Ok(0);
    };
    Ok(agent_handoff_counts_for_root(conn, discussion_id, &root_user_id)?.1)
}

/// Persist a native reply and its bounded explicit agent delegations as one
/// unit. Every paid/unknown dispatch is charged against the originating user
/// turn; Ollama has a larger but still finite local ceiling.
#[allow(clippy::too_many_arguments)]
pub fn insert_native_agent_message_with_handoffs(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    child_run_was_success: bool,
    dispatch_job_id: Option<&str>,
    source_agent: &AgentType,
    candidate_agents: &[AgentType],
    globally_enabled: bool,
    paid_limit: Option<u32>,
) -> Result<NativeAgentMessageOutcome> {
    insert_native_agent_message_with_checkpoint(
        conn,
        discussion_id,
        msg,
        child_run_was_success,
        dispatch_job_id,
        source_agent,
        candidate_agents,
        globally_enabled,
        paid_limit,
        None,
    )
}

/// The completed conversation frontier and the native response are one
/// durable unit. A failed insert/checkpoint cannot certify a missing response.
#[allow(clippy::too_many_arguments)]
pub fn insert_native_agent_message_with_checkpoint(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    child_run_was_success: bool,
    dispatch_job_id: Option<&str>,
    source_agent: &AgentType,
    candidate_agents: &[AgentType],
    globally_enabled: bool,
    paid_limit: Option<u32>,
    checkpoint: Option<&super::acp_runtime_sessions::TurnCompletion>,
) -> Result<NativeAgentMessageOutcome> {
    insert_native_agent_message_with_audit_documents(
        conn,
        discussion_id,
        msg,
        child_run_was_success,
        dispatch_job_id,
        source_agent,
        candidate_agents,
        globally_enabled,
        paid_limit,
        checkpoint,
        None,
    )
}

/// A validation reply certifies the exact post-agent documents in the SAME
/// transaction as its terminal message and conversation checkpoint.
#[allow(clippy::too_many_arguments)]
pub fn insert_native_agent_message_with_audit_documents(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    child_run_was_success: bool,
    dispatch_job_id: Option<&str>,
    source_agent: &AgentType,
    candidate_agents: &[AgentType],
    globally_enabled: bool,
    paid_limit: Option<u32>,
    checkpoint: Option<&super::acp_runtime_sessions::TurnCompletion>,
    validation_documents: Option<&str>,
) -> Result<NativeAgentMessageOutcome> {
    if validation_documents.is_some() {
        anyhow::ensure!(
            child_run_was_success
                && ends_with_terminal_signal(&msg.content, "KRONN:VALIDATION_COMPLETE"),
            "Document fingerprints require a successful terminal validation reply"
        );
    }
    let checkpoint = checkpoint.filter(|_| child_run_was_success);
    if checkpoint.is_some_and(|proof| {
        proof.key.discussion_id != discussion_id
            || proof.output_message_id != msg.id
            || proof.key.agent_type != format!("{source_agent:?}")
    }) {
        anyhow::bail!("conversation checkpoint does not match its native response");
    }
    let transaction = conn.unchecked_transaction()?;
    if let Some(documents) = validation_documents {
        super::audit_documents::finish_validation(&transaction, discussion_id, documents)?;
    }
    let (no_agent, discussion_disabled, primary_agent, participants_json): (
        i64,
        i64,
        String,
        String,
    ) = transaction.query_row(
        "SELECT no_agent, agent_handoffs_disabled, agent, participants_json
         FROM discussions WHERE id = ?1",
        [discussion_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let mut attached_agents =
        serde_json::from_str::<Vec<AgentType>>(&participants_json).unwrap_or_default();
    let primary_agent = parse_agent_type(&primary_agent)?;
    if !attached_agents.contains(&primary_agent) {
        attached_agents.push(primary_agent.clone());
    }

    // KT-330 — a native reply that names a joined CLI peer by its room alias
    // (`@claude-cli`, `@codex-cli-2`) must wake that exact peer. Resolve those
    // aliases to Cli targets and persist them regardless of the handoff branch
    // below: a bare provider mention stays inert (marker-gated), but naming a
    // joined session is an explicit wake even when native handoffs are off.
    let (cli_mention_targets, joined_cli): (Vec<MessageTarget>, Vec<MessageTarget>) =
        if crate::db::discussion_sessions::count_cli_sessions(&transaction, discussion_id)? > 0 {
            let views = crate::db::discussion_sessions::list_participant_views(
                &transaction,
                discussion_id,
            )?;
            let joined: Vec<crate::db::discussion_sessions::JoinedCliSession> = views
                .iter()
                .filter(|view| view.workflow_step.is_none())
                .map(|v| crate::db::discussion_sessions::JoinedCliSession {
                    agent_type: v.agent_type.clone(),
                    ordinal: v.cli_ordinal,
                    session_pk: v.id,
                })
                .collect();
            let joined_cli = joined
                .iter()
                .filter_map(|session| session_cli_target(&session.agent_type, session.session_pk))
                .collect();
            let mentioned =
                crate::db::discussion_sessions::resolve_cli_session_mentions(&msg.content, &joined)
                    .into_iter()
                    .map(|pk| {
                        let view = views
                            .iter()
                            .find(|view| view.id == pk)
                            .ok_or(rusqlite::Error::InvalidQuery)?;
                        Ok(session_cli_target(&view.agent_type, pk))
                    })
                    .collect::<rusqlite::Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect();
            (mentioned, joined_cli)
        } else {
            (Vec::new(), Vec::new())
        };
    let connection_mention_targets = {
        let connections = crate::db::external_api_connections::list(&transaction)?;
        crate::db::external_api_connections::resolve_connection_mentions(&msg.content, &connections)
    };
    // KT-1201 — the CLI that wrote the turn this reply answers, and the joined
    // CLIs an agent-written short alias (`@claude`, marker or prose) names.
    // A provider resolved to a CLI never spawns a punctual agent.
    let reply_author = match msg.reply_to_message_id.as_deref() {
        Some(parent) => message_cli_author_target(&transaction, discussion_id, parent)?,
        None => None,
    };
    let mut alias_cli_targets: Vec<MessageTarget> = Vec::new();
    let mut providers_resolved_to_cli: Vec<AgentType> = Vec::new();
    for provider in candidate_agents
        .iter()
        .cloned()
        .chain(crate::agents::agent_mentions_in_prose(&msg.content))
    {
        if &provider == source_agent || providers_resolved_to_cli.contains(&provider) {
            continue;
        }
        if let Some(target) = agent_alias_cli_target(
            &provider,
            reply_author.as_ref(),
            &joined_cli,
            &primary_agent,
        ) {
            providers_resolved_to_cli.push(provider);
            alias_cli_targets.push(target);
        }
    }
    let candidate_agents: Vec<AgentType> = candidate_agents
        .iter()
        .filter(|agent| !providers_resolved_to_cli.contains(agent))
        .cloned()
        .collect();
    let mut cli_targets = cli_mention_targets;
    for target in alias_cli_targets {
        if !cli_targets
            .iter()
            .any(|existing| existing.cli_session_id == target.cli_session_id)
        {
            cli_targets.push(target);
        }
    }

    let mut allowed = Vec::new();
    let root =
        if child_run_was_success && globally_enabled && no_agent == 0 && discussion_disabled == 0 {
            agent_handoff_root(
                &transaction,
                discussion_id,
                msg.reply_to_message_id.as_deref(),
            )?
        } else {
            None
        };
    if let Some((root_user_id, _depth)) = root {
        let (mut local_count, mut paid_count) =
            agent_handoff_counts_for_root(&transaction, discussion_id, &root_user_id)?;
        let already_scheduled = native_agents_scheduled_for_root_turn(
            &transaction,
            discussion_id,
            msg.reply_to_message_id.as_deref(),
        )?;
        for agent in &candidate_agents {
            if agent == source_agent
                || already_scheduled.contains(agent)
                || !attached_agents.contains(agent)
                || allowed.contains(agent)
            {
                continue;
            }
            let admitted = if *agent == AgentType::Ollama {
                if local_count >= MAX_LOCAL_AGENT_HANDOFFS_PER_TURN {
                    false
                } else {
                    local_count += 1;
                    true
                }
            } else if paid_limit.is_some_and(|limit| paid_count >= limit.min(5)) {
                false
            } else {
                paid_count += 1;
                true
            };
            if admitted {
                allowed.push(agent.clone());
            }
        }

        let sort_order = insert_message(&transaction, discussion_id, msg)?;
        transaction.execute(
            "UPDATE messages
             SET agent_run_succeeded = ?2, agent_dispatch_job_id = ?3
             WHERE id = ?1",
            params![msg.id, child_run_was_success as i64, dispatch_job_id],
        )?;
        let mut targets = allowed
            .iter()
            .cloned()
            .map(MessageTarget::agent)
            .collect::<Vec<_>>();
        // CLI wake targets ride the same message but never trigger a native
        // dispatch or `awaiting_agent`: the joined peer wakes via wait_for_peer.
        targets.extend(cli_targets.iter().cloned());
        if targets.is_empty() && connection_mention_targets.is_empty() {
            targets.extend(reply_author.clone());
        }
        crate::db::external_api_connections::merge_connection_mention_targets(
            &mut targets,
            connection_mention_targets.clone(),
        );
        if !targets.is_empty() {
            replace_message_targets(&transaction, &msg.id, &targets)?;
        }
        if !allowed.is_empty() {
            let empty_chain = Vec::new();
            for agent in &allowed {
                let dedupe_key = format!(
                    "agent-handoff:{root_user_id}:{}:{}",
                    msg.id,
                    format_agent_type(agent)
                );
                let job_id = uuid::Uuid::new_v4().to_string();
                super::agent_dispatch::enqueue(
                    &transaction,
                    super::agent_dispatch::NewAgentDispatchJob {
                        id: &job_id,
                        discussion_id,
                        trigger_message_id: &msg.id,
                        trigger_sort_order: sort_order,
                        dedupe_key: &dedupe_key,
                        agent_override: Some(agent),
                        chain_prompt_ids: &empty_chain,
                        batch_item: None,
                        group_id: None,
                        group_concurrency_limit: None,
                    },
                )?;
            }
            set_awaiting_agent(&transaction, discussion_id, true)?;
        }
        if let Some(proof) = checkpoint {
            super::acp_runtime_sessions::complete_turn(&transaction, proof)?;
        }
        transaction.commit()?;
        return Ok(NativeAgentMessageOutcome {
            sort_order,
            dispatched_agents: allowed,
        });
    }

    let sort_order = insert_message(&transaction, discussion_id, msg)?;
    transaction.execute(
        "UPDATE messages
         SET agent_run_succeeded = ?2, agent_dispatch_job_id = ?3
         WHERE id = ?1",
        params![msg.id, child_run_was_success as i64, dispatch_job_id],
    )?;
    let mut mention_targets = cli_targets;
    if mention_targets.is_empty() && connection_mention_targets.is_empty() {
        mention_targets.extend(reply_author);
    }
    crate::db::external_api_connections::merge_connection_mention_targets(
        &mut mention_targets,
        connection_mention_targets,
    );
    if !mention_targets.is_empty() {
        replace_message_targets(&transaction, &msg.id, &mention_targets)?;
    }
    if let Some(proof) = checkpoint {
        super::acp_runtime_sessions::complete_turn(&transaction, proof)?;
    }
    transaction.commit()?;
    Ok(NativeAgentMessageOutcome {
        sort_order,
        dispatched_agents: Vec::new(),
    })
}

enum FirstDispatch<'a> {
    Pending,
    Claim(Option<&'a str>),
}

/// Claim a foreground turn under the same limits as the background scheduler.
/// If all slots are busy, both the message and its pending job still commit.
pub fn insert_user_message_with_dispatch_limits(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    native_fallback_candidate: bool,
    limits: &str,
) -> Result<InsertUserMessageOutcome> {
    insert_user_message_with_agent_handoff_inner(
        conn,
        discussion_id,
        msg,
        targets,
        dispatches,
        native_fallback_candidate,
        FirstDispatch::Claim(Some(limits)),
    )
}

fn insert_user_message_with_agent_handoff_inner(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    targets: &[MessageTarget],
    dispatches: &[UserDispatchSpec<'_>],
    native_fallback_candidate: bool,
    first_dispatch: FirstDispatch<'_>,
) -> Result<InsertUserMessageOutcome> {
    let tx = conn.unchecked_transaction()?;

    if let Some(result) = existing_user_turn(&tx, discussion_id, msg)? {
        return Ok(result);
    }

    let handoff = tx
        .query_row(
            "SELECT pending_agent_handoff_from, agent, partial_response IS NOT NULL
             FROM discussions WHERE id = ?1",
            [discussion_id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((pending_from, current_agent, has_partial)) = handoff else {
        anyhow::bail!("discussion not found");
    };
    if has_partial {
        return Ok(InsertUserMessageOutcome::PartialPending);
    }

    let mut stored = msg.clone();
    if let Some(from) = pending_from {
        stored.content = content_with_agent_handoff(&stored.content, &from, &current_agent);
    }
    let sort_order = insert_message(&tx, discussion_id, &stored)?;
    // KT-157 — mark the turn for one-shot CLI catch-up in the SAME
    // transaction that accepts it: an untargeted main-channel User turn owned
    // by the native principal while CLI sessions belong to the room. A crash
    // after commit can never leave an accepted turn unmarked.
    if native_fallback_candidate
        && crate::db::discussion_sessions::count_cli_sessions(&tx, discussion_id)? > 0
    {
        tx.execute(
            "UPDATE messages SET native_fallback = 1 WHERE id = ?1",
            [&stored.id],
        )?;
    }
    replace_message_targets(&tx, &stored.id, targets)?;
    tx.execute(
        "UPDATE discussions SET pending_agent_handoff_from = NULL WHERE id = ?1",
        [discussion_id],
    )?;
    let dispatch_job = if !dispatches.is_empty() {
        let empty_chain = Vec::new();
        let prefix = format!("message:{}", stored.id);
        for dispatch in dispatches {
            let (dedupe_key, connection_id) = human_turn_dispatch(&prefix, dispatch);
            super::agent_dispatch::enqueue_with_connection(
                &tx,
                super::agent_dispatch::NewAgentDispatchJob {
                    id: dispatch.job_id,
                    discussion_id,
                    trigger_message_id: &stored.id,
                    trigger_sort_order: sort_order,
                    dedupe_key: &dedupe_key,
                    agent_override: dispatch.agent_override,
                    chain_prompt_ids: &empty_chain,
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
                connection_id,
            )?;
        }
        set_awaiting_agent(&tx, discussion_id, true)?;
        if let FirstDispatch::Claim(limits) = first_dispatch {
            super::agent_dispatch::claim_with_limits(&tx, dispatches[0].job_id, limits)?
                .map(Box::new)
        } else {
            None
        }
    } else {
        None
    };
    tx.commit()?;
    Ok(InsertUserMessageOutcome::Inserted {
        message: Box::new(stored),
        sort_order,
        dispatch_job,
    })
}

pub fn update_discussion_directive_ids(
    conn: &Connection,
    id: &str,
    directive_ids: &[String],
) -> Result<bool> {
    update_discussion_fields(
        conn,
        id,
        None,
        None,
        None,
        None,
        None,
        Some(directive_ids),
        None,
    )
}

pub fn update_discussion_summary_strategy(
    conn: &Connection,
    id: &str,
    strategy: crate::models::SummaryStrategy,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions SET summary_strategy = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            format_summary_strategy(strategy),
            Utc::now().to_rfc3339(),
            id
        ],
    )?;
    Ok(affected > 0)
}

pub fn update_execution_variable_retention_days(
    conn: &Connection,
    id: &str,
    days: Option<u32>,
) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE discussions SET execution_variable_retention_days=?1,updated_at=?2 WHERE id=?3",
        params![days, Utc::now().to_rfc3339(), id],
    )? > 0)
}

/// Update workspace_path and worktree_branch for a discussion (used after worktree creation).
pub fn update_discussion_workspace(
    conn: &Connection,
    id: &str,
    workspace_path: &str,
    worktree_branch: &str,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions SET workspace_path = ?1, worktree_branch = ?2, updated_at = ?3 WHERE id = ?4",
        params![workspace_path, worktree_branch, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

/// Clear a child discussion's checkout pointer after KT-320 has physically
/// removed its confirmed managed worktree. The discussion and transcript stay;
/// only the now-invalid filesystem coordinates are retired.
pub fn clear_discussion_workspace(conn: &Connection, id: &str) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions
            SET workspace_path = NULL, worktree_branch = NULL, updated_at = ?2
          WHERE id = ?1",
        params![id, Utc::now().to_rfc3339()],
    )?;
    Ok(affected > 0)
}

/// Workspace mode of a discussion that reviews a commit (KT-1645): it owns a
/// detached worktree and never falls back to the project's main checkout.
pub const REVIEW_WORKSPACE_MODE: &str = "Review";

/// Ids of the archived review discussions (KT-1645) that still point at a
/// worktree: the ones whose checkout is due for release.
pub fn archived_review_ids_with_workspace(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT id FROM discussions
          WHERE archived = 1 AND workspace_mode = ?1 AND workspace_path IS NOT NULL
          ORDER BY updated_at",
    )?;
    let ids = statement
        .query_map(params![REVIEW_WORKSPACE_MODE], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// Set or clear the two test-mode tracking fields together.
///
/// `restore_branch = Some(...)` + `stash_ref = Option<...>`: user just entered
/// test mode — we remember the branch to go back to and optionally the stash
/// we pushed. Pass `(None, None)` on `exit` to return to normal worktree
/// operation.
pub fn update_discussion_test_mode(
    conn: &Connection,
    id: &str,
    restore_branch: Option<&str>,
    stash_ref: Option<&str>,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions SET test_mode_restore_branch = ?1, test_mode_stash_ref = ?2, updated_at = ?3 WHERE id = ?4",
        params![restore_branch, stash_ref, Utc::now().to_rfc3339(), id],
    )?;
    Ok(affected > 0)
}

#[allow(clippy::too_many_arguments)]
fn update_discussion_fields(
    conn: &Connection,
    id: &str,
    title: Option<&str>,
    archived: Option<bool>,
    pinned: Option<bool>,
    skill_ids: Option<&[String]>,
    profile_ids: Option<&[String]>,
    directive_ids: Option<&[String]>,
    project_id: Option<Option<&str>>,
) -> Result<bool> {
    let mut sets = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

    if let Some(t) = title {
        sets.push("title = ?");
        values.push(Box::new(t.to_string()));
    }
    if let Some(a) = archived {
        sets.push("archived = ?");
        values.push(Box::new(a as i32));
    }
    if let Some(p) = pinned {
        sets.push("pinned = ?");
        values.push(Box::new(p as i32));
    }
    if let Some(pid) = project_id {
        sets.push("project_id = ?");
        values.push(Box::new(pid.map(|s| s.to_string())));
    }
    if let Some(s) = skill_ids {
        sets.push("skill_ids_json = ?");
        values.push(Box::new(
            serde_json::to_string(s).unwrap_or_else(|_| "[]".into()),
        ));
    }
    if let Some(p) = profile_ids {
        sets.push("profile_ids_json = ?");
        values.push(Box::new(
            serde_json::to_string(p).unwrap_or_else(|_| "[]".into()),
        ));
    }
    if let Some(d) = directive_ids {
        sets.push("directive_ids_json = ?");
        values.push(Box::new(
            serde_json::to_string(d).unwrap_or_else(|_| "[]".into()),
        ));
    }

    if sets.is_empty() {
        return Ok(false);
    }

    sets.push("updated_at = ?");
    values.push(Box::new(Utc::now().to_rfc3339()));

    values.push(Box::new(id.to_string()));

    let sql = format!("UPDATE discussions SET {} WHERE id = ?", sets.join(", "));

    let params: Vec<&dyn rusqlite::types::ToSql> = values.iter().map(|v| v.as_ref()).collect();
    let affected = conn.execute(&sql, params.as_slice())?;
    Ok(affected > 0)
}

pub fn update_discussion_timestamp(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET updated_at = ?1 WHERE id = ?2",
        params![Utc::now().to_rfc3339(), id],
    )?;
    Ok(())
}

/// Append missing agents to the participants; the principal is already
/// attached. Returns false when the discussion does not exist.
pub fn attach_discussion_participants(
    conn: &Connection,
    id: &str,
    agents: &[AgentType],
) -> Result<bool> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT agent, participants_json FROM discussions WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((principal, participants_json)) = row else {
        return Ok(false);
    };
    let principal = parse_agent_type(&principal)?;
    let mut participants =
        serde_json::from_str::<Vec<AgentType>>(&participants_json).unwrap_or_default();
    let before = participants.len();
    for agent in agents {
        if *agent != principal && !participants.contains(agent) {
            participants.push(agent.clone());
        }
    }
    if participants.len() != before {
        update_discussion_participants(conn, id, &participants)?;
    }
    Ok(true)
}

pub fn update_discussion_participants(
    conn: &Connection,
    id: &str,
    participants: &[AgentType],
) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET participants_json = ?1, updated_at = ?2 WHERE id = ?3",
        params![
            serde_json::to_string(participants)?,
            Utc::now().to_rfc3339(),
            id
        ],
    )?;
    Ok(())
}

// ─── Messages ───────────────────────────────────────────────────────────────

fn resolve_message_kind(stored: Option<String>, id: &str) -> crate::models::MessageKind {
    crate::models::MessageKind::resolve(stored.as_deref(), id)
}

/// KT-2526 — the access record a turn's launch stored, as its badge reads it.
/// An unreadable one is unknown: the UI then shows the room's level.
fn parse_message_access(raw: Option<String>) -> Option<MessageAccess> {
    #[derive(serde::Deserialize)]
    struct Stored {
        level: TrustLevel,
        #[serde(default)]
        origin: String,
    }
    let stored: Stored = serde_json::from_str(&raw?).ok()?;
    // `EffectiveAccess::record` marks a level the old switch set, as the room view's `migrated`.
    Some(MessageAccess {
        level: stored.level,
        migrated: stored.origin.ends_with("+migrated"),
    })
}

/// An unreadable value is unknown, never a reason to drop the message.
fn parse_session_continuity(raw: Option<String>) -> Option<crate::models::SessionContinuity> {
    raw.and_then(|value| serde_json::from_str(&value).ok())
}

/// Load all messages grouped by discussion_id in a single query (avoids N+1).
fn list_all_messages(
    conn: &Connection,
) -> Result<std::collections::HashMap<String, Vec<DiscussionMessage>>> {
    let mut stmt = conn.prepare(
        "SELECT discussion_id, id, role, channel, content, agent_type, timestamp, tokens_used, auth_mode, model_tier, cost_usd, duration_ms, lint_report, model, reply_to_message_id, session_tokens_at_message, recovered_partial,
                (SELECT (SELECT COUNT(*) FROM discussion_sessions e
                          WHERE e.disc_id = s.disc_id AND e.agent_type = s.agent_type
                            AND e.id <= s.id)
                   FROM message_cli_authors mca
                   JOIN discussion_sessions s ON s.id = mca.cli_session_id
                  WHERE mca.message_id = messages.id
                    AND NOT EXISTS (
                        SELECT 1 FROM workflow_step_room_sessions step_session
                         WHERE step_session.session_pk = mca.cli_session_id
                    )) AS author_cli_ordinal,
                session_continuity, kind
         FROM messages ORDER BY sort_order, timestamp"
    )?;

    let mut map: std::collections::HashMap<String, Vec<DiscussionMessage>> =
        std::collections::HashMap::new();
    let rows = stmt.query_map([], |row| {
        let disc_id: String = row.get(0)?;
        let role_str: String = row.get(2)?;
        let channel_str: String = row.get(3)?;
        let agent_type_str: Option<String> = row.get(5)?;
        let id: String = row.get(1)?;
        let kind = resolve_message_kind(row.get(19)?, &id);

        Ok((
            disc_id,
            DiscussionMessage {
                id,
                role: parse_role(&role_str),
                channel: parse_message_channel(&channel_str),
                content: row.get(4)?,
                agent_type: agent_type_str.map(|s| parse_agent_type(&s)).transpose()?,
                timestamp: parse_dt(row.get::<_, String>(6)?),
                tokens_used: row.get::<_, i64>(7).unwrap_or(0) as u64,
                auth_mode: row.get(8)?,
                model_tier: row.get::<_, Option<String>>(9).unwrap_or(None),
                cost_usd: row.get::<_, Option<f64>>(10).unwrap_or(None),
                author_pseudo: None,
                author_avatar_email: None,
                source_msg_id: None,
                duration_ms: row
                    .get::<_, Option<i64>>(11)
                    .unwrap_or(None)
                    .map(|d| d as u64),
                lint_report: row
                    .get::<_, Option<String>>(12)
                    .unwrap_or(None)
                    .and_then(|s| serde_json::from_str(&s).ok()),
                model: row.get::<_, Option<String>>(13).unwrap_or(None),
                target_agent: None,
                reply_to_message_id: row.get::<_, Option<String>>(14).unwrap_or(None),
                session_tokens_at_message: row.get::<_, Option<i64>>(15).unwrap_or(None),
                recovered_partial: row
                    .get::<_, Option<bool>>(16)
                    .unwrap_or(Some(false))
                    .unwrap_or(false),
                author_cli_ordinal: row.get::<_, Option<i64>>(17).unwrap_or(None),
                session_continuity: parse_session_continuity(row.get(18)?),
                access: None,
                kind,
            },
        ))
    })?;

    for row in rows.collect::<rusqlite::Result<Vec<_>>>()? {
        map.entry(row.0).or_default().push(row.1);
    }

    Ok(map)
}

pub fn latest_main_user_message_id(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Option<String>> {
    conn.query_row(
        "SELECT id FROM messages
         WHERE discussion_id = ?1 AND role = 'User' AND channel = 'main'
         ORDER BY sort_order DESC LIMIT 1",
        [discussion_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

pub fn list_messages(conn: &Connection, discussion_id: &str) -> Result<Vec<DiscussionMessage>> {
    let mut stmt = conn.prepare(
        "SELECT id, role, channel, content, agent_type, timestamp, tokens_used, auth_mode, model_tier, cost_usd, author_pseudo, author_avatar_email, source_msg_id, duration_ms, lint_report, model, target_agent, reply_to_message_id, session_tokens_at_message, recovered_partial,
                -- KT-247 stable ordinal of the authoring CLI session (NULL when
                -- no message_cli_authors row: user/native/legacy).
                (SELECT (SELECT COUNT(*) FROM discussion_sessions e
                          WHERE e.disc_id = s.disc_id AND e.agent_type = s.agent_type
                            AND e.id <= s.id)
                   FROM message_cli_authors mca
                   JOIN discussion_sessions s ON s.id = mca.cli_session_id
                  WHERE mca.message_id = messages.id
                    AND NOT EXISTS (
                        SELECT 1 FROM workflow_step_room_sessions step_session
                         WHERE step_session.session_pk = mca.cli_session_id
                    )) AS author_cli_ordinal,
                session_continuity, kind, access
         FROM messages WHERE discussion_id = ?1
         ORDER BY sort_order, timestamp"
    )?;

    let messages = stmt
        .query_map(params![discussion_id], |row| {
            let role_str: String = row.get(1)?;
            let channel_str: String = row.get(2)?;
            let agent_type_str: Option<String> = row.get(4)?;
            let id: String = row.get(0)?;
            let kind = resolve_message_kind(row.get(22)?, &id);

            Ok(DiscussionMessage {
                id,
                role: parse_role(&role_str),
                channel: parse_message_channel(&channel_str),
                content: row.get(3)?,
                agent_type: agent_type_str.map(|s| parse_agent_type(&s)).transpose()?,
                timestamp: parse_dt(row.get::<_, String>(5)?),
                tokens_used: row.get::<_, i64>(6).unwrap_or(0) as u64,
                auth_mode: row.get(7)?,
                model_tier: row.get::<_, Option<String>>(8).unwrap_or(None),
                cost_usd: row.get::<_, Option<f64>>(9).unwrap_or(None),
                author_pseudo: row.get::<_, Option<String>>(10).unwrap_or(None),
                author_avatar_email: row.get::<_, Option<String>>(11).unwrap_or(None),
                source_msg_id: row.get::<_, Option<String>>(12).unwrap_or(None),
                duration_ms: row
                    .get::<_, Option<i64>>(13)
                    .unwrap_or(None)
                    .map(|d| d as u64),
                lint_report: row
                    .get::<_, Option<String>>(14)
                    .unwrap_or(None)
                    .and_then(|s| serde_json::from_str(&s).ok()),
                model: row.get::<_, Option<String>>(15).unwrap_or(None),
                target_agent: row
                    .get::<_, Option<String>>(16)
                    .unwrap_or(None)
                    .map(|s| parse_agent_type(&s))
                    .transpose()?,
                reply_to_message_id: row.get::<_, Option<String>>(17).unwrap_or(None),
                session_tokens_at_message: row.get::<_, Option<i64>>(18).unwrap_or(None),
                recovered_partial: row
                    .get::<_, Option<bool>>(19)
                    .unwrap_or(Some(false))
                    .unwrap_or(false),
                author_cli_ordinal: row.get::<_, Option<i64>>(20).unwrap_or(None),
                session_continuity: parse_session_continuity(row.get(21)?),
                access: parse_message_access(row.get(23).unwrap_or(None)),
                kind,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(messages)
}

pub fn list_notes(
    conn: &Connection,
    discussion_id: &str,
    after_sort_order: i64,
    limit: u32,
) -> Result<Vec<(i64, DiscussionMessage)>> {
    let mut stmt = conn.prepare(
        "SELECT sort_order, id, role, channel, content, agent_type, timestamp,
                tokens_used, auth_mode, model_tier, cost_usd, author_pseudo,
                author_avatar_email, source_msg_id, duration_ms, lint_report,
                model, target_agent, reply_to_message_id
         FROM messages
         WHERE discussion_id = ?1 AND channel = 'note' AND sort_order > ?2
           -- KT-580 — a deleted note is not a note. Its tombstone stays in the
           -- timeline, where a gap has to be explained; a list of notes is not
           -- a timeline, and showing the marker there would be listing
           -- something the author removed. True for the agent tool too: it
           -- reads this same function.
           AND content NOT LIKE '[kronn:message-deleted]%'
         ORDER BY sort_order ASC
         LIMIT ?3",
    )?;
    let rows = stmt.query_map(
        params![discussion_id, after_sort_order, limit.clamp(1, 101)],
        |row| {
            let role: String = row.get(2)?;
            let channel: String = row.get(3)?;
            let agent_type = row.get::<_, Option<String>>(5)?;
            Ok((
                row.get(0)?,
                DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                    id: row.get(1)?,
                    role: parse_role(&role),
                    channel: parse_message_channel(&channel),
                    content: row.get(4)?,
                    agent_type: agent_type
                        .map(|value| parse_agent_type(&value))
                        .transpose()?,
                    timestamp: parse_dt(row.get::<_, String>(6)?),
                    tokens_used: row.get::<_, i64>(7).unwrap_or(0) as u64,
                    auth_mode: row.get(8)?,
                    model_tier: row.get(9)?,
                    cost_usd: row.get(10)?,
                    author_pseudo: row.get(11)?,
                    author_avatar_email: row.get(12)?,
                    source_msg_id: row.get(13)?,
                    duration_ms: row
                        .get::<_, Option<i64>>(14)?
                        .map(|duration| duration as u64),
                    lint_report: row
                        .get::<_, Option<String>>(15)?
                        .and_then(|value| serde_json::from_str(&value).ok()),
                    model: row.get(16)?,
                    target_agent: row
                        .get::<_, Option<String>>(17)?
                        .map(|value| parse_agent_type(&value))
                        .transpose()?,
                    reply_to_message_id: row.get(18)?,
                },
            ))
        },
    )?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

pub fn count_notes(conn: &Connection, discussion_id: &str) -> Result<u32> {
    conn.query_row(
        "SELECT COUNT(*) FROM messages
         WHERE discussion_id = ?1 AND channel = 'note'
           -- Same rule as `list_notes`: a count that includes deleted notes
           -- would promise rows the list never returns.
           AND content NOT LIKE '[kronn:message-deleted]%'",
        [discussion_id],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// For each SHARED discussion, the pair `(shared_id, latest_message_ts_millis)`.
/// `latest_message_ts_millis` is 0 when the disc has no messages yet. Used on
/// peer (re)connect to ask "send me everything newer than this" per shared disc
/// (the F4 catch-up). Timestamps are stored as RFC3339 strings, lexically
/// sortable, so `MAX(timestamp)` yields the newest; we parse it to millis.
pub fn list_shared_sync_points(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT d.shared_id, MAX(m.timestamp)
           FROM discussions d
           LEFT JOIN messages m ON m.discussion_id = d.id
          WHERE d.shared_id IS NOT NULL
          GROUP BY d.id, d.shared_id",
    )?;
    let rows = stmt.query_map([], |row| {
        let shared_id: String = row.get(0)?;
        let max_ts: Option<String> = row.get(1)?;
        Ok((shared_id, max_ts))
    })?;
    let mut out = Vec::new();
    // A row that cannot be read fails the list: a catch-up never skips one.
    for r in rows {
        let r = r?;
        let since =
            r.1.map(parse_dt)
                .map(|dt| dt.timestamp_millis())
                .unwrap_or(0);
        out.push((r.0, since));
    }
    Ok(out)
}

/// stab-3 — timestamp of the LAST message (any role): the reset anchor of
/// the cold backoff ramp (`reset_on_peer_message`).
pub fn last_message_at(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
    // Latest by sort_order AND on the reception clock (Copilot + Codex,
    // PR 118): a federated message can arrive stamped in the past — the
    // reset contract is about when THIS instance received it, so the anchor
    // reads `received_at` (072; COALESCE covers pre-migration rows) on the
    // newest row by sort_order, riding the (discussion_id, sort_order)
    // index. A query error is a REAL SQL failure and must reach the caller.
    let ts: Option<String> = conn
        .query_row(
            "SELECT COALESCE(received_at, timestamp) FROM messages
              WHERE discussion_id = ?1 AND channel = 'main'
              ORDER BY sort_order DESC LIMIT 1",
            params![discussion_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ts
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&chrono::Utc)))
}

/// stab-3 — timestamp of the LAST User message in a disc, the anchor of
/// the human attention lease (pacing hot/cold regime).
pub fn last_user_message_at(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
    // Latest User message on the reception clock — same rationale as
    // `last_message_at`: an old-stamped federated User message must still
    // RENEW the lease, so the anchor is `received_at` on the newest User
    // row by sort_order.
    let ts: Option<String> = conn
        .query_row(
            "SELECT COALESCE(received_at, timestamp) FROM messages
              WHERE discussion_id = ?1 AND role = 'User' AND channel = 'main'
              ORDER BY sort_order DESC LIMIT 1",
            params![discussion_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(ts
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&chrono::Utc)))
}

/// Returns the `sort_order` assigned to the inserted message — callers that
/// long-poll (`disc_wait_for_peer`) need their REAL position, not an estimate
/// (stab-1: estimated positions drifted under concurrent posters and made
/// agents silently skip messages).
pub fn insert_message(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
) -> Result<i64> {
    insert_message_by(conn, discussion_id, msg, None)
}

/// `author_cli_session_id` is recorded with the row, before the cards of the
/// message are read: a card is taken back by its author only (KT-2588).
fn insert_message_by(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    author_cli_session_id: Option<i64>,
) -> Result<i64> {
    // 0.9.2-H — an Agent message carrying a `kronn-plan-action` fence persists
    // proposals in the SAME unit as the message row. Callers pass either a
    // Transaction OR a bare &Connection (autocommit), so a SAVEPOINT — nestable
    // inside a tx and self-starting standalone — guarantees the message + its
    // proposals commit together or roll back together. The fence-free common
    // path skips it entirely (zero overhead on bulk inserts).
    if matches!(msg.channel, crate::models::MessageChannel::Main)
        && matches!(msg.role, crate::models::MessageRole::Agent)
        && (msg.content.contains("kronn-plan-action")
            || msg.content.contains("kronn-action")
            || msg.content.contains("kronn-question"))
    {
        conn.execute_batch("SAVEPOINT insert_message_h")?;
        return match insert_message_inner(conn, discussion_id, msg, true, author_cli_session_id) {
            Ok(order) => {
                conn.execute_batch("RELEASE insert_message_h")?;
                Ok(order)
            }
            Err(e) => {
                let _ =
                    conn.execute_batch("ROLLBACK TO insert_message_h; RELEASE insert_message_h");
                Err(e)
            }
        };
    }
    insert_message_inner(conn, discussion_id, msg, true, author_cli_session_id)
}

/// KT-2369 — a message a contact's Kronn delivered. Stored as it reads, but
/// never taken for this side's agent: no proposal, action, question or
/// ingestion hook comes from it, whatever role it carries.
pub fn insert_peer_message(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
) -> Result<i64> {
    insert_message_inner(conn, discussion_id, msg, false, None)
}

/// KT-2369 — one message as a reload shows it.
pub struct StoredMessage {
    pub role: MessageRole,
    pub channel: crate::models::MessageChannel,
    pub content: String,
    pub agent_type: Option<AgentType>,
    pub timestamp_ms: i64,
    pub author_pseudo: Option<String>,
    pub author_avatar_email: Option<String>,
    pub reply_to_message_id: Option<String>,
}

pub fn stored_message(conn: &Connection, message_id: &str) -> Result<Option<StoredMessage>> {
    Ok(conn
        .query_row(
            "SELECT role, channel, content, agent_type, timestamp, author_pseudo,
                    author_avatar_email, reply_to_message_id
             FROM messages WHERE id = ?1",
            params![message_id],
            |row| {
                Ok(StoredMessage {
                    role: parse_role(&row.get::<_, String>(0)?),
                    channel: parse_message_channel(&row.get::<_, String>(1)?),
                    content: row.get(2)?,
                    agent_type: row
                        .get::<_, Option<String>>(3)?
                        .and_then(|agent| parse_agent_type(&agent).ok()),
                    timestamp_ms: chrono::DateTime::parse_from_rfc3339(&row.get::<_, String>(4)?)
                        .map(|at| at.timestamp_millis())
                        .unwrap_or_default(),
                    author_pseudo: row.get(5)?,
                    author_avatar_email: row.get(6)?,
                    reply_to_message_id: row.get(7)?,
                })
            },
        )
        .optional()?)
}

/// KT-2369 — whether an id was ever used in this database, live or deleted.
pub fn message_id_known(conn: &Connection, message_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)
             OR EXISTS(SELECT 1 FROM message_tombstones WHERE id = ?1)",
        params![message_id],
        |row| row.get(0),
    )?)
}

/// KT-1656 — what an agent wrote is stored masked: a worker that prints a
/// credential file (`cat ~/.gemini/settings.json`) and quotes it in its reply
/// must not leave the token in the transcript, which is kept and is sent back to
/// the model provider on every later turn. Vendor token shapes, and secret-named
/// assignments and JSON keys whose value is a credential, not code or a
/// placeholder (`redact::redact_agent_output`: its false-positive rate was
/// measured, `db::insert_redaction_measure`). Only the agent's own role: what a
/// human typed is theirs. A caller that masked it ahead (KT-2285,
/// [`crate::core::stored_redaction::AgentOutputAhead`]) leaves only a lookup here.
pub fn mask_agent_output(role: &crate::models::MessageRole, content: String) -> String {
    if matches!(role, crate::models::MessageRole::Agent) {
        agent_output_masked(content)
    } else {
        content
    }
}

fn insert_message_inner(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    agent_side: bool,
    author_cli_session_id: Option<i64>,
) -> Result<i64> {
    let next_order: i64 = conn.query_row(
        "UPDATE discussions
         SET next_message_seq = next_message_seq + 1
         WHERE id = ?1
         RETURNING next_message_seq - 1",
        params![discussion_id],
        |row| row.get(0),
    )?;

    let lint_report_json = msg
        .lint_report
        .as_ref()
        .and_then(|r| serde_json::to_string(r).ok());
    // KT-1111 — every message of an assistant conversation, any author.
    // KT-1656 — masked once, here: the row, the proposals, the actions, the
    // questions and the audit hook below read this text, never `msg.content`.
    let content =
        crate::db::assistant_conversations::mask_for_discussion(conn, discussion_id, &msg.content)?;
    let content = mask_agent_output(&msg.role, content);

    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, channel, content, agent_type, timestamp, sort_order, tokens_used, auth_mode, model_tier, cost_usd, author_pseudo, author_avatar_email, source_msg_id, duration_ms, lint_report, model, target_agent, received_at, reply_to_message_id, session_continuity, kind)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        params![
            msg.id,
            discussion_id,
            format_role(&msg.role),
            format_message_channel(msg.channel),
            content,
            msg.agent_type.as_ref().map(format_agent_type),
            msg.timestamp.to_rfc3339(),
            next_order,
            msg.tokens_used as i64,
            msg.auth_mode,
            msg.model_tier,
            msg.cost_usd,
            msg.author_pseudo,
            msg.author_avatar_email,
            msg.source_msg_id,
            msg.duration_ms.map(|d| d as i64),
            lint_report_json,
            msg.model,
            msg.target_agent.as_ref().map(format_agent_type),
            // Reception clock (072): THIS instance's now, never the author's
            // timestamp — the pacing anchors depend on it.
            chrono::Utc::now().to_rfc3339(),
            msg.reply_to_message_id,
            msg.session_continuity
                .and_then(|continuity| serde_json::to_string(&continuity).ok()),
            msg.kind.stored(),
        ],
    )?;
    if let Some(cli_session_id) = author_cli_session_id {
        set_message_cli_author(conn, &msg.id, cli_session_id)?;
    }
    if let Some(target) = msg.target_agent.as_ref() {
        replace_message_targets(conn, &msg.id, &[MessageTarget::agent(target.clone())])?;
    }

    conn.execute(
        "UPDATE discussions SET message_count = message_count + 1 WHERE id = ?1",
        params![discussion_id],
    )?;

    update_discussion_timestamp(conn, discussion_id)?;

    // 0.9.2-H — persist any `kronn-plan-action` proposals this Agent message
    // carries, in THIS transaction, so a proposal exists iff its message does.
    // Idempotent (deterministic IDs + INSERT OR IGNORE); no-op without a fence.
    if agent_side
        && matches!(msg.channel, crate::models::MessageChannel::Main)
        && matches!(msg.role, crate::models::MessageRole::Agent)
    {
        super::planning_proposals::ingest_message_proposals(
            conn,
            discussion_id,
            &msg.id,
            &content,
        )?;
        if let Some(hook) = crate::core::uplink::linked::<crate::core::uplink::AgentMessageIngest>()
        {
            (hook.0)(conn, discussion_id, msg, &content)?;
        }
    }

    // KT-1247 — a message from the worker is activity: it pushes the silent-
    // worker clock of the execution that owns this room.
    if agent_side && matches!(msg.role, crate::models::MessageRole::Agent) {
        let _ = super::execution_activity::note_room_activity(conn, discussion_id);
    }

    Ok(next_order)
}

/// Stores the access a turn ran with (JSON) on its message (KT-2103).
pub fn record_message_access(conn: &Connection, message_id: &str, access_json: &str) -> Result<()> {
    conn.execute(
        "UPDATE messages SET access = ?2 WHERE id = ?1",
        params![message_id, access_json],
    )?;
    Ok(())
}

/// Replace the ordered set of explicit addressees for one message.
///
/// `messages.target_agent` remains the compatibility projection of the first
/// target; this table is the plural source of truth for routing and JOIN waits.
pub fn replace_message_targets(
    conn: &Connection,
    message_id: &str,
    targets: &[MessageTarget],
) -> Result<()> {
    conn.execute(
        "DELETE FROM message_targets WHERE message_id = ?1",
        [message_id],
    )?;
    for (position, target) in targets.iter().enumerate() {
        let target_kind = match target.kind {
            MessageTargetKind::DiscussionAgent => "discussion_agent",
            MessageTargetKind::Agent => "agent",
            MessageTargetKind::Cli => "cli",
        };
        conn.execute(
            "INSERT INTO message_targets (
                 message_id, target_kind, agent_type, connection_id, cli_session_id, position,
                 model_tier
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                message_id,
                target_kind,
                format_agent_type(&target.agent_type),
                target.connection_id.as_deref(),
                target.cli_session_id,
                position as i64,
                target.tier.as_ref().map(|tier| match tier {
                    crate::models::ModelTier::Economy => "economy",
                    crate::models::ModelTier::Default => "default",
                    crate::models::ModelTier::Reasoning => "reasoning",
                }),
            ],
        )?;
    }
    conn.execute(
        "UPDATE messages SET target_agent = ?2 WHERE id = ?1",
        params![
            message_id,
            targets
                .first()
                .map(|target| format_agent_type(&target.agent_type)),
        ],
    )?;
    Ok(())
}

pub fn list_message_targets(conn: &Connection, message_id: &str) -> Result<Vec<MessageTarget>> {
    let mut statement = conn.prepare(
        "SELECT target_kind, agent_type, connection_id, cli_session_id, model_tier
         FROM message_targets
         WHERE message_id = ?1
         ORDER BY position ASC",
    )?;
    let targets = statement
        .query_map([message_id], |row| {
            let kind = match row.get::<_, String>(0)?.as_str() {
                "discussion_agent" => MessageTargetKind::DiscussionAgent,
                "cli" => MessageTargetKind::Cli,
                _ => MessageTargetKind::Agent,
            };
            Ok(MessageTarget {
                kind,
                agent_type: parse_agent_type(&row.get::<_, String>(1)?)?,
                connection_id: row.get(2)?,
                cli_session_id: row.get(3)?,
                tier: match row.get::<_, Option<String>>(4)?.as_deref() {
                    Some("economy") => Some(crate::models::ModelTier::Economy),
                    Some("default") => Some(crate::models::ModelTier::Default),
                    Some("reasoning") => Some(crate::models::ModelTier::Reasoning),
                    _ => None,
                },
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(anyhow::Error::from)?;
    Ok(targets)
}

/// Return the durable routing intent for every addressed message in one
/// discussion. A single joined query keeps discussion loading O(1) queries as
/// transcripts grow.
pub fn list_discussion_message_targets(
    conn: &Connection,
    discussion_id: &str,
) -> Result<std::collections::HashMap<String, Vec<MessageTarget>>> {
    let mut statement = conn.prepare(
        "SELECT mt.message_id, mt.target_kind, mt.agent_type, mt.connection_id,
                mt.cli_session_id, mt.model_tier
         FROM message_targets mt
         INNER JOIN messages m ON m.id = mt.message_id
         WHERE m.discussion_id = ?1
         ORDER BY m.sort_order ASC, mt.position ASC",
    )?;
    let rows = statement.query_map([discussion_id], |row| {
        let kind = match row.get::<_, String>(1)?.as_str() {
            "discussion_agent" => MessageTargetKind::DiscussionAgent,
            "cli" => MessageTargetKind::Cli,
            _ => MessageTargetKind::Agent,
        };
        let target = MessageTarget {
            kind,
            agent_type: parse_agent_type(&row.get::<_, String>(2)?)?,
            connection_id: row.get(3)?,
            cli_session_id: row.get(4)?,
            tier: match row.get::<_, Option<String>>(5)?.as_deref() {
                Some("economy") => Some(crate::models::ModelTier::Economy),
                Some("default") => Some(crate::models::ModelTier::Default),
                Some("reasoning") => Some(crate::models::ModelTier::Reasoning),
                _ => None,
            },
        };
        Ok((row.get::<_, String>(0)?, target))
    })?;
    let mut targets_by_message = std::collections::HashMap::new();
    for row in rows {
        let (message_id, target) = row?;
        targets_by_message
            .entry(message_id)
            .or_insert_with(Vec::new)
            .push(target);
    }
    Ok(targets_by_message)
}

/// Record which exact joined CLI session authored a live MCP message.
///
/// This is deliberately local provenance rather than part of the portable
/// transcript model: imported/federated messages must never impersonate a
/// local CLI session.
pub fn set_message_cli_author(
    conn: &Connection,
    message_id: &str,
    cli_session_id: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO message_cli_authors (message_id, cli_session_id)
         VALUES (?1, ?2)
         ON CONFLICT(message_id) DO UPDATE SET
             cli_session_id = excluded.cli_session_id",
        params![message_id, cli_session_id],
    )?;
    Ok(())
}

/// Resolve the durable exact CLI identity that should receive a reply to one
/// local message. A session that left is not addressed (the answer would go to
/// nobody); an offline one still is, since reconnecting reuses its durable row.
pub fn message_cli_author_target(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> Result<Option<MessageTarget>> {
    message_cli_author(conn, discussion_id, message_id, false)
}

/// The exact CLI identity that wrote one local message, even after its session
/// left: a decision card's answer stays addressed to its author and waits, and
/// the ended-step relay decides who reads it (KT-1955, KT-2022).
pub fn message_cli_author_session(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> Result<Option<MessageTarget>> {
    message_cli_author(conn, discussion_id, message_id, true)
}

fn message_cli_author(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    include_left: bool,
) -> Result<Option<MessageTarget>> {
    conn.query_row(
        "SELECT ds.agent_type, mca.cli_session_id
         FROM message_cli_authors mca
         JOIN messages m ON m.id = mca.message_id
         JOIN discussion_sessions ds
           ON ds.id = mca.cli_session_id
          AND ds.disc_id = m.discussion_id
         WHERE mca.message_id = ?1
           AND m.discussion_id = ?2
           AND (?3 OR ds.status <> 'left')",
        params![message_id, discussion_id, include_left],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    )
    .optional()
    .map(|author| author.and_then(|(agent, pk)| session_cli_target(&agent, pk)))
    .map_err(anyhow::Error::from)
}

/// 0.8.5 — Stamp the QP lineage on a discussion that was spawned by a
/// QP launch. Sets `originating_qp_id` + `originating_qp_version`,
/// which the metrics aggregator GROUPs BY when computing per-version
/// avg tokens / duration / cost. Safe to call multiple times on the
/// same discussion — last write wins (used by the compare-agents
/// flow where every child gets the same lineage).
pub fn set_originating_qp(
    conn: &Connection,
    disc_id: &str,
    qp_id: &str,
    version_index: u32,
) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET originating_qp_id = ?2, originating_qp_version = ?3 WHERE id = ?1",
        params![disc_id, qp_id, version_index as i64],
    )?;
    Ok(())
}

/// Find a discussion by its shared_id (cross-Kronn replicated ID).
pub fn find_discussion_by_shared_id(conn: &Connection, shared_id: &str) -> Result<Option<String>> {
    let id = conn
        .query_row(
            "SELECT id FROM discussions WHERE shared_id = ?1",
            params![shared_id],
            |row| row.get::<_, String>(0),
        )
        .ok();
    Ok(id)
}

/// Whether `contact_id` belongs to the shared discussion `shared_id`: listed
/// in its `shared_with` (on the host: the contacts it was shared with; on a
/// mirror: the host it came from).
pub fn shared_member(conn: &Connection, shared_id: &str, contact_id: &str) -> Result<bool> {
    let mut stmt = conn.prepare("SELECT shared_with_json FROM discussions WHERE shared_id = ?1")?;
    let rows = stmt.query_map(params![shared_id], |row| row.get::<_, String>(0))?;
    for json in rows {
        let members: Vec<String> = serde_json::from_str(&json?).unwrap_or_default();
        if members.iter().any(|member| member == contact_id) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// KT-2369 — the origin of a shared discussion's message written before origins
/// were recorded (migration 322): nobody revises it, and it is not shown as a
/// contact's.
pub const UNKNOWN_ORIGIN: &str = "unknown-origin";

/// KT-2369 — record the contact a federated message was delivered by.
pub fn set_message_origin(conn: &Connection, message_id: &str, contact_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE messages SET origin_contact_id = ?1 WHERE id = ?2",
        params![contact_id, message_id],
    )?;
    Ok(())
}

/// KT-2369 — the contact that delivered `message_id` of `discussion_id`: None
/// when the message is not in that discussion, Some(None) when it was written
/// on this instance.
pub fn message_origin(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> Result<Option<Option<String>>> {
    Ok(conn
        .query_row(
            "SELECT origin_contact_id FROM messages WHERE id = ?1 AND discussion_id = ?2",
            params![message_id, discussion_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?)
}

/// KT-2369 — the messages of `discussion_id` a contact delivered, with their
/// author's pseudo.
pub fn list_peer_message_authors(
    conn: &Connection,
    discussion_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    // KT-2369 — the name this side stored when it took the message in (a relayed
    // author is marked so), never the one the frame claimed.
    let mut stmt = conn.prepare(
        "SELECT m.id, COALESCE(NULLIF(m.author_pseudo, ''), c.pseudo, '?') FROM messages m
         LEFT JOIN contacts c ON c.id = m.origin_contact_id
         WHERE m.discussion_id = ?1 AND m.origin_contact_id IS NOT NULL
           AND m.origin_contact_id != 'unknown-origin'",
    )?;
    let rows = stmt.query_map(params![discussion_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// KT-2369 — the messages of `discussion_id` its host relayed for another
/// member, with the host's name: stored under a name other than the host's own
/// (`relayed_author` never gives it).
pub fn list_relayed_messages(
    conn: &Connection,
    discussion_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, c.pseudo FROM messages m
         JOIN discussions d ON d.id = m.discussion_id
         JOIN contacts c ON c.id = m.origin_contact_id
         WHERE m.discussion_id = ?1 AND d.shared_host_contact_id = m.origin_contact_id
           AND COALESCE(m.author_pseudo, '') != c.pseudo",
    )?;
    let rows = stmt.query_map(params![discussion_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// KT-2369 — the messages of `discussion_id` older than 0.15.4 in a shared
/// discussion: who wrote them cannot be told, so none is edited.
pub fn list_unknown_origin_messages(conn: &Connection, discussion_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT id FROM messages WHERE discussion_id = ?1 AND origin_contact_id = ?2")?;
    let rows = stmt.query_map(params![discussion_id, UNKNOWN_ORIGIN], |row| {
        row.get::<_, String>(0)
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// KT-2369 — note that `message_id` did not reach `contact_id`, and why
/// (KT-2409); true the first time, and the one time a stated reason replaces
/// the default `not_member`. Never back, so a contact cannot toggle it.
pub fn record_undelivered(
    conn: &Connection,
    message_id: &str,
    contact_id: &str,
    pseudo: &str,
    reason: crate::models::DeliveryRefusal,
) -> Result<bool> {
    let written = conn.execute(
        "INSERT INTO message_undelivered (message_id, contact_id, pseudo, created_at, reason)
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (message_id, contact_id)
         DO UPDATE SET reason = excluded.reason
         WHERE reason = 'not_member' AND excluded.reason != 'not_member'",
        params![
            message_id,
            contact_id,
            pseudo,
            Utc::now().to_rfc3339(),
            reason.as_str()
        ],
    )?;
    Ok(written > 0)
}

/// KT-2409 — among the members each message of `discussion_id` did not reach,
/// those that gave `reason`.
pub fn list_refused_for(
    conn: &Connection,
    discussion_id: &str,
    reason: crate::models::DeliveryRefusal,
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    let mut stmt = conn.prepare(
        "SELECT u.message_id, u.pseudo FROM message_undelivered u
         JOIN messages m ON m.id = u.message_id
         WHERE m.discussion_id = ?1 AND u.reason = ?2 ORDER BY u.created_at, u.pseudo",
    )?;
    let rows = stmt.query_map(params![discussion_id, reason.as_str()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut refused = std::collections::HashMap::<String, Vec<String>>::new();
    for row in rows {
        let (message_id, pseudo) = row?;
        refused.entry(message_id).or_default().push(pseudo);
    }
    Ok(refused)
}

/// KT-2369 — the members each message of `discussion_id` did not reach.
pub fn list_undelivered(
    conn: &Connection,
    discussion_id: &str,
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    let mut stmt = conn.prepare(
        "SELECT u.message_id, u.pseudo FROM message_undelivered u
         JOIN messages m ON m.id = u.message_id
         WHERE m.discussion_id = ?1 ORDER BY u.created_at, u.pseudo",
    )?;
    let rows = stmt.query_map(params![discussion_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut undelivered = std::collections::HashMap::<String, Vec<String>>::new();
    for row in rows {
        let (message_id, pseudo) = row?;
        undelivered.entry(message_id).or_default().push(pseudo);
    }
    Ok(undelivered)
}

/// Create the mirror of a shared discussion with its host as only member.
/// An existing row is never taken for that host's copy unless it is one:
/// a row this instance hosts, or a copy received from another contact, is
/// refused when `adopt_unbound` is set (an explicit join through that host),
/// and kept as it is otherwise. A copy of that same host that lost its member
/// list gets it back.
pub fn ensure_mirror_with_host(
    conn: &Connection,
    shared_id: &str,
    title: &str,
    from_pseudo: &str,
    host_contact_id: &str,
    adopt_unbound: bool,
    settings: &MirrorSettings,
) -> Result<String> {
    if let Some(disc_id) = find_discussion_by_shared_id(conn, shared_id)? {
        if adopt_unbound {
            // KT-2369 — a remote join never widens a share: only a copy of this
            // very host is bound, and only to it.
            if shared_host(conn, &disc_id)?.as_deref() != Some(host_contact_id) {
                anyhow::bail!(NOT_A_COPY_OF_THIS_HOST);
            }
            if get_discussion(conn, &disc_id)?.is_some_and(|d| d.shared_with.is_empty()) {
                update_discussion_sharing(
                    conn,
                    &disc_id,
                    shared_id,
                    &[host_contact_id.to_owned()],
                )?;
            }
        }
        return Ok(disc_id);
    }
    let disc_id = ensure_mirror_by_shared_id(conn, shared_id, title, from_pseudo, settings)?;
    update_discussion_sharing(conn, &disc_id, shared_id, &[host_contact_id.to_owned()])?;
    conn.execute(
        "UPDATE discussions SET shared_host_contact_id = ?1 WHERE id = ?2",
        params![host_contact_id, disc_id],
    )?;
    Ok(disc_id)
}

/// What a join reads when the discussion it names is hosted here, or is a
/// copy received from another contact.
pub const NOT_A_COPY_OF_THIS_HOST: &str =
    "This discussion is not a copy received from that contact: it is not joined through it";

/// KT-2369 — the host of a copy made before Kronn recorded hosts (migration
/// 323), when its title did not tell which contact it came from. Such a copy
/// is neither shared further nor announced.
pub const HOST_UNKNOWN: &str = "host-unknown";

/// KT-2401 — the members a discussion hosted here was shared with that have
/// not received it yet.
pub fn share_pending(conn: &Connection, discussion_id: &str) -> Result<Vec<String>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT share_pending_json FROM discussions WHERE id = ?1",
            params![discussion_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(json
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

/// KT-2401 — add members a share has not reached yet, and drop those it reached
/// or that left.
pub fn update_share_pending(
    conn: &Connection,
    discussion_id: &str,
    add: &[String],
    remove: &[String],
) -> Result<()> {
    let mut pending = share_pending(conn, discussion_id)?;
    for member in add {
        if !pending.contains(member) {
            pending.push(member.clone());
        }
    }
    pending.retain(|member| !remove.contains(member));
    conn.execute(
        "UPDATE discussions SET share_pending_json = ?1 WHERE id = ?2",
        params![serde_json::to_string(&pending)?, discussion_id],
    )?;
    for member in add {
        let dropped = trim_pending_shares(conn, member, MAX_PENDING_SHARES)?;
        if dropped > 0 {
            tracing::warn!(
                dropped,
                "Oldest pending shares dropped at the per-contact limit"
            );
        }
    }
    Ok(())
}

const MAX_PENDING_SHARES: i64 = 100;

/// Drop the oldest entries, or all entries when a contact goes away.
/// Removing one member preserves the others waiting on the same discussion.
pub(super) fn trim_pending_shares(conn: &Connection, contact_id: &str, keep: i64) -> Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT id FROM discussions
         WHERE share_pending_json != '[]'
           AND EXISTS (SELECT 1 FROM json_each(share_pending_json) WHERE value = ?1)
         ORDER BY updated_at DESC, rowid DESC LIMIT -1 OFFSET ?2",
    )?;
    let ids = stmt
        .query_map(params![contact_id, keep], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let remove = [contact_id.to_owned()];
    for id in &ids {
        update_share_pending(conn, id, &[], &remove)?;
    }
    Ok(ids.len())
}

/// KT-2401 — return only the most recent pending shares, even for an old
/// database with a backlog above the current limit.
pub fn pending_shares_for(conn: &Connection, contact_id: &str) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT shared_id, title FROM discussions
         WHERE shared_id IS NOT NULL AND shared_host_contact_id IS NULL
           AND share_pending_json != '[]'
           AND EXISTS (SELECT 1 FROM json_each(share_pending_json) WHERE value = ?1)
           AND EXISTS (SELECT 1 FROM json_each(shared_with_json) WHERE value = ?1)
         ORDER BY updated_at DESC, rowid DESC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![contact_id, MAX_PENDING_SHARES], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    // Keep the newest entries at the cap, then deliver them oldest first.
    let mut pending = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    pending.reverse();
    Ok(pending)
}

/// KT-2401 — the share of `shared_id` reached `contact_id`.
pub fn share_delivered(conn: &Connection, shared_id: &str, contact_id: &str) -> Result<()> {
    if let Some(discussion_id) = find_discussion_by_shared_id(conn, shared_id)? {
        update_share_pending(conn, &discussion_id, &[], &[contact_id.to_owned()])?;
    }
    Ok(())
}

/// KT-2371 — the contact a discussion was received from, if it is a copy.
pub fn shared_host(conn: &Connection, discussion_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT shared_host_contact_id FROM discussions WHERE id = ?1",
            params![discussion_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Update shared_id and shared_with for a discussion.
pub fn update_discussion_sharing(
    conn: &Connection,
    discussion_id: &str,
    shared_id: &str,
    shared_with: &[String],
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE discussions SET shared_id = ?1, shared_with_json = ?2, updated_at = ?3 WHERE id = ?4",
        params![shared_id, serde_json::to_string(shared_with)?, Utc::now().to_rfc3339(), discussion_id],
    )?;
    Ok(affected > 0)
}

#[derive(Debug)]
pub enum TombstoneMessageError {
    NotFound,
    DispatchInProgress,
    Immutable,
    Other(anyhow::Error),
}

impl std::fmt::Display for TombstoneMessageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(formatter, "message not found"),
            Self::DispatchInProgress => write!(formatter, "message still has an active dispatch"),
            Self::Immutable => write!(
                formatter,
                "execution context cards are immutable and cannot be deleted"
            ),
            Self::Other(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for TombstoneMessageError {}

impl From<anyhow::Error> for TombstoneMessageError {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error)
    }
}

impl From<rusqlite::Error> for TombstoneMessageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Other(error.into())
    }
}

/// Remove a message's payload without removing its position from history.
///
/// The stable marker remains visible to humans and enters future agent context.
/// Message-scoped attachments and routing metadata are removed atomically with
/// the payload. Disk paths are returned for best-effort cleanup after commit.
pub fn tombstone_message(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> std::result::Result<Vec<String>, TombstoneMessageError> {
    let transaction = conn.unchecked_transaction()?;
    let (content, role) = transaction
        .query_row(
            "SELECT content, role FROM messages WHERE id = ?1 AND discussion_id = ?2",
            params![message_id, discussion_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
        .ok_or(TombstoneMessageError::NotFound)?;

    if content.starts_with("[kronn:message-deleted]") {
        transaction.commit()?;
        return Ok(Vec::new());
    }

    // The execution_context card is the durable, value-free provenance record
    // for a run's resolved variables. It must never be tombstoned so the audit
    // surface stays truthful for QP/QA/QE/WF alike. Scope the guard to the
    // System card so an ordinary message that merely starts with the reserved
    // text stays deletable.
    if role == "System" && content.starts_with("execution_context:") {
        return Err(TombstoneMessageError::Immutable);
    }

    let dispatch_active: bool = transaction.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM agent_dispatch_jobs
             WHERE trigger_message_id = ?1 AND status IN ('Pending', 'Running')
         )",
        [message_id],
        |row| row.get(0),
    )?;
    if dispatch_active {
        return Err(TombstoneMessageError::DispatchInProgress);
    }

    let disk_paths = {
        let mut statement = transaction.prepare(
            "SELECT disk_path FROM context_files
             WHERE discussion_id = ?1 AND message_id = ?2 AND disk_path IS NOT NULL",
        )?;
        let rows = statement.query_map(params![discussion_id, message_id], |row| {
            row.get::<_, String>(0)
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    transaction.execute(
        "DELETE FROM context_files WHERE discussion_id = ?1 AND message_id = ?2",
        params![discussion_id, message_id],
    )?;
    transaction.execute(
        "DELETE FROM message_targets WHERE message_id = ?1",
        [message_id],
    )?;
    transaction.execute(
        "UPDATE messages
         SET content = ?1, tokens_used = 0, cost_usd = NULL, duration_ms = NULL,
             lint_report = NULL, target_agent = NULL
         WHERE id = ?2 AND discussion_id = ?3",
        params![DELETED_MESSAGE_CONTENT, message_id, discussion_id],
    )?;
    invalidate_summary_cache(&transaction, discussion_id)?;
    update_discussion_timestamp(&transaction, discussion_id)?;
    transaction.commit()?;
    Ok(disk_paths)
}

pub fn delete_dispatch_reply_messages(
    conn: &Connection,
    discussion_id: &str,
    dispatch_job_id: &str,
) -> Result<u64> {
    let affected = conn.execute(
        "DELETE FROM messages
         WHERE discussion_id = ?1
           AND agent_dispatch_job_id = ?2
           AND role IN ('Agent', 'System')",
        params![discussion_id, dispatch_job_id],
    )?;

    conn.execute(
        "UPDATE discussions SET message_count = (
            SELECT COUNT(*) FROM messages WHERE discussion_id = ?1
         ) WHERE id = ?1",
        params![discussion_id],
    )?;

    update_discussion_timestamp(conn, discussion_id)?;
    Ok(affected as u64)
}

#[derive(Debug)]
pub enum ReviseMessageError {
    NotFound,
    Conflict { current_revision: String },
    IdempotencyConflict,
    DispatchInProgress,
    Other(anyhow::Error),
}

impl std::fmt::Display for ReviseMessageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(formatter, "message not found"),
            Self::Conflict { .. } => write!(formatter, "message revision conflict"),
            Self::IdempotencyConflict => write!(formatter, "idempotency key reused divergently"),
            Self::DispatchInProgress => write!(formatter, "an agent dispatch is already active"),
            Self::Other(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ReviseMessageError {}

impl From<anyhow::Error> for ReviseMessageError {
    fn from(error: anyhow::Error) -> Self {
        Self::Other(error)
    }
}

impl From<rusqlite::Error> for ReviseMessageError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Other(error.into())
    }
}

#[derive(Debug)]
pub struct ReviseMessageOutcome {
    pub receipt: MessageRevisionReceipt,
    pub event: MessageRevisionEvent,
    /// Present only for the first request that atomically claimed a local job.
    pub claimed_dispatch: Option<crate::db::agent_dispatch::AgentDispatchJob>,
}

#[derive(Debug)]
pub struct ReviseMessageParams<'a> {
    pub discussion_id: &'a str,
    pub message_id: &'a str,
    pub content: &'a str,
    pub expected_revision: &'a str,
    pub idempotency_key: &'a str,
    pub targets: &'a [MessageTarget],
    pub dispatches: &'a [UserDispatchSpec<'a>],
}

pub fn content_hash(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn revisions_match(stored: &str, expected: &str) -> bool {
    stored == expected
        || chrono::DateTime::parse_from_rfc3339(stored)
            .ok()
            .zip(chrono::DateTime::parse_from_rfc3339(expected).ok())
            .is_some_and(|(stored, expected)| stored == expected)
}

fn map_revision_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRevisionEvent> {
    let target_agent_json: Option<String> = row.get(7)?;
    Ok(MessageRevisionEvent {
        id: row.get(0)?,
        discussion_id: row.get(1)?,
        target_message_id: row.get(2)?,
        previous_content_hash: row.get(3)?,
        expected_revision: row.get(4)?,
        revision: row.get(5)?,
        content: row.get(6)?,
        target_agent: target_agent_json
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        7,
                        rusqlite::types::Type::Text,
                        error.into(),
                    )
                })
            })
            .transpose()?,
        idempotency_key: row.get(8)?,
        sort_order: row.get(9)?,
        dispatch_job_id: row.get(10)?,
        created_at: parse_dt(row.get(11)?),
    })
}

const REVISION_EVENT_COLUMNS: &str = "id, discussion_id, target_message_id,
    previous_content_hash, expected_revision, revision, content,
    target_agent_json, idempotency_key, sort_order, dispatch_job_id, created_at";

pub fn get_revision_event_by_idempotency_key(
    conn: &Connection,
    idempotency_key: &str,
) -> Result<Option<MessageRevisionEvent>> {
    conn.query_row(
        &format!(
            "SELECT {REVISION_EVENT_COLUMNS}
             FROM message_revision_events WHERE idempotency_key = ?1"
        ),
        [idempotency_key],
        map_revision_event,
    )
    .optional()
    .map_err(Into::into)
}

/// Replace the last User turn and create its resend obligation in one SQLite
/// transaction. Trailing Agent/System rows are copied to `message_tombstones`
/// before being removed from the live projection; their original sequence is
/// therefore auditable while all existing transcript readers remain clean.
pub fn revise_message_with_dispatch(
    conn: &Connection,
    request: ReviseMessageParams<'_>,
) -> std::result::Result<ReviseMessageOutcome, ReviseMessageError> {
    revise_message_with_dispatch_limits(conn, request, None)
}

pub fn revise_message_with_dispatch_limits(
    conn: &Connection,
    request: ReviseMessageParams<'_>,
    limits: Option<&str>,
) -> std::result::Result<ReviseMessageOutcome, ReviseMessageError> {
    let masked = crate::db::assistant_conversations::mask_for_discussion(
        conn,
        request.discussion_id,
        request.content,
    )
    .map_err(ReviseMessageError::Other)?;
    let request = ReviseMessageParams {
        content: &masked,
        ..request
    };
    let transaction = conn.unchecked_transaction()?;

    if let Some(existing) =
        get_revision_event_by_idempotency_key(&transaction, request.idempotency_key)?
    {
        if existing.discussion_id != request.discussion_id
            || existing.target_message_id != request.message_id
            || !revisions_match(&existing.expected_revision, request.expected_revision)
            || existing.content != request.content
            || existing.target_agent.as_ref()
                != request.targets.first().map(|target| &target.agent_type)
            || list_message_targets(&transaction, request.message_id)? != request.targets
        {
            return Err(ReviseMessageError::IdempotencyConflict);
        }
        let receipt = MessageRevisionReceipt {
            event_id: existing.id.clone(),
            message_id: existing.target_message_id.clone(),
            revision: existing.revision.clone(),
            sort_order: existing.sort_order,
            duplicate: true,
            dispatch_job_id: existing.dispatch_job_id.clone(),
            dropped_targets: 0,
        };
        transaction.commit()?;
        return Ok(ReviseMessageOutcome {
            receipt,
            event: existing,
            claimed_dispatch: None,
        });
    }

    if crate::db::agent_dispatch::has_active_for_discussion(&transaction, request.discussion_id)? {
        return Err(ReviseMessageError::DispatchInProgress);
    }

    let target = transaction
        .query_row(
            "SELECT content, timestamp, sort_order, role
             FROM messages
             WHERE id = ?1 AND discussion_id = ?2",
            params![request.message_id, request.discussion_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .ok_or(ReviseMessageError::NotFound)?;

    let has_later_user: bool = transaction.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM messages
             WHERE discussion_id = ?1 AND role = 'User' AND sort_order > ?2
         )",
        params![request.discussion_id, target.2],
        |row| row.get(0),
    )?;
    if target.3 != "User" || has_later_user {
        return Err(ReviseMessageError::NotFound);
    }
    if !revisions_match(&target.1, request.expected_revision) {
        return Err(ReviseMessageError::Conflict {
            current_revision: target.1,
        });
    }

    let event_id = uuid::Uuid::new_v4().to_string();
    let revision = Utc::now().to_rfc3339();
    let previous_content_hash = content_hash(&target.0);
    let event_sort_order: i64 = transaction.query_row(
        "UPDATE discussions
         SET next_message_seq = next_message_seq + 1
         WHERE id = ?1
         RETURNING next_message_seq - 1",
        [request.discussion_id],
        |row| row.get(0),
    )?;

    transaction.execute(
        "INSERT INTO message_tombstones (
             id, discussion_id, role, content, agent_type, timestamp, sort_order,
             tokens_used, auth_mode, model_tier, cost_usd, author_pseudo,
             author_avatar_email, source_msg_id, duration_ms, lint_report, model,
             received_at, recovered_partial, agent_run_succeeded,
             agent_dispatch_job_id, revision_event_id, tombstoned_at
         )
         SELECT id, discussion_id, role, content, agent_type, timestamp, sort_order,
                tokens_used, auth_mode, model_tier, cost_usd, author_pseudo,
                author_avatar_email, source_msg_id, duration_ms, lint_report, model,
                received_at, recovered_partial, agent_run_succeeded,
                agent_dispatch_job_id, ?3, ?4
         FROM messages
         WHERE discussion_id = ?1 AND sort_order > ?2
           AND role IN ('Agent', 'System')",
        params![request.discussion_id, target.2, event_id, revision,],
    )?;
    transaction.execute(
        "DELETE FROM messages
         WHERE discussion_id = ?1 AND sort_order > ?2
           AND role IN ('Agent', 'System')",
        params![request.discussion_id, target.2],
    )?;

    let updated = transaction.execute(
        "UPDATE messages
         SET content = ?1, timestamp = ?2
         WHERE id = ?3 AND discussion_id = ?4 AND timestamp = ?5",
        params![
            request.content,
            revision,
            request.message_id,
            request.discussion_id,
            target.1,
        ],
    )?;
    if updated != 1 {
        let current_revision = transaction
            .query_row(
                "SELECT timestamp FROM messages WHERE id = ?1",
                [request.message_id],
                |row| row.get(0),
            )
            .unwrap_or_default();
        return Err(ReviseMessageError::Conflict { current_revision });
    }
    replace_message_targets(&transaction, request.message_id, request.targets)?;

    let target_agent_json = request
        .targets
        .first()
        .map(|target| serde_json::to_string(&target.agent_type))
        .transpose()
        .map_err(anyhow::Error::from)?;
    let mut claimed_dispatch = None;
    let dispatch_job_id = if !request.dispatches.is_empty() {
        let prefix = format!("revision:{}", request.idempotency_key);
        for dispatch in request.dispatches {
            let (dedupe_key, connection_id) = human_turn_dispatch(&prefix, dispatch);
            crate::db::agent_dispatch::enqueue_with_connection(
                &transaction,
                crate::db::agent_dispatch::NewAgentDispatchJob {
                    id: dispatch.job_id,
                    discussion_id: request.discussion_id,
                    trigger_message_id: request.message_id,
                    trigger_sort_order: target.2,
                    dedupe_key: &dedupe_key,
                    agent_override: dispatch.agent_override,
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
                connection_id,
            )?;
        }
        claimed_dispatch = crate::db::agent_dispatch::claim_with_limits(
            &transaction,
            request.dispatches[0].job_id,
            limits,
        )?;
        let still_awaiting = crate::db::agent_dispatch::has_active_for_discussion(
            &transaction,
            request.discussion_id,
        )?;
        crate::db::discussions::set_awaiting_agent(
            &transaction,
            request.discussion_id,
            still_awaiting,
        )?;
        Some(request.dispatches[0].job_id.to_string())
    } else {
        crate::db::discussions::set_awaiting_agent(&transaction, request.discussion_id, false)?;
        None
    };

    transaction.execute(
        "INSERT INTO message_revision_events (
             id, discussion_id, target_message_id, previous_content_hash,
             expected_revision, revision, content, target_agent_json,
             idempotency_key, sort_order, dispatch_job_id, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?6)",
        params![
            event_id,
            request.discussion_id,
            request.message_id,
            previous_content_hash,
            request.expected_revision,
            revision,
            request.content,
            target_agent_json,
            request.idempotency_key,
            event_sort_order,
            dispatch_job_id,
        ],
    )?;

    transaction.execute(
        "UPDATE discussions SET message_count = (
             SELECT COUNT(*) FROM messages WHERE discussion_id = ?1
         ) WHERE id = ?1",
        [request.discussion_id],
    )?;
    invalidate_summary_cache(&transaction, request.discussion_id)?;
    update_discussion_timestamp(&transaction, request.discussion_id)?;
    transaction.commit()?;

    let event = MessageRevisionEvent {
        id: event_id.clone(),
        discussion_id: request.discussion_id.to_string(),
        target_message_id: request.message_id.to_string(),
        previous_content_hash,
        expected_revision: request.expected_revision.to_string(),
        revision: revision.clone(),
        content: request.content.to_string(),
        target_agent: request
            .targets
            .first()
            .map(|target| target.agent_type.clone()),
        idempotency_key: request.idempotency_key.to_string(),
        sort_order: event_sort_order,
        dispatch_job_id: dispatch_job_id.clone(),
        created_at: parse_dt(revision.clone()),
    };
    Ok(ReviseMessageOutcome {
        receipt: MessageRevisionReceipt {
            event_id,
            message_id: request.message_id.to_string(),
            revision,
            sort_order: event_sort_order,
            duplicate: false,
            dispatch_job_id,
            dropped_targets: 0,
        },
        event,
        claimed_dispatch,
    })
}

/// Apply a revision received from a trusted shared-discussion peer. The wire
/// CAS uses the previous content hash rather than the sender's timestamp
/// representation, so mirrors with millisecond-normalized timestamps still
/// converge safely. Returns `false` for an idempotent duplicate or a divergent
/// local projection; callers only relay newly-applied events.
pub fn apply_remote_message_revision(
    conn: &Connection,
    event: &MessageRevisionEvent,
    from_contact: &str,
) -> Result<bool> {
    let legacy_targets = event
        .target_agent
        .iter()
        .cloned()
        .map(MessageTarget::agent)
        .collect::<Vec<_>>();
    apply_remote_message_revision_with_targets(conn, event, &legacy_targets, from_contact)
}

/// Apply a revision `from_contact` made of a message it delivered. The replies
/// it drops after that message are its own only (KT-2369): a reply written
/// here, or delivered by another member, stays.
pub fn apply_remote_message_revision_with_targets(
    conn: &Connection,
    event: &MessageRevisionEvent,
    targets: &[MessageTarget],
    from_contact: &str,
) -> Result<bool> {
    let mut masked = event.clone();
    masked.content = crate::db::assistant_conversations::mask_for_discussion(
        conn,
        &event.discussion_id,
        &event.content,
    )?;
    let event = &masked;
    let transaction = conn.unchecked_transaction()?;
    if get_revision_event_by_idempotency_key(&transaction, &event.idempotency_key)?.is_some() {
        return Ok(false);
    }

    let Some((current_content, target_sort_order, channel)) = transaction
        .query_row(
            "SELECT content, sort_order, channel FROM messages
             WHERE id = ?1 AND discussion_id = ?2 AND role = 'User'",
            params![event.target_message_id, event.discussion_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(false);
    };
    if content_hash(&current_content) != event.previous_content_hash {
        return Ok(false);
    }
    // The event uses the existing wire contract; the target's persisted
    // channel decides its semantics, never an untrusted wire target list.
    let is_note = channel == "note";

    let local_sort_order: i64 = transaction.query_row(
        "UPDATE discussions
         SET next_message_seq = next_message_seq + 1
         WHERE id = ?1
         RETURNING next_message_seq - 1",
        [&event.discussion_id],
        |row| row.get(0),
    )?;
    if is_note {
        // A correction to a note has no conversation projection to discard.
        // Keep its written-at date, routing and the main-thread summary intact.
        transaction.execute(
            "UPDATE messages SET content = ?1 WHERE id = ?2 AND discussion_id = ?3",
            params![event.content, event.target_message_id, event.discussion_id],
        )?;
    } else {
        transaction.execute(
            "INSERT INTO message_tombstones (
             id, discussion_id, role, content, agent_type, timestamp, sort_order,
             tokens_used, auth_mode, model_tier, cost_usd, author_pseudo,
             author_avatar_email, source_msg_id, duration_ms, lint_report, model,
             received_at, recovered_partial, agent_run_succeeded,
             agent_dispatch_job_id, revision_event_id, tombstoned_at
         )
         SELECT id, discussion_id, role, content, agent_type, timestamp, sort_order,
                tokens_used, auth_mode, model_tier, cost_usd, author_pseudo,
                author_avatar_email, source_msg_id, duration_ms, lint_report, model,
                received_at, recovered_partial, agent_run_succeeded,
                agent_dispatch_job_id, ?3, ?4
         FROM messages
         WHERE discussion_id = ?1 AND sort_order > ?2
           AND role IN ('Agent', 'System') AND origin_contact_id = ?5",
            params![
                event.discussion_id,
                target_sort_order,
                event.id,
                event.revision,
                from_contact,
            ],
        )?;
        transaction.execute(
            "DELETE FROM messages
         WHERE discussion_id = ?1 AND sort_order > ?2
           AND role IN ('Agent', 'System') AND origin_contact_id = ?3",
            params![event.discussion_id, target_sort_order, from_contact],
        )?;
        transaction.execute(
            "UPDATE messages SET content = ?1, timestamp = ?2
         WHERE id = ?3 AND discussion_id = ?4",
            params![
                event.content,
                event.revision,
                event.target_message_id,
                event.discussion_id,
            ],
        )?;
        replace_message_targets(&transaction, &event.target_message_id, targets)?;
    }
    let target_agent_json = if is_note {
        None
    } else {
        event
            .target_agent
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
    };
    transaction.execute(
        "INSERT INTO message_revision_events (
             id, discussion_id, target_message_id, previous_content_hash,
             expected_revision, revision, content, target_agent_json,
             idempotency_key, sort_order, dispatch_job_id, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11)",
        params![
            event.id,
            event.discussion_id,
            event.target_message_id,
            event.previous_content_hash,
            event.expected_revision,
            event.revision,
            event.content,
            target_agent_json,
            event.idempotency_key,
            local_sort_order,
            event.created_at.to_rfc3339(),
        ],
    )?;
    if !is_note {
        transaction.execute(
            "UPDATE discussions SET message_count = (
                 SELECT COUNT(*) FROM messages WHERE discussion_id = ?1
             ) WHERE id = ?1",
            [&event.discussion_id],
        )?;
        invalidate_summary_cache(&transaction, &event.discussion_id)?;
        update_discussion_timestamp(&transaction, &event.discussion_id)?;
    }
    transaction.commit()?;
    Ok(true)
}

pub fn list_revision_events_after(
    conn: &Connection,
    discussion_id: &str,
    since_timestamp_millis: i64,
) -> Result<Vec<MessageRevisionEvent>> {
    let mut statement = conn.prepare(&format!(
        "SELECT {REVISION_EVENT_COLUMNS}
         FROM message_revision_events
         WHERE discussion_id = ?1
           AND unixepoch(created_at, 'subsec') * 1000 > ?2
         ORDER BY sort_order"
    ))?;
    let rows = statement.query_map(
        params![discussion_id, since_timestamp_millis],
        map_revision_event,
    )?;
    Ok(rows.filter_map(|row| row.ok()).collect())
}

/// Save a conversation summary cache for a discussion.
pub fn update_summary_cache(
    conn: &Connection,
    discussion_id: &str,
    summary: &str,
    up_to_msg_idx: u32,
) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET summary_cache = ?1, summary_up_to_msg_idx = ?2 WHERE id = ?3",
        params![summary, up_to_msg_idx, discussion_id],
    )?;
    Ok(())
}

/// Invalidate summary cache (e.g., when messages are edited or deleted).
pub fn invalidate_summary_cache(conn: &Connection, discussion_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET summary_cache = NULL, summary_up_to_msg_idx = NULL WHERE id = ?1",
        params![discussion_id],
    )?;
    // Also drop every ranged summary so the agent's next disc_summarize
    // call doesn't hand back a now-stale slice.
    conn.execute(
        "DELETE FROM disc_summary_ranges WHERE discussion_id = ?1",
        params![discussion_id],
    )?;
    Ok(())
}

/// Increment the per-disc tool-call counter. Called from each
/// `disc_introspection` endpoint. Best-effort: a write error is logged
/// but doesn't fail the user-facing tool call.
pub fn bump_introspection_count(conn: &Connection, discussion_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE discussions SET introspection_call_count = introspection_call_count + 1 WHERE id = ?1",
        params![discussion_id],
    )?;
    Ok(())
}

/// Lookup a cached ranged summary for `(disc_id, from_idx, to_idx)`.
/// Returns `(summary, tokens_used)` on hit, `None` on miss.
pub fn get_ranged_summary(
    conn: &Connection,
    discussion_id: &str,
    from_idx: u32,
    to_idx: u32,
) -> Result<Option<(String, u64)>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT summary, tokens_used FROM disc_summary_ranges
         WHERE discussion_id = ?1 AND from_idx = ?2 AND to_idx = ?3",
            params![discussion_id, from_idx, to_idx],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.map(|(s, t)| (s, t as u64)))
}

/// Persist a generated ranged summary. Replaces an existing entry for
/// the same `(disc, from, to)` triple (UPSERT via REPLACE) so an explicit
/// `force_refresh: true` overwrite works without an extra DELETE.
pub fn upsert_ranged_summary(
    conn: &Connection,
    discussion_id: &str,
    from_idx: u32,
    to_idx: u32,
    summary: &str,
    tokens_used: u64,
    model_name: Option<&str>,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO disc_summary_ranges
            (discussion_id, from_idx, to_idx, summary, tokens_used, model_name, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            discussion_id,
            from_idx,
            to_idx,
            summary,
            tokens_used as i64,
            model_name,
            chrono::Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn update_message_tokens(
    conn: &Connection,
    message_id: &str,
    tokens_used: u64,
    auth_mode: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE messages SET tokens_used = ?1, auth_mode = ?2 WHERE id = ?3",
        params![tokens_used as i64, auth_mode, message_id],
    )?;
    Ok(())
}

/// KT-1201 — the joined CLI an AGENT-written short alias (`@claude`) names: the
/// CLI of that provider that wrote the turn being answered, else the only
/// joined CLI of that provider unless the provider is the room's own agent.
/// `None` keeps the native meaning (punctual spawn or discussion agent).
/// Human-composed mentions never go through this: KT-211 keeps them literal.
pub fn agent_alias_cli_target(
    provider: &AgentType,
    reply_author: Option<&MessageTarget>,
    joined_cli: &[MessageTarget],
    room_agent: &AgentType,
) -> Option<MessageTarget> {
    if let Some(author) = reply_author
        .filter(|author| author.kind == MessageTargetKind::Cli && &author.agent_type == provider)
    {
        return Some(author.clone());
    }
    if provider == room_agent {
        return None;
    }
    let mut same_provider = joined_cli
        .iter()
        .filter(|target| &target.agent_type == provider);
    match (same_provider.next(), same_provider.next()) {
        (Some(only), None) => Some(only.clone()),
        _ => None,
    }
}

/// Every joined, non-workflow CLI session of a discussion as a typed target.
pub fn joined_cli_targets(conn: &Connection, discussion_id: &str) -> Result<Vec<MessageTarget>> {
    Ok(
        crate::db::discussion_sessions::list_participant_views(conn, discussion_id)?
            .into_iter()
            .filter(|view| view.workflow_step.is_none())
            .filter_map(|view| session_cli_target(&view.agent_type, view.id))
            .collect(),
    )
}

/// A joined session as a typed CLI target, or `None` when the bridge could not
/// identify its provider (it joins as `Unknown`): such a peer cannot be addressed
/// by type, and it must not make the whole room unreadable.
pub fn session_cli_target(agent_type: &str, session_pk: i64) -> Option<MessageTarget> {
    match parse_agent_type(agent_type) {
        Ok(agent) => Some(MessageTarget::cli(agent, session_pk)),
        Err(_) => {
            tracing::warn!(
                session_pk,
                agent_type,
                "joined session has an unrecognised agent type; it is not addressable as a CLI target"
            );
            None
        }
    }
}

pub fn parse_agent_type(s: &str) -> rusqlite::Result<AgentType> {
    Ok(match s {
        "ClaudeCode" => AgentType::ClaudeCode,
        "Codex" => AgentType::Codex,
        "OpenCode" => AgentType::OpenCode,
        "Vibe" => AgentType::Vibe,
        "GeminiCli" => AgentType::GeminiCli,
        "Kiro" => AgentType::Kiro,
        "CopilotCli" => AgentType::CopilotCli,
        "Ollama" => AgentType::Ollama,
        "LiteLlm" => AgentType::LiteLlm,
        "Nvidia" => AgentType::Nvidia,
        "Custom" => AgentType::Custom,
        _ => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                "unknown persisted agent type".into(),
            ));
        }
    })
}

pub fn format_agent_type(a: &AgentType) -> String {
    match a {
        AgentType::ClaudeCode => "ClaudeCode".into(),
        AgentType::Codex => "Codex".into(),
        AgentType::OpenCode => "OpenCode".into(),
        AgentType::Vibe => "Vibe".into(),
        AgentType::GeminiCli => "GeminiCli".into(),
        AgentType::Kiro => "Kiro".into(),
        AgentType::CopilotCli => "CopilotCli".into(),
        AgentType::Ollama => "Ollama".into(),
        AgentType::LiteLlm => "LiteLlm".into(),
        AgentType::Nvidia => "Nvidia".into(),
        AgentType::Custom => "Custom".into(),
    }
}

fn parse_model_tier(s: &str) -> ModelTier {
    match s {
        "economy" => ModelTier::Economy,
        "reasoning" => ModelTier::Reasoning,
        _ => ModelTier::Default,
    }
}

fn format_model_tier(t: &ModelTier) -> &'static str {
    match t {
        ModelTier::Economy => "economy",
        ModelTier::Default => "default",
        ModelTier::Reasoning => "reasoning",
    }
}

fn parse_summary_strategy(s: &str) -> crate::models::SummaryStrategy {
    match s {
        "Off" => crate::models::SummaryStrategy::Off,
        // `OnDemand`, the pre-0.13.0 `Auto` rows, and any value a future
        // variant might add all land here: summarise only when asked.
        _ => crate::models::SummaryStrategy::OnDemand,
    }
}

fn format_summary_strategy(s: crate::models::SummaryStrategy) -> &'static str {
    match s {
        crate::models::SummaryStrategy::OnDemand => "OnDemand",
        crate::models::SummaryStrategy::Off => "Off",
    }
}

fn parse_role(s: &str) -> MessageRole {
    match s {
        "User" => MessageRole::User,
        "Agent" => MessageRole::Agent,
        "System" => MessageRole::System,
        _ => MessageRole::System,
    }
}

fn format_role(r: &MessageRole) -> &'static str {
    match r {
        MessageRole::User => "User",
        MessageRole::Agent => "Agent",
        MessageRole::System => "System",
    }
}

fn parse_message_channel(value: &str) -> crate::models::MessageChannel {
    match value {
        "note" => crate::models::MessageChannel::Note,
        _ => crate::models::MessageChannel::Main,
    }
}

fn format_message_channel(channel: crate::models::MessageChannel) -> &'static str {
    match channel {
        crate::models::MessageChannel::Main => "main",
        crate::models::MessageChannel::Note => "note",
    }
}

// ═══════════════════════════════════════════════════════════════════════════════
// Context Files CRUD
// ═══════════════════════════════════════════════════════════════════════════════

#[allow(clippy::too_many_arguments)]
pub fn insert_context_file(
    conn: &Connection,
    id: &str,
    discussion_id: &str,
    filename: &str,
    mime_type: &str,
    original_size: u64,
    extracted_text: &str,
    disk_path: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO context_files (id, discussion_id, filename, mime_type, original_size, extracted_text, extracted_size, disk_path)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![id, discussion_id, filename, mime_type, original_size as i64, extracted_text, extracted_text.len() as i64, disk_path],
    )?;
    Ok(())
}

/// Every context file row, for the whole-DB export (KT-1602). `disk_path` is
/// read so the exporter can find the bytes; it never reaches the archive.
pub fn list_context_file_records(
    conn: &Connection,
) -> Result<Vec<crate::models::db::ContextFileRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, discussion_id, filename, mime_type, original_size, extracted_text,
                extracted_size, message_id, extracted_from_asset_id, created_at, disk_path
         FROM context_files
         ORDER BY created_at, rowid",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(crate::models::db::ContextFileRecord {
            id: row.get(0)?,
            discussion_id: row.get(1)?,
            filename: row.get(2)?,
            mime_type: row.get(3)?,
            original_size: row.get::<_, i64>(4)?.max(0) as u64,
            extracted_text: row.get(5)?,
            extracted_size: row.get::<_, i64>(6)?.max(0) as u64,
            message_id: row.get(7)?,
            extracted_from_asset_id: row.get(8)?,
            created_at: row.get(9)?,
            has_blob: false,
            disk_path: row.get(10)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Restore a context file row verbatim (KT-1602). `disk_path` is where the
/// imported bytes were written here, not the exporter's. The asset a frame was
/// taken from is linked afterwards (`link_context_file_source`): it may come
/// later in the archive.
pub fn insert_context_file_record(
    conn: &Connection,
    record: &crate::models::db::ContextFileRecord,
    disk_path: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO context_files
         (id, discussion_id, filename, mime_type, original_size, extracted_text,
          extracted_size, disk_path, message_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            record.id,
            record.discussion_id,
            record.filename,
            record.mime_type,
            record.original_size as i64,
            record.extracted_text,
            record.extracted_size as i64,
            disk_path,
            record.message_id,
            record.created_at,
        ],
    )?;
    Ok(())
}

/// Point a restored picture at the clip it was taken from, when that clip was
/// restored too (otherwise the link stays empty rather than dangling).
pub fn link_context_file_source(
    conn: &Connection,
    file_id: &str,
    source_asset_id: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE context_files SET extracted_from_asset_id = ?2
         WHERE id = ?1 AND EXISTS (SELECT 1 FROM context_files WHERE id = ?2)",
        rusqlite::params![file_id, source_asset_id],
    )?;
    Ok(())
}

/// True if a context file with this id already exists locally. Idempotency
/// guard for the F8 federated-file fetch (the host's file_id is reused on the
/// peer, so a re-received FileAttached is a no-op).
pub fn context_file_exists(conn: &Connection, file_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) > 0 FROM context_files WHERE id = ?1",
        rusqlite::params![file_id],
        |row| row.get(0),
    )
}

// AI provenance is joined from the completed media job that actually produced
// the file. The scalar id lookup intentionally selects at most one job even if
// a damaged database contains duplicate references, so a context file can
// never be duplicated in list responses.
const CONTEXT_FILE_SELECT: &str =
    "SELECT cf.id, cf.discussion_id, cf.filename, cf.mime_type, cf.original_size,
            cf.extracted_size, cf.disk_path, cf.message_id, cf.created_at,
            mj.model, mj.prompt, cf.extracted_from_asset_id,
            mj.rendered_duration_ms, mj.cost_usd, mj.is_byok
     FROM context_files cf
     LEFT JOIN media_jobs mj ON mj.id = (
         SELECT source.id FROM media_jobs source
         WHERE source.context_file_id = cf.id AND source.status = 'completed'
         ORDER BY source.completed_at DESC, source.created_at DESC, source.id DESC
         LIMIT 1
     )";

/// Fetch a single context file by id (incl. `disk_path`). Used by the F8
/// `fetch-file` endpoint to stream a federated attachment's bytes to a peer.
pub fn get_context_file(
    conn: &Connection,
    file_id: &str,
) -> rusqlite::Result<Option<crate::models::ContextFile>> {
    let sql = format!("{CONTEXT_FILE_SELECT} WHERE cf.id = ?1");
    conn.query_row(&sql, rusqlite::params![file_id], map_context_file_row)
        .optional()
}

/// Insert a context file received from a peer (F8), pinned to a specific
/// message. Mirrors `insert_context_file` but sets `message_id` directly and
/// reuses the host's `file_id` so it dedups across instances. `extracted_text`
/// is empty — the binary lives on disk and the local agent reads it by path.
#[allow(clippy::too_many_arguments)]
pub fn insert_federated_context_file(
    conn: &Connection,
    id: &str,
    discussion_id: &str,
    message_id: &str,
    filename: &str,
    mime_type: &str,
    size: u64,
    disk_path: &str,
) -> anyhow::Result<()> {
    // A peer names the message: it must be one of this discussion's.
    if !message_in_discussion(conn, discussion_id, message_id)? {
        anyhow::bail!("message {message_id} is not in discussion {discussion_id}");
    }
    conn.execute(
        "INSERT INTO context_files (id, discussion_id, filename, mime_type, original_size, extracted_text, extracted_size, disk_path, message_id)
         VALUES (?1, ?2, ?3, ?4, ?5, '', 0, ?6, ?7)",
        rusqlite::params![id, discussion_id, filename, mime_type, size as i64, disk_path, message_id],
    )?;
    Ok(())
}

/// Whether `message_id` is a message of `discussion_id`.
pub fn message_in_discussion(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1 AND discussion_id = ?2)",
        rusqlite::params![message_id, discussion_id],
        |row| row.get(0),
    )
}

pub fn list_context_files(
    conn: &Connection,
    discussion_id: &str,
) -> rusqlite::Result<Vec<crate::models::ContextFile>> {
    let sql = format!("{CONTEXT_FILE_SELECT} WHERE cf.discussion_id = ?1 ORDER BY cf.created_at");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params![discussion_id], map_context_file_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rows)
}

/// Row → ContextFile mapper shared by the disc-wide and per-message list queries.
/// All SELECT the same column order: context file fields, then AI provenance.
fn map_context_file_row(row: &rusqlite::Row) -> rusqlite::Result<crate::models::ContextFile> {
    let ai_model: Option<String> = row.get(9)?;
    let ai_prompt: Option<String> = row.get(10)?;
    let ai_duration_ms: Option<i64> = row.get(12)?;
    let ai_cost_usd: Option<f64> = row.get(13)?;
    let ai_is_byok: Option<i64> = row.get(14)?;
    Ok(crate::models::ContextFile {
        id: row.get(0)?,
        discussion_id: row.get(1)?,
        filename: row.get(2)?,
        mime_type: row.get(3)?,
        original_size: row.get::<_, i64>(4).unwrap_or(0) as u64,
        extracted_size: row.get::<_, i64>(5).unwrap_or(0) as u64,
        disk_path: row.get(6)?,
        message_id: row.get(7)?,
        created_at: row
            .get::<_, String>(8)
            .map(|s| {
                chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S")
                    .unwrap_or_default()
                    .and_utc()
            })
            .unwrap_or_else(|_| Utc::now()),
        ai_generation: ai_model.zip(ai_prompt).map(|(model, prompt)| {
            crate::models::ContextFileAiGeneration {
                model,
                prompt,
                duration_ms: ai_duration_ms.and_then(|ms| u64::try_from(ms).ok()),
                cost_usd: ai_cost_usd,
                is_byok: ai_is_byok.unwrap_or(0) != 0,
            }
        }),
        extracted_from_asset_id: row.get(11)?,
    })
}

/// Files pinned to a single message (0.8.8). Used by the per-message bubble
/// render and the `disc_get_message` MCP tool so an agent navigating to an old
/// message knows what was attached to it.
pub fn list_context_files_for_message(
    conn: &Connection,
    message_id: &str,
) -> rusqlite::Result<Vec<crate::models::ContextFile>> {
    let sql = format!("{CONTEXT_FILE_SELECT} WHERE cf.message_id = ?1 ORDER BY cf.created_at");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params![message_id], map_context_file_row)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rows)
}

/// Files pinned to one message of one discussion. What agents read: a file
/// row naming another discussion's message is never shown with it.
pub fn list_context_files_for_message_in(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> rusqlite::Result<Vec<crate::models::ContextFile>> {
    let sql = format!(
        "{CONTEXT_FILE_SELECT} WHERE cf.message_id = ?1 AND cf.discussion_id = ?2 ORDER BY cf.created_at"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(
            rusqlite::params![message_id, discussion_id],
            map_context_file_row,
        )?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rows)
}

/// Pin every still-pending (message_id IS NULL) context file of a discussion to
/// a freshly-sent message, so they render in that message's bubble instead of
/// staying sticky in the composer. Returns the count linked. Idempotent for a
/// given send: a second call links nothing because the rows are no longer NULL.
/// Pins one file to one message, by id.
///
/// Generated assets go through here instead of being left pending: a file with
/// `message_id IS NULL` is understood everywhere as "uploaded, not sent yet",
/// so `link_pending_context_files_to_message` would hand a generated video to
/// whatever the human types next.
pub fn anchor_context_file_to_message(
    conn: &Connection,
    file_id: &str,
    message_id: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE context_files SET message_id = ?2 WHERE id = ?1",
        rusqlite::params![file_id, message_id],
    )
}

pub fn link_pending_context_files_to_message(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
) -> rusqlite::Result<usize> {
    let n = conn.execute(
        "UPDATE context_files SET message_id = ?2 WHERE discussion_id = ?1 AND message_id IS NULL",
        rusqlite::params![discussion_id, message_id],
    )?;
    Ok(n)
}

/// Pin only the selected pending files to a message from the same discussion.
/// This is the race-free variant used by MCP agents: a concurrent composer may
/// have its own pending uploads, which must not be stolen by another author.
pub fn link_selected_context_files_to_message(
    conn: &Connection,
    discussion_id: &str,
    message_id: &str,
    file_ids: &[String],
) -> rusqlite::Result<usize> {
    let mut linked = 0;
    for file_id in file_ids {
        linked += conn.execute(
            "UPDATE context_files
                SET message_id = ?3
              WHERE id = ?1
                AND discussion_id = ?2
                AND message_id IS NULL
                AND EXISTS (
                    SELECT 1 FROM messages
                     WHERE id = ?3 AND discussion_id = ?2
                )",
            rusqlite::params![file_id, discussion_id, message_id],
        )?;
    }
    Ok(linked)
}

pub fn count_context_files(conn: &Connection, discussion_id: &str) -> rusqlite::Result<usize> {
    conn.query_row(
        "SELECT COUNT(*) FROM context_files WHERE discussion_id = ?1",
        rusqlite::params![discussion_id],
        |row| row.get::<_, i64>(0).map(|n| n as usize),
    )
}

pub fn count_pending_context_files(
    conn: &Connection,
    discussion_id: &str,
) -> rusqlite::Result<usize> {
    conn.query_row(
        "SELECT COUNT(*) FROM context_files WHERE discussion_id = ?1 AND message_id IS NULL",
        rusqlite::params![discussion_id],
        |row| row.get::<_, i64>(0).map(|n| n as usize),
    )
}

pub fn delete_context_file(
    conn: &Connection,
    discussion_id: &str,
    file_id: &str,
) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "DELETE FROM context_files WHERE id = ?1 AND discussion_id = ?2",
        rusqlite::params![file_id, discussion_id],
    )?;
    Ok(affected > 0)
}

/// A context file entry for prompt building (text or image reference).
pub struct ContextEntry {
    /// The context file's id — what `media_generate` takes as a reference.
    pub id: String,
    pub filename: String,
    pub text: String,
    pub disk_path: Option<String>,
}

/// STRICT terminal-position check (Codex A5 v3): does `text`, once
/// right-trimmed, END on a line that is exactly `signal` (ASCII case
/// tolerated)? Unlike `detect_terminal_signal` — a lenient tail-window
/// `contains` meant for live stream truncation — this cannot be satisfied
/// by a quotation or an instruction that merely mentions the marker
/// mid-sentence. Gate-grade: used by validate-audit.
/// Markdown emphasis around the line (`**…**`, backticks) is tolerated: the
/// stream truncates right after the signal, which leaves `**KRONN:…` behind.
pub fn ends_with_terminal_signal(text: &str, signal: &str) -> bool {
    text.trim_end()
        .lines()
        .last()
        .map(|line| {
            line.trim()
                .trim_matches(|c| matches!(c, '*' | '`' | '_'))
                .eq_ignore_ascii_case(signal)
        })
        .unwrap_or(false)
}

/// Get all context files for prompt injection (text + image references).
pub fn get_context_files_for_prompt(
    conn: &Connection,
    discussion_id: &str,
) -> rusqlite::Result<Vec<ContextEntry>> {
    let mut stmt = conn.prepare(
        "SELECT filename, extracted_text, disk_path, id FROM context_files WHERE discussion_id = ?1 ORDER BY created_at"
    )?;
    let rows = stmt
        .query_map(rusqlite::params![discussion_id], |row| {
            Ok(ContextEntry {
                filename: row.get(0)?,
                text: row.get(1)?,
                disk_path: row.get(2)?,
                id: row.get(3)?,
            })
        })?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rows)
}

/// A discussion's attachments that were stored on disk, as `(filename,
/// disk_path)` — the closed list an agent's file tools may read from, read-only
/// (KT-946). Only this discussion's rows: another discussion's attachment is not
/// reachable by guessing its path.
pub fn list_attachment_files(
    conn: &Connection,
    discussion_id: &str,
) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare(
        "SELECT filename, disk_path FROM context_files
         WHERE discussion_id = ?1 AND disk_path IS NOT NULL AND disk_path != ''
         ORDER BY created_at",
    )?;
    let rows = stmt
        .query_map(rusqlite::params![discussion_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// KT-251 DoD 3 — the id an in-flight answer already carries.
///
/// Assigned on the first checkpoint (migration 109) and reused by the recovery,
/// so it exists while the answer is still being written. Reported verbatim by the
/// user who hit the problem: "je ne vois pas encore d'id, bizarre d'ailleurs,
/// faudrait qu'on l'ait direct, ça t'aurait aidé au debug".
///
/// `None` when nothing is in flight, or for a checkpoint written before 109 —
/// which must stay distinguishable from "in flight with an unknown id".
pub fn pending_partial_message_id(conn: &Connection, disc_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT partial_response_message_id FROM discussions
              WHERE id = ?1 AND partial_response IS NOT NULL",
            params![disc_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Map cancel-registry keys to the discussions they actually belong to.
///
/// The registry is a shared namespace, not a list of discussions: a durable
/// reply registers under its dispatch job id, a legacy stream under the
/// discussion id, agent jobs under `agent-job:<id>`, workflows under a run id.
/// Callers asking "which discussions have work in flight" need the projection,
/// and the durable case — the common one — is precisely the one a naive
/// `keys()` misses.
///
/// Unknown keys are dropped: surfacing a workflow run id as a discussion is
/// what made the "N running" badge overcount. Order is stable and duplicates
/// are removed, since two keys can resolve to the same discussion.
pub fn resolve_running_keys(conn: &Connection, keys: &[String]) -> Vec<String> {
    let mut resolved: Vec<String> = Vec::with_capacity(keys.len());
    for key in keys {
        // A dispatch job carries its discussion; check it first, because a
        // legacy stream key IS a discussion id and would shadow nothing.
        let from_job: Option<String> = conn
            .query_row(
                "SELECT discussion_id FROM agent_dispatch_jobs WHERE id = ?1",
                [key],
                |row| row.get(0),
            )
            .ok();
        let disc = match from_job {
            Some(id) => Some(id),
            None => conn
                .query_row("SELECT id FROM discussions WHERE id = ?1", [key], |row| {
                    row.get::<_, String>(0)
                })
                .ok(),
        };
        if let Some(id) = disc {
            if !resolved.contains(&id) {
                resolved.push(id);
            }
        }
    }
    resolved
}
