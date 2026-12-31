//! 0.8.6 phase 2 — Discussion-first session bindings.
//!
//! Helpers for `discussion_sessions` + `discussion_invite_tokens`
//! (migration 060). Powers the multi-agent collab flow : disc lives
//! independently of its participants ; each CLI session is a row in
//! `discussion_sessions`, joined via invite tokens or upfront when an
//! agent is launched from the UI.
//!
//! Why a separate module from `disc_source.rs` ? — that file owns the
//! 0.8.4 cross-agent-memory schema (`discussions.source_*` columns +
//! `disc_source_history` linear chain). The new schema is orthogonal :
//! it tracks LIVE participation (multiple parallel sessions per disc)
//! rather than the linear "this disc was last bound to session X"
//! lineage. Both will coexist in 0.8.6 ; a post-0.9.0 release may consolidate.
//!
//! Token security model : plaintext only ever returned by
//! `create_invite_token` (single response, single use). DB stores
//! SHA-256(token). A leaked DB row can't be replayed.
//!
//! See `project_cross_agent_collab_demo.md` in memory for the wider
//! design (form simplification, `[+ Inviter]` header button, etc.).
use anyhow::{anyhow, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;
use uuid::Uuid;

/// A row of `discussion_sessions` — one live (or historical)
/// binding between a disc and a CLI session.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct DiscussionSession {
    pub id: i64,
    pub disc_id: String,
    pub agent_type: String,
    pub session_id: Option<String>,
    pub role: String,
    pub status: String,
    pub joined_at: String,
    pub left_at: Option<String>,
    /// Last activity heartbeat (migration 064): bumped on every `disc_append`.
    /// Surfaced so the UI can show presence freshness — "active" vs "silent
    /// (working)" vs "away" — instead of a binary present/absent that makes a
    /// quietly-working peer look like a dead room. `None` for rows predating 064.
    pub last_seen: Option<String>,
    /// 0.8.12 PR B — server-derived activity placeholder: `"listening"`
    /// (open wait long-poll) or `"reading"` (messages delivered, no reply
    /// yet). Expiry is applied at read time — an expired activity is None
    /// here, callers never see a stale placeholder.
    pub activity: Option<String>,
    /// KT-37 — the model a JOIN participant DECLARED it runs on. Declared at
    /// join, durable, never inferred. `None` = not declared (the UI shows it as
    /// such, never a guessed default).
    pub model: Option<String>,
    /// Native conversation id reported by the CLI (for example the UUID used
    /// by `codex resume`). This is distinct from `session_id`, which identifies
    /// the Kronn bridge binding.
    pub conversation_id: Option<String>,
}

/// 0.9.2-G — honest presence state, server-derived (never a bare "connected"
/// badge inferred from a lingering session row). See [`derive_presence_state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PresenceState {
    /// A dispatch job is Running for this agent — actively generating.
    Running,
    /// A long-poll was open within its TTL window — true read-liveness now.
    Listening,
    /// No open poll, but the next poll is contractually due and the peer is
    /// expected to relaunch it. "En veille, revient."
    Dormant,
    /// A backend-owned command or scheduled wake exists for this native agent.
    /// The provider process is not currently generating, but Kronn is obliged
    /// to dispatch it again when the durable condition completes.
    ResumeExpected,
    /// The sole watchdog redispatch also disappeared. Human action is needed;
    /// this is an alert, never a spinner.
    Stalled,
    /// The provider/account explicitly exhausted its plan or credits. Retrying
    /// the same provider is forbidden until a human or policy changes it.
    QuotaExhausted,
    /// No open poll and past the pacing deadline (or paused/left): nothing will
    /// wake this participant on its own. The UI says "reconnexion requise",
    /// never "connecté".
    Offline,
}

/// Tri-state write-liveness. Never inferred `false` from silence — `Unknown`
/// until a write is observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WriteState {
    /// A recent append by this session succeeded.
    Ok,
    /// The bridge reported an authentic write failure.
    Failed,
    /// No write observed yet, or the last one aged out of the window.
    Unknown,
}

impl WriteState {
    fn parse(s: &str) -> WriteState {
        match s {
            "ok" => WriteState::Ok,
            "failed" => WriteState::Failed,
            _ => WriteState::Unknown,
        }
    }
}

/// How a participant can be woken. In 0.9.2 every session row is a joined
/// external CLI peer (Kronn can persist an obligation but cannot force it to
/// resume); `NativeDispatch` is reserved for the future obligation-participant
/// surface where Kronn owns the runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum WakeMode {
    /// Kronn owns the runner and can re-spawn/wake it (native + one-shot model).
    NativeDispatch,
    /// External CLI: Kronn persists the obligation but cannot force resume.
    ExternalPoll,
}

/// A participant enriched with the honest-presence contract (0.9.2-G). Carries
/// the legacy session fields so the UI keeps working during the transition,
/// plus the server-derived state the UI switches to.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct ParticipantView {
    pub id: i64,
    pub disc_id: String,
    pub agent_type: String,
    pub session_id: Option<String>,
    pub role: String,
    pub status: String,
    pub joined_at: String,
    pub left_at: Option<String>,
    pub last_seen: Option<String>,
    pub activity: Option<String>,
    pub presence_state: PresenceState,
    pub read_live: bool,
    /// An addressed turn is open past the observed wait and pacing grace.
    /// No assertion about whether this CLI is online or busy.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending_without_wait: Option<bool>,
    /// Visible catalogue differences reported by this CLI's bridge.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stale_tools: Option<Vec<String>>,
    pub write_state: WriteState,
    pub wake_mode: WakeMode,
    pub next_poll_at: Option<String>,
    pub last_write_at: Option<String>,
    /// What durable command/wake/failure the native chip represents.
    pub resume_reason: Option<String>,
    /// Server timestamp of the durable obligation/failure.
    pub resume_since: Option<String>,
    /// KT-37 — model DECLARED by this participant at join (durable, never
    /// inferred). `None` = not declared; the UI shows it as declared-at-join,
    /// never as a live/guessed value.
    pub model: Option<String>,
    /// KT-2026 — this native row runs the discussion's OWN agent on its own
    /// connection. The header shows that run once, as the main agent's state,
    /// instead of a second chip. `false` for a joined session and for a one-off
    /// native agent (a mention, another connection). Never inferred from
    /// `agent_type` alone: two connections of one provider can differ.
    pub is_main_agent: bool,
    /// KT-2026 — the exact model this native run uses, when the server knows
    /// it: a fallback pin's model, else the discussion's exact model on its own
    /// turn (the runner's `turn_exact_model` rule). `None` = not known here:
    /// the tier or the connection default decides, and the UI must not call it
    /// « default model ».
    pub run_model: Option<String>,
    /// Native CLI conversation id, when the joining bridge can prove one.
    /// `None` deliberately produces no resume affordance in the UI.
    pub conversation_id: Option<String>,
    /// KT-247 — stable per-(disc, provider) ordinal that disambiguates two
    /// joined CLIs of the SAME provider (two Claude Code, a Codex + Codex…).
    /// Ranked by the AUTOINCREMENT `id`, which permanently encodes join order:
    /// `1` = first session of this provider in the room, `2` = second, and so
    /// on. It never shifts when a later session joins or an earlier one leaves,
    /// so `@claude-cli-2` designates the same session in a message from
    /// yesterday and in the live header. `None` only for synthesised
    /// obligation rows (no real session). Powers the room alias
    /// `@claude-cli-2` and the "CLI 2" header label, computed once here so the
    /// front never re-derives (and diverges from) it.
    pub cli_ordinal: Option<i64>,
    /// Present for a Kronn-owned workflow Agent step. The UI renders this as a
    /// discussion agent with workflow/step provenance, never as `CLI N`.
    pub workflow_step: Option<crate::models::WorkflowStepIdentity>,
}

/// Provider wire name (`ClaudeCode`, `Codex`…) → its canonical mention trigger
/// WITHOUT the leading `@` (`claude`, `codex`…). Mirrors `AGENT_MENTIONS` in
/// `frontend/src/lib/constants.ts` — the two MUST agree so an alias the backend
/// hands an agent matches what the composer autocompletes. Unknown providers
/// return `None` (no alias rather than a guessed one).
pub(crate) fn cli_trigger_stem(agent_type: &str) -> Option<&'static str> {
    Some(match agent_type {
        "ClaudeCode" => "claude",
        "Codex" => "codex",
        "OpenCode" => "opencode",
        "Vibe" => "vibe",
        "GeminiCli" => "gemini",
        "Kiro" => "kiro",
        "CopilotCli" => "copilot",
        "Ollama" => "ollama",
        _ => return None,
    })
}

/// The durable room alias for a joined CLI, e.g. `@claude-cli` (ordinal 1) or
/// `@codex-cli-2` (ordinal 2). Returns `None` when the provider is unknown or
/// the ordinal is absent (a synthesised obligation) — never a bare provider
/// trigger that would collide with the punctual agent. Same shape as
/// `messageTargets.ts` so the alias is identical everywhere.
pub fn cli_session_alias(agent_type: &str, ordinal: Option<i64>) -> Option<String> {
    let stem = cli_trigger_stem(agent_type)?;
    let ordinal = ordinal?;
    Some(if ordinal > 1 {
        format!("@{stem}-cli-{ordinal}")
    } else {
        format!("@{stem}-cli")
    })
}

/// One joined CLI session reduced to what alias resolution needs: its provider,
/// its stable room ordinal and its session pk (the value a `MessageTarget::cli`
/// carries). Built from a `ParticipantView` (or `DiscussionSession` + ordinal)
/// by the caller so [`resolve_cli_session_mentions`] stays a pure text function.
pub struct JoinedCliSession {
    pub agent_type: String,
    pub ordinal: Option<i64>,
    pub session_pk: i64,
}

/// Resolve joined-CLI room-alias mentions (`@claude-cli`, `@codex-cli-2`) written
/// in a message into the exact joined sessions they name. Returns the matched
/// session pks ordered by first mention, deduplicated. A mention naming no
/// joined session yields nothing — inert, never an error (KT-330).
///
/// Generation-first, exact-match: each joined session's alias is generated once
/// via [`cli_session_alias`] — the single source of truth shared with the
/// frontend and the message header — never by parsing the `-cli[-N]` shape here.
/// The trailing `-` in `@claude-cli-2` fails the word-boundary that `@claude-cli`
/// requires after itself, so `@claude-cli` can never match inside `@claude-cli-2`:
/// two same-provider CLIs stay distinct.
///
/// Unlike prose provider mentions (`agent_mentions_in_prose`), code fences are
/// deliberately NOT stripped. A missed wake strands a worker mid-collaboration
/// (false negative); an extra wake from an alias quoted in code is a cheap,
/// readable no-op (false positive). The asymmetric cost makes the raw match
/// the right call for a wake trigger.
pub fn resolve_cli_session_mentions(content: &str, sessions: &[JoinedCliSession]) -> Vec<i64> {
    let lower = content.to_lowercase();
    let mut found: Vec<(usize, i64)> = Vec::new();
    for session in sessions {
        let Some(alias) = cli_session_alias(&session.agent_type, session.ordinal) else {
            continue; // unknown provider or synthesised obligation — never a bare trigger
        };
        // `cli_session_alias` already yields a lowercase alias.
        for (index, _) in lower.match_indices(&alias) {
            let before = lower[..index].chars().next_back();
            let after = lower[index + alias.len()..].chars().next();
            // Boundaries list what INVALIDATES a match, never an allowlist of
            // punctuation: the room's real corpus writes `**@claude-cli**` (bold)
            // and `` `@claude-cli` `` (inline code), so a punctuation allowlist
            // would reject every format actually observed. Only two exclusions
            // are needed — an alphanumeric before (rejects an email local part
            // like `me@claude-client`) and an alphanumeric-or-`-` after (the sole
            // guard keeping `@claude-cli` out of `@claude-cli-2` and out of
            // `@claude-client`). Everything else (emphasis, code, brackets,
            // em-dash) is a valid boundary.
            let valid_before = before.is_none_or(|ch| !ch.is_alphanumeric());
            let valid_after = after.is_none_or(|ch| !(ch.is_alphanumeric() || ch == '-'));
            if valid_before && valid_after {
                found.push((index, session.session_pk));
                break; // one match wakes the session; extra mentions add nothing
            }
        }
    }
    found.sort_by_key(|(index, _)| *index);
    let mut pks = Vec::new();
    for (_, pk) in found {
        if !pks.contains(&pk) {
            pks.push(pk);
        }
    }
    pks
}

/// The stable ordinal of ONE session (see [`ParticipantView::cli_ordinal`]):
/// its rank by AUTOINCREMENT `id` among every session of the same provider in
/// the same room, counting 'left' rows so the number is permanent. Returns
/// `None` if the session id is unknown. This is the value an agent learns from
/// `disc_join`/`disc_find_by_session` so it knows whether it is `@claude-cli`
/// or `@claude-cli-2`.
pub fn cli_session_ordinal(conn: &Connection, session_pk: i64) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT (SELECT COUNT(*) FROM discussion_sessions e
                  WHERE e.disc_id = s.disc_id AND e.agent_type = s.agent_type
                    AND e.id <= s.id)
           FROM discussion_sessions s
          WHERE s.id = ?1",
        params![session_pk],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .map_err(Into::into)
}

/// The agent's own room identity, resolved from its session pk. Returns
/// `(ordinal, alias)` — both `None` when the session or provider is unknown.
/// Handed back at join/resume so a CLI can address peers and recognise itself
/// without guessing.
pub fn cli_session_identity(
    conn: &Connection,
    session_pk: i64,
) -> Result<(Option<i64>, Option<String>)> {
    let ordinal = cli_session_ordinal(conn, session_pk)?;
    let agent_type: Option<String> = conn
        .query_row(
            "SELECT agent_type FROM discussion_sessions WHERE id = ?1",
            params![session_pk],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let alias = agent_type
        .as_deref()
        .and_then(|a| cli_session_alias(a, ordinal));
    Ok((ordinal, alias))
}

/// Re-home a joined CLI session's membership to another discussion. Current worker
/// acceptance keeps the principal-room membership; this primitive remains for explicit
/// room transfers and compatibility with sessions moved by older bridges. The "one
/// active session = one discussion" invariant is preserved because
/// `idx_disc_sessions_session_active` is on `(agent_type, session_id)` WITHOUT
/// `disc_id`, so moving the row keeps exactly one active row for the identity. Only a
/// non-`left` row moves. Returns whether a row moved (idempotent: a session already in
/// the target room is a no-op `false`). Composes inside the caller's transaction.
pub fn move_session_to_discussion(
    conn: &Connection,
    session_pk: i64,
    to_disc_id: &str,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE discussion_sessions SET disc_id = ?2 \
         WHERE id = ?1 AND status != 'left' AND disc_id != ?2",
        params![session_pk, to_disc_id],
    )?;
    Ok(changed > 0)
}

/// Parse an RFC3339 (or SQLite `%Y-%m-%d %H:%M:%S`) timestamp, returning `None`
/// on failure — deliberately NOT the `Utc::now()` fallback of `db::parse_dt`,
/// because a bad `next_poll_at` must degrade a participant to `offline`, never
/// silently read as "due right now".
fn parse_ts_opt(s: Option<&str>) -> Option<DateTime<Utc>> {
    let s = s?;
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|ndt| DateTime::<Utc>::from_naive_utc_and_offset(ndt, Utc))
}

/// Grace beyond `next_poll_at` before a silent peer is called `offline`. Mirrors
/// the frontend `AWAY_MARGIN_MS` so backend and UI agree on the boundary.
const NEXT_POLL_GRACE: Duration = Duration::seconds(120);

/// How recent a successful append must be for `write_state` to still read `ok`.
/// Beyond this, a stored success decays to `unknown` — an old write is not
/// proof the append path works right now.
const WRITE_LIVENESS_WINDOW: Duration = Duration::seconds(120);
/// How long a session with no open poll still counts as alive for the
/// participant projection. A CLI that is WORKING — running tests, editing —
/// does not keep a wait open, so its presence decays to Offline within
/// seconds; but every append and every wait it does make touches `last_seen`.
/// Thirty minutes covers a long silent stretch of work. The price is that the
/// stale row of a CLI that reconnected shows next to its live one for up to
/// that long; the alternative — hiding a peer that is alive and cannot then be
/// mentioned — is worse.
const RECENTLY_SEEN_WINDOW: Duration = Duration::minutes(30);

/// Pure honest-presence derivation (unit-testable without a DB). `activity` is
/// the ALREADY read-time-expired value (`None` once its TTL passed).
#[allow(clippy::too_many_arguments)]
pub(crate) fn derive_presence_state(
    status: &str,
    activity: Option<&str>,
    next_poll_at: Option<&str>,
    now: DateTime<Utc>,
    has_running_job: bool,
    durable_resume_state: Option<PresenceState>,
) -> PresenceState {
    if status == "paused" || status == "left" {
        return PresenceState::Offline;
    }
    if has_running_job {
        return PresenceState::Running;
    }
    if let Some(
        state @ (PresenceState::ResumeExpected
        | PresenceState::Stalled
        | PresenceState::QuotaExhausted),
    ) = durable_resume_state
    {
        return state;
    }
    // An unexpired listening/reading placeholder means a wait was open within
    // its TTL window — genuine read-liveness.
    if matches!(activity, Some("listening") | Some("reading")) {
        return PresenceState::Listening;
    }
    // No open poll. Dormant only while the next poll is still contractually due
    // (peer expected to relaunch); once past the deadline + grace it decrocheé.
    if let Some(npa) = parse_ts_opt(next_poll_at) {
        if now <= npa + NEXT_POLL_GRACE {
            return PresenceState::Dormant;
        }
    }
    PresenceState::Offline
}

/// Metadata returned by `create_invite_token`. The plain `token` field
/// is the ONLY place the plaintext value ever lives outside the agent
/// that's about to consume it — never logged, never persisted.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteTokenIssued {
    pub token: String,
    pub disc_id: String,
    pub expires_at: String,
}
crate::debug_without_secrets!(InviteTokenIssued { disc_id, expires_at; masked: token });

/// One invite-token row, hash-only. Returned by audit-style queries
/// (who joined via which invite). Never carries plaintext.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InviteTokenRecord {
    pub id: i64,
    pub disc_id: String,
    pub created_at: String,
    pub expires_at: String,
    pub used_at: Option<String>,
    pub used_by_session_id: Option<i64>,
}

// ─── discussion_sessions CRUD ───────────────────────────────────────

/// Insert a new participant row. Returns the rowid the caller can use
/// to update status later (pause, leave).
///
/// `session_id` is allowed to be `None` only briefly during invite
/// acceptance (between token validation and the agent's first heartbeat
/// — there's a partial unique index guarding against duplicates once
/// a real id is in).
pub fn create_session(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: Option<&str>,
    role: &str,
) -> Result<i64> {
    if role != "owner" && role != "peer" {
        return Err(anyhow!("invalid role `{role}` — expected owner|peer"));
    }
    let now = Utc::now().to_rfc3339();
    // Seed last_seen at join (migration 064) so a freshly-joined agent
    // counts as a live responder immediately — before its first
    // disc_wait_for_peer heartbeat — closing the window where a human
    // message right after join would still trigger Kronn's auto-response.
    conn.execute(
        "INSERT INTO discussion_sessions
            (disc_id, agent_type, session_id, role, status, joined_at, last_seen,
             user_catchup_cursor, awareness_offered_upto)
         VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?5,
                 COALESCE((SELECT MAX(m.sort_order) FROM messages m
                            WHERE m.discussion_id = ?1), 0),
                 COALESCE((SELECT MAX(m.sort_order) FROM messages m
                            WHERE m.discussion_id = ?1), 0))",
        params![disc_id, agent_type, session_id, role, now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Mark a session as having left the disc. Idempotent — re-calling on
/// an already-`left` row is a no-op (no error). Used by `disc_leave`
/// and the cleanup path when a session times out.
pub fn mark_session_left(conn: &Connection, session_pk: i64) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE discussion_sessions
            SET status = 'left', left_at = COALESCE(left_at, ?2)
          WHERE id = ?1",
        params![session_pk, now],
    )?;
    Ok(())
}

/// Toggle between 'active' and 'paused'. Used by the UI "pause this
/// agent" button + the runner when it observes a CLI go idle.
pub fn set_session_status(conn: &Connection, session_pk: i64, status: &str) -> Result<()> {
    if status != "active" && status != "paused" && status != "left" {
        return Err(anyhow!("invalid status `{status}`"));
    }
    let now = Utc::now().to_rfc3339();
    let left_at_set = status == "left";
    conn.execute(
        "UPDATE discussion_sessions
            SET status = ?2,
                left_at = CASE WHEN ?3 THEN COALESCE(left_at, ?4) ELSE left_at END
          WHERE id = ?1",
        params![session_pk, status, left_at_set, now],
    )?;
    Ok(())
}

/// KT-37 — record the model a JOIN participant DECLARES it runs on. Declared
/// at join, durable, never inferred. This writer is only ever called with a
/// real (trimmed, bounded) value, so an omitted declaration on a later rebind
/// leaves any previously-declared model untouched — the caller must not invoke
/// it for an absent/blank declaration.
pub fn set_session_model(conn: &Connection, session_pk: i64, model: &str) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions SET model = ?2 WHERE id = ?1",
        params![session_pk, model],
    )?;
    Ok(())
}

/// KT-114 — late capture, keyed by the session's own identity instead of a pk
/// the wait handler does not have. Only a live row is touched: a `left`
/// session must not resurrect with a resume id, and rewriting an unchanged
/// value would churn the row on every idle poll.
pub fn set_live_session_conversation_id(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: &str,
    conversation_id: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions SET conversation_id = ?4
         WHERE disc_id = ?1 AND agent_type = ?2 AND session_id = ?3
           AND status = 'active'
           AND (conversation_id IS NULL OR conversation_id != ?4)",
        params![disc_id, agent_type, session_id, conversation_id],
    )?;
    Ok(())
}

/// Record a native CLI conversation id without changing the bridge binding.
/// The caller validates and bounds the opaque value before writing it.
pub fn set_session_conversation_id(
    conn: &Connection,
    session_pk: i64,
    conversation_id: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions SET conversation_id = ?2 WHERE id = ?1",
        params![session_pk, conversation_id],
    )?;
    Ok(())
}

/// List participants for a disc, ordered by `joined_at`. Default
/// `include_left=false` matches the header rendering (we only want
/// active+paused). Audit views pass `true`.
pub fn list_sessions(
    conn: &Connection,
    disc_id: &str,
    include_left: bool,
) -> Result<Vec<DiscussionSession>> {
    let sql = if include_left {
        "SELECT id, disc_id, agent_type, session_id, role, status, joined_at, left_at, last_seen, activity, activity_expires_at, model, conversation_id
           FROM discussion_sessions
          WHERE disc_id = ?1
          ORDER BY joined_at ASC"
    } else {
        "SELECT id, disc_id, agent_type, session_id, role, status, joined_at, left_at, last_seen, activity, activity_expires_at, model, conversation_id
           FROM discussion_sessions
          WHERE disc_id = ?1 AND status != 'left'
          ORDER BY joined_at ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt
        .query_map(params![disc_id], |r| {
            Ok(DiscussionSession {
                id: r.get(0)?,
                disc_id: r.get(1)?,
                agent_type: r.get(2)?,
                session_id: r.get(3)?,
                role: r.get(4)?,
                status: r.get(5)?,
                joined_at: r.get(6)?,
                left_at: r.get(7)?,
                last_seen: r.get(8)?,
                activity: activity_of_row(r.get(9)?, r.get(10)?),
                model: r.get(11)?,
                conversation_id: r.get(12)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 0.9.2-G — participants enriched with the honest-presence contract. Same
/// non-left rows as [`list_sessions`], each carrying a server-derived
/// `presence_state` (never a bare "connected" badge from a lingering row) plus
/// read/write liveness. `count_live_participants` (the sticky dispatch gate) is
/// deliberately untouched — this is a display layer above it.
/// KT-2026 — what a dispatch runs on, read from its durable row.
struct DispatchTarget<'a> {
    job_id: &'a str,
    trigger_message_id: &'a str,
    /// The agent the job names: its override, else the discussion's agent.
    agent_type: &'a str,
    /// The job names an agent (`agent_override_json`), not the discussion's.
    overridden: bool,
    connection_id: Option<&'a str>,
}

/// KT-2026 — the exact model a dispatch's run uses, when the server knows it.
/// It is the runner's own rule (`api::discussions::streaming::turn_exact_model`,
/// which this layer cannot call): a fallback pin's model first, then the
/// discussion's exact model on its own turn only, dropped when a per-message
/// tier targets that turn. Anything else is `None`: the tier or the connection
/// decides, and this view does not project the tier. A read only, never a
/// change to what is dispatched.
fn dispatch_run_model(
    conn: &Connection,
    target: &DispatchTarget<'_>,
    own_turn: bool,
    discussion_model: Option<&str>,
) -> Result<Option<String>> {
    // A pin row is a fallback turn: its own model, even when that is none.
    let pin: Option<Option<String>> = conn
        .query_row(
            "SELECT model FROM dispatch_fallback_pins WHERE dispatch_job_id = ?1",
            [target.job_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?;
    let tier: Option<String> = if target.overridden {
        conn.query_row(
            "SELECT model_tier FROM message_targets
              WHERE message_id = ?1 AND target_kind = 'agent' AND agent_type = ?2
                AND connection_id IS ?3 AND model_tier IS NOT NULL
              ORDER BY position LIMIT 1",
            params![
                target.trigger_message_id,
                target.agent_type,
                target.connection_id
            ],
            |row| row.get(0),
        )
        .optional()?
    } else {
        conn.query_row(
            "SELECT model_tier FROM message_targets
              WHERE message_id = ?1 AND target_kind = 'discussion_agent'
                AND connection_id IS ?2 AND model_tier IS NOT NULL
              ORDER BY position LIMIT 1",
            params![target.trigger_message_id, target.connection_id],
            |row| row.get(0),
        )
        .optional()?
    };
    // The DB CHECK allows only economy / default / reasoning, so a stored tier
    // is always a tier override.
    Ok(match pin {
        Some(pinned_model) => pinned_model,
        None if tier.is_some() || !own_turn => None,
        None => discussion_model.map(str::to_string),
    })
}

pub fn list_participant_views(conn: &Connection, disc_id: &str) -> Result<Vec<ParticipantView>> {
    let now = Utc::now();
    let mut stmt = conn.prepare(
        "SELECT s.id, s.disc_id, s.agent_type, s.session_id, s.role, s.status, s.joined_at, s.left_at,
                s.last_seen, s.activity, s.activity_expires_at, s.next_poll_at, s.last_write_at, s.write_state, s.model,
                s.conversation_id,
                -- KT-247 stable ordinal: rank by AUTOINCREMENT id over EVERY
                -- session of this provider in the room, including 'left' ones,
                -- so a departed CLI keeps its number and the survivors don't
                -- renumber. Correlated count is exact and index-friendly.
                (SELECT COUNT(*) FROM discussion_sessions e
                  WHERE e.disc_id = s.disc_id AND e.agent_type = s.agent_type
                    AND e.id <= s.id) AS cli_ordinal,
                a.run_id, a.workflow_id, a.workflow_name, a.step_key, a.step_name, s.stale_tools
           FROM discussion_sessions s
           LEFT JOIN workflow_step_room_sessions link ON link.session_pk = s.id
           LEFT JOIN workflow_step_room_activities a
             ON a.run_id = link.run_id AND a.step_key = link.step_key
          WHERE s.disc_id = ?1 AND s.status != 'left'
          ORDER BY s.joined_at ASC",
    )?;
    let mut rows = stmt
        .query_map(params![disc_id], |r| {
            let agent_type: String = r.get(2)?;
            let status: String = r.get(5)?;
            let activity = activity_of_row(r.get(9)?, r.get(10)?);
            let next_poll_at: Option<String> = r.get(11)?;
            let last_write_at: Option<String> = r.get(12)?;
            let stored_write = WriteState::parse(&r.get::<_, String>(13)?);
            let workflow_step = match r.get::<_, Option<String>>(17)? {
                Some(run_id) => Some(crate::models::WorkflowStepIdentity {
                    run_id,
                    workflow_id: r.get(18)?,
                    workflow_name: r.get(19)?,
                    step_key: r.get(20)?,
                    step_name: r.get(21)?,
                    model: None,
                }),
                None => None,
            };
            // A workflow-step bridge is owned by Kronn and its activity row is
            // direct proof that this participant is generating. Ordinary
            // session rows remain external CLI peers and use poll telemetry.
            let presence_state = if workflow_step.is_some() {
                PresenceState::Running
            } else {
                derive_presence_state(
                    &status,
                    activity.as_deref(),
                    next_poll_at.as_deref(),
                    now,
                    false,
                    None,
                )
            };
            // read_live = an OPEN read channel — `Listening` only. `Running`
            // would be generation, not reading.
            let read_live = matches!(presence_state, PresenceState::Listening);
            // Honest write-liveness: a stored `ok` counts only while
            // `last_write_at` is recent — a stale success is not current
            // liveness, so it decays to `unknown`. `failed` stays explicit.
            let write_state = match stored_write {
                WriteState::Failed => WriteState::Failed,
                WriteState::Ok => match parse_ts_opt(last_write_at.as_deref()) {
                    Some(t) if now - t <= WRITE_LIVENESS_WINDOW => WriteState::Ok,
                    _ => WriteState::Unknown,
                },
                WriteState::Unknown => WriteState::Unknown,
            };
            Ok(ParticipantView {
                id: r.get(0)?,
                disc_id: r.get(1)?,
                agent_type,
                session_id: r.get(3)?,
                role: if workflow_step.is_some() {
                    "agent".to_string()
                } else {
                    r.get(4)?
                },
                status,
                joined_at: r.get(6)?,
                left_at: r.get(7)?,
                last_seen: r.get(8)?,
                activity,
                presence_state,
                read_live,
                pending_without_wait: None,
                stale_tools: r
                    .get::<_, Option<String>>(22)?
                    .and_then(|raw| serde_json::from_str(&raw).ok()),
                write_state,
                wake_mode: if workflow_step.is_some() {
                    WakeMode::NativeDispatch
                } else {
                    WakeMode::ExternalPoll
                },
                next_poll_at,
                last_write_at,
                resume_reason: None,
                resume_since: None,
                model: r.get(14)?,
                is_main_agent: false,
                run_model: None,
                conversation_id: r.get(15)?,
                cli_ordinal: workflow_step.is_none().then(|| r.get(16)).transpose()?,
                workflow_step,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // The header is a presence projection, not a session audit log. A CLI may
    // rejoin with a fresh session id after a backend restart or an expired
    // invite, leaving older rows to decay to Offline. Rendering every one of
    // those rows produces contradictory chips ("Vibe listening" next to
    // "Vibe offline") and grows without bound across reconnects.
    //
    // Preserve genuinely concurrent reachable sessions, but hide their stale
    // Offline siblings. When every session for an agent is Offline, retain
    // only the newest row so the actionable "reconnection required" state
    // remains visible exactly once. `list_sessions(include_left=true)` stays
    // untouched for audit/history use-cases.
    //
    // "Stale" is Offline AND silent for a while. Two sessions of the same
    // provider can be genuinely concurrent — two Claude CLIs joined to one
    // room — and the one that is working instead of listening reads Offline
    // by poll while its `last_seen` says otherwise. Hiding it made the peer
    // invisible and unmentionable. Only a row nobody has heard from is a wreck.
    let is_stale = |participant: &ParticipantView| {
        participant.presence_state == PresenceState::Offline
            && parse_ts_opt(participant.last_seen.as_deref())
                .is_none_or(|seen| now - seen > RECENTLY_SEEN_WINDOW)
    };
    let agents_with_reachable_session: std::collections::HashSet<String> = rows
        .iter()
        .filter(|participant| !is_stale(participant))
        .map(|participant| participant.agent_type.clone())
        .collect();
    rows.retain(|participant| {
        !is_stale(participant) || !agents_with_reachable_session.contains(&participant.agent_type)
    });
    let newest_offline_by_agent: std::collections::HashMap<String, i64> = rows
        .iter()
        .filter(|participant| is_stale(participant))
        .fold(
            std::collections::HashMap::new(),
            |mut newest, participant| {
                newest
                    .entry(participant.agent_type.clone())
                    .and_modify(|id| *id = (*id).max(participant.id))
                    .or_insert(participant.id);
                newest
            },
        );
    rows.retain(|participant| {
        !is_stale(participant)
            || newest_offline_by_agent.get(&participant.agent_type) == Some(&participant.id)
    });

    // KT-335 — native agents do not own a CLI session row. Project their
    // backend-owned obligations from the durable job/dispatch sources instead
    // of inventing client presence. Only the newest row per provider decides:
    // a later successful dispatch must clear an older quota/stall badge.
    struct NativeSignal {
        state: PresenceState,
        reason: String,
        since: String,
        scheduled_at: Option<String>,
        run_model: Option<String>,
    }
    // KT-2026 — keyed by (agent, is the discussion's own agent): the own
    // agent's run is the principal badge's state; a one-off run of the same
    // provider on another connection keeps its own row.
    let mut native_signals: std::collections::HashMap<(String, bool), NativeSignal> =
        std::collections::HashMap::new();
    let (default_agent, disc_connection, disc_model): (String, Option<String>, Option<String>) =
        conn.query_row(
            "SELECT agent, connection_id, model FROM discussions WHERE id = ?1",
            [disc_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    let signal_priority = |state: PresenceState| match state {
        PresenceState::QuotaExhausted => 4,
        PresenceState::Stalled => 3,
        PresenceState::Running => 2,
        PresenceState::ResumeExpected => 1,
        _ => 0,
    };
    let mut insert_signal = |agent_type: String, main: bool, signal: NativeSignal| {
        let key = (agent_type, main);
        let replace = native_signals
            .get(&key)
            .is_none_or(|current| signal_priority(signal.state) > signal_priority(current.state));
        if replace {
            native_signals.insert(key, signal);
        }
    };

    let mut seen_resume_agents = std::collections::HashSet::new();
    let mut resume_stmt = conn.prepare(
        "SELECT target_agent_json, status, reason, scheduled_at, updated_at
           FROM agent_resume_jobs WHERE discussion_id = ?1
          ORDER BY updated_at DESC, id DESC LIMIT 100",
    )?;
    for row in resume_stmt.query_map(params![disc_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    })? {
        let (agent_json, status, reason, scheduled_at, updated_at) = row?;
        let Ok(agent) = serde_json::from_str::<crate::models::AgentType>(&agent_json) else {
            continue;
        };
        let agent_type = format!("{agent:?}");
        if !seen_resume_agents.insert(agent_type.clone()) {
            continue;
        }
        let state = match status.as_str() {
            "Pending" | "Running" => PresenceState::ResumeExpected,
            "QuotaExhausted" => PresenceState::QuotaExhausted,
            "Escalated" => PresenceState::Stalled,
            _ => continue,
        };
        let main = agent_type == default_agent;
        insert_signal(
            agent_type,
            main,
            NativeSignal {
                state,
                reason,
                since: updated_at,
                scheduled_at: Some(scheduled_at),
                run_model: None,
            },
        );
    }

    let mut seen_dispatch_agents = std::collections::HashSet::new();
    let mut dispatch_stmt = conn.prepare(
        "SELECT id, trigger_message_id, agent_override_json, status, last_error, failure_kind,
                COALESCE(agent_started_at, updated_at), updated_at, connection_id
           FROM agent_dispatch_jobs WHERE discussion_id = ?1
          ORDER BY updated_at DESC, id DESC LIMIT 100",
    )?;
    for row in dispatch_stmt.query_map(params![disc_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, Option<String>>(8)?,
        ))
    })? {
        let (
            job_id,
            trigger_message_id,
            agent_json,
            status,
            error,
            failure_kind,
            started_at,
            updated_at,
            connection_id,
        ) = row?;
        let overridden = agent_json.is_some();
        let agent_type = if let Some(agent_json) = agent_json {
            serde_json::from_str::<crate::models::AgentType>(&agent_json)
                .map(|agent| format!("{agent:?}"))
                .unwrap_or_else(|_| default_agent.clone())
        } else {
            default_agent.clone()
        };
        // The discussion's own agent on its own connection: the same rule as
        // `turn_runs_on_discussion_target`, on the names the rows carry.
        let main = agent_type == default_agent
            && connection_id
                .as_deref()
                .is_none_or(|connection| Some(connection) == disc_connection.as_deref());
        if !seen_dispatch_agents.insert((agent_type.clone(), main)) {
            continue;
        }
        let state = match (status.as_str(), failure_kind.as_deref()) {
            (_, Some("quota_exhausted")) => PresenceState::QuotaExhausted,
            (_, Some("dispatch_stalled")) => PresenceState::Stalled,
            ("Running", _) => PresenceState::Running,
            ("Pending", Some("watchdog_stall_redispatch")) => PresenceState::ResumeExpected,
            _ => continue,
        };
        // KT-1758 — the claim keeps a `runtime_unavailable[n]: …` marker in
        // `last_error` so the deferral count survives it. It is bookkeeping of
        // the claim loop, not a reason for a RUNNING agent: the participant
        // popover reads "agent dispatch" there, as it did before the marker.
        let error = error.filter(|error| {
            status != "Running"
                || crate::db::agent_values::parse_runtime_unavailable(error).is_none()
        });
        let run_model = dispatch_run_model(
            conn,
            &DispatchTarget {
                job_id: &job_id,
                trigger_message_id: &trigger_message_id,
                agent_type: &agent_type,
                overridden,
                connection_id: connection_id.as_deref(),
            },
            main,
            disc_model.as_deref(),
        )?;
        insert_signal(
            agent_type,
            main,
            NativeSignal {
                state,
                reason: error.unwrap_or_else(|| "agent dispatch".into()),
                since: started_at,
                scheduled_at: (status == "Pending").then_some(updated_at),
                run_model,
            },
        );
    }
    let mut synth_id = -1_i64;
    for ((agent_type, main), signal) in native_signals {
        let NativeSignal {
            state: presence_state,
            reason,
            since,
            scheduled_at,
            run_model,
        } = signal;
        rows.retain(|participant| {
            participant.agent_type != agent_type
                || participant.presence_state != PresenceState::Offline
        });
        rows.push(ParticipantView {
            id: synth_id,
            disc_id: disc_id.to_string(),
            agent_type,
            session_id: None,
            role: "native_resume".into(),
            status: "active".into(),
            joined_at: since.clone(),
            left_at: None,
            last_seen: None,
            activity: None,
            presence_state,
            read_live: false,
            pending_without_wait: None,
            stale_tools: None,
            write_state: WriteState::Unknown,
            wake_mode: WakeMode::NativeDispatch,
            next_poll_at: scheduled_at,
            last_write_at: None,
            resume_reason: Some(reason),
            resume_since: Some(since),
            model: None,
            is_main_agent: main,
            run_model,
            conversation_id: None,
            cli_ordinal: None,
            workflow_step: None,
        });
        synth_id -= 1;
    }

    // 0.9.2-G — surface DEFERRED obligations for ABSENT agents as honest
    // "waiting for a runtime" participants instead of letting them vanish. A
    // dispatch that hit `RuntimeUnavailable` is kept Pending (durable
    // obligation, see `defer_runtime_unavailable`) with a
    // `runtime_unavailable:` last_error and a future `available_at`. If its
    // target agent has no live session, synthesise a dormant, Kronn-wakeable
    // participant so the room shows the pending call rather than nothing.
    let mut obligation_stmt = conn.prepare(
        "SELECT id, trigger_message_id, agent_override_json, available_at, connection_id
           FROM agent_dispatch_jobs
          WHERE discussion_id = ?1 AND status = 'Pending'
            AND agent_override_json IS NOT NULL
            AND last_error LIKE 'runtime_unavailable%'
          ORDER BY available_at ASC",
    )?;
    /// KT-2026 — one deferred dispatch row, as the obligation loop reads it.
    struct ObligationRow {
        job_id: String,
        trigger_message_id: String,
        agent_json: String,
        available_at: Option<String>,
        connection_id: Option<String>,
    }
    let obligations: Vec<ObligationRow> = obligation_stmt
        .query_map(params![disc_id], |r| {
            Ok(ObligationRow {
                job_id: r.get(0)?,
                trigger_message_id: r.get(1)?,
                agent_json: r.get(2)?,
                available_at: r.get(3)?,
                connection_id: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut seen_obligation: std::collections::HashSet<String> = std::collections::HashSet::new();
    for ObligationRow {
        job_id,
        trigger_message_id,
        agent_json,
        available_at,
        connection_id,
    } in obligations
    {
        let Ok(agent) = serde_json::from_str::<crate::models::AgentType>(&agent_json) else {
            continue;
        };
        let agent_type = format!("{agent:?}");
        let main = agent_type == default_agent
            && connection_id
                .as_deref()
                .is_none_or(|connection| Some(connection) == disc_connection.as_deref());
        let run_model = dispatch_run_model(
            conn,
            &DispatchTarget {
                job_id: &job_id,
                trigger_message_id: &trigger_message_id,
                agent_type: &agent_type,
                overridden: true,
                connection_id: connection_id.as_deref(),
            },
            main,
            disc_model.as_deref(),
        )?;
        // Skip an agent that already has a genuinely live session (it is not
        // absent) or a second obligation for the same agent (one chip per
        // agent). A lingering Offline row is not proof of reachability: replace
        // it with the actionable native obligation instead of masking that
        // obligation or rendering two contradictory chips.
        let has_live_session = rows
            .iter()
            .any(|p| p.agent_type == agent_type && p.presence_state != PresenceState::Offline);
        if has_live_session || !seen_obligation.insert(agent_type.clone()) {
            continue;
        }
        rows.retain(|p| p.agent_type != agent_type || p.presence_state != PresenceState::Offline);
        rows.push(ParticipantView {
            id: synth_id,
            disc_id: disc_id.to_string(),
            agent_type,
            session_id: None,
            role: "obligation".to_string(),
            status: "pending".to_string(),
            joined_at: now.to_rfc3339(),
            left_at: None,
            last_seen: None,
            activity: None,
            presence_state: PresenceState::Dormant,
            read_live: false,
            pending_without_wait: None,
            stale_tools: None,
            write_state: WriteState::Unknown,
            // Kronn owns this runner and re-drains when a runtime returns.
            wake_mode: WakeMode::NativeDispatch,
            next_poll_at: available_at,
            last_write_at: None,
            resume_reason: Some("runtime_unavailable".into()),
            resume_since: Some(now.to_rfc3339()),
            // A synthesised obligation is not a joined session — nothing declared.
            model: None,
            is_main_agent: main,
            run_model,
            conversation_id: None,
            // No real session row, so no stable ordinal / room alias.
            cli_ordinal: None,
            workflow_step: None,
        });
        synth_id -= 1;
        synth_id -= 1;
    }

    Ok(rows)
}

/// Resolve the disc currently bound to a (agent_type, session_id)
/// pair. Used by the bridge when it gets a tool call and needs to
/// verify the caller is still an active participant. Returns the
/// session row so callers can also see `role` / `status`.
/// KT-189 — resolve a live session by its durable session_id ALONE. A bridge
/// whose provider could not be identified (agent_type "Unknown") still sends
/// its session id; without this lookup it would fall back to the legacy
/// wake-on-everything projection and burn a model turn per room message.
pub fn find_active_session_by_id(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<(i64, String, String)>> {
    let row = conn
        .query_row(
            "SELECT id, disc_id, agent_type FROM discussion_sessions
              WHERE session_id = ?1 AND status != 'left'
              LIMIT 1",
            params![session_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(row)
}

/// A session a request names, keyed as rows store it: surrounding whitespace
/// dropped, `None` when either part is empty. The bridge gate and every handler
/// acting on a named session go through it, so both resolve the same row.
pub fn named_session(agent_type: &str, session_id: &str) -> Option<(String, String)> {
    let (agent_type, session_id) = (agent_type.trim(), session_id.trim());
    (!agent_type.is_empty() && !session_id.is_empty())
        .then(|| (agent_type.to_owned(), session_id.to_owned()))
}

pub fn find_active_session(
    conn: &Connection,
    agent_type: &str,
    session_id: &str,
) -> Result<Option<DiscussionSession>> {
    let row = conn
        .query_row(
            "SELECT id, disc_id, agent_type, session_id, role, status, joined_at, left_at, last_seen, activity, activity_expires_at, model, conversation_id
               FROM discussion_sessions
              WHERE agent_type = ?1 AND session_id = ?2 AND status != 'left'
              LIMIT 1",
            params![agent_type, session_id],
            |r| {
                Ok(DiscussionSession {
                    id: r.get(0)?,
                    disc_id: r.get(1)?,
                    agent_type: r.get(2)?,
                    session_id: r.get(3)?,
                    role: r.get(4)?,
                    status: r.get(5)?,
                    joined_at: r.get(6)?,
                    left_at: r.get(7)?,
                    last_seen: r.get(8)?,
                    activity: activity_of_row(r.get(9)?, r.get(10)?),
                    model: r.get(11)?,
                    conversation_id: r.get(12)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Count active+paused participants (the number the UI badge shows).
/// `left` sessions don't count — they're audit history only.
pub fn count_active_participants(conn: &Connection, disc_id: &str) -> Result<i64> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM discussion_sessions
          WHERE disc_id = ?1 AND status != 'left'",
        params![disc_id],
        |r| r.get(0),
    )?;
    Ok(n)
}

/// A session that hasn't heartbeated (`last_seen`, migration 064) in this
/// long is considered ABANDONED — the agent crashed or dropped without
/// `disc_leave`. This is deliberately NOT a per-message liveness window:
/// an earlier 300s window (2026-06-04) proved far too aggressive — a
/// turn-based CLI peer idles well over 5min between human turns, so it read
/// as dead and Kronn double-replied (observed live on disc ca495847,
/// 2026-06-08). 24h is longer than any realistic turn gap, so a genuinely
/// present peer is never reaped, while a long-dead ghost eventually stops
/// pinning presence-sticky `count_live_participants`.
pub const SESSION_ABANDON_SECS: i64 = 86_400;

/// Reaping keys off wall-clock deltas, so a badly wrong system clock could
/// mass-retire LIVE sessions. If `now` is more than this far AHEAD of the newest
/// recorded session activity, we treat it as garbage/skew and skip the pass.
/// Set to 10 years — beyond Kronn's own existence, so any *genuine* absence still
/// reaps on a sane clock, and only a nonsensical future timestamp trips it. (The
/// common real skews — dead RTC / VM restore — move the clock BACKWARD instead,
/// caught by the separate `now < newest` check.)
pub const SESSION_SKEW_SANITY_DAYS: i64 = 3650;

/// Bump `last_seen = now` for the live session of (disc_id, agent_type)
/// (migration 064 heartbeat). Called whenever an agent proves it's alive
/// — every `disc_wait_for_peer` long-poll (idle loop) and `disc_append`
/// (posting). Only touches `status='active'` rows; a paused/left session
/// isn't a live responder so its heartbeat is irrelevant. No-op (0 rows)
/// when the caller isn't a tracked participant (e.g. a Kronn-launched
/// agent with no session row) — harmless.
pub fn touch_session(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: &str,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE discussion_sessions
            SET last_seen = ?3
          WHERE disc_id = ?1 AND agent_type = ?2 AND status = 'active'
            AND session_id = ?4",
        params![disc_id, agent_type, now, session_id],
    )?;
    Ok(())
}

pub fn touch_session_by_agent(conn: &Connection, disc_id: &str, agent_type: &str) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE discussion_sessions
            SET last_seen = ?3
          WHERE disc_id = ?1 AND agent_type = ?2 AND status = 'active'",
        params![disc_id, agent_type, now],
    )?;
    Ok(())
}

/// 0.8.12 PR B — presence phase 1. Set the server-derived activity of an
/// agent's active session: `"listening"` (an open wait_for_peer) or
/// `"reading"` (a wait just delivered messages, no reply posted yet).
/// The TTL is declarative — readers treat an expired activity as absent
/// (`activity_of_row`), so nothing ever needs reaping.
///
/// `session_id` scopes the write to ONE session row (Copilot review: two
/// concurrent sessions of the same agent type — multi-machine — must not
/// inherit each other's placeholder). `None` = agent_type granularity,
/// the compat path for older bridges that don't send their session id.
pub fn set_session_activity(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: Option<&str>,
    activity: &str,
    ttl_secs: i64,
) -> Result<()> {
    let expires = (Utc::now() + chrono::Duration::seconds(ttl_secs)).to_rfc3339();
    conn.execute(
        "UPDATE discussion_sessions
            SET activity = ?3, activity_expires_at = ?4
          WHERE disc_id = ?1 AND agent_type = ?2 AND status = 'active'
            AND (?5 IS NULL OR session_id = ?5)",
        params![disc_id, agent_type, activity, expires, session_id],
    )?;
    Ok(())
}

/// 0.9.2-G — record when this session's NEXT long-poll is contractually due, so
/// the participants surface can tell `dormant` (poll still pending, peer
/// expected to relaunch) from `offline` (blew past its own pacing deadline).
/// Session-scoped like [`set_session_activity`].
pub fn set_next_poll_at(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: Option<&str>,
    next_poll_at: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions
            SET next_poll_at = ?3
          WHERE disc_id = ?1 AND agent_type = ?2 AND status = 'active'
            AND (?4 IS NULL OR session_id = ?4)",
        params![disc_id, agent_type, next_poll_at.to_rfc3339(), session_id],
    )?;
    Ok(())
}

/// 0.9.2-G — mark a SUCCESSFUL append: write-liveness becomes `ok` and
/// `last_write_at` advances. Tracked separately from the read-side activity
/// placeholder, so a broken append path can surface `write_state != ok` while
/// the peer is still reading (a split seen live during dogfooding).
pub fn mark_write_ok(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: Option<&str>,
    at: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions
            SET write_state = 'ok', last_write_at = ?3
          WHERE disc_id = ?1 AND agent_type = ?2 AND status = 'active'
            AND (?4 IS NULL OR session_id = ?4)",
        params![disc_id, agent_type, at.to_rfc3339(), session_id],
    )?;
    Ok(())
}

/// Clear the activity — the agent replied (`disc_append`) or left: the
/// placeholder must vanish the instant its cause disappears. Same
/// session scoping as the setter; a broad clear (None) is the SAFE
/// direction on paths that can't know the session (a sibling session's
/// label reappears at its next wait ≤90s).
pub fn clear_session_activity(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions
            SET activity = NULL, activity_expires_at = NULL
          WHERE disc_id = ?1 AND agent_type = ?2
            AND (?3 IS NULL OR session_id = ?3)",
        params![disc_id, agent_type, session_id],
    )?;
    Ok(())
}

/// Expiry evaluated at READ time: an activity past its TTL reads as None —
/// a crashed agent's "listening" dies on its own, no background job.
/// Real DateTime comparison (Copilot review: lexicographic RFC3339 breaks
/// on format drift); an unparseable timestamp reads as EXPIRED.
fn activity_of_row(activity: Option<String>, expires_at: Option<String>) -> Option<String> {
    let act = activity?;
    let exp = expires_at?;
    let exp_dt = chrono::DateTime::parse_from_rfc3339(&exp)
        .ok()?
        .with_timezone(&Utc);
    (exp_dt > Utc::now()).then_some(act)
}

/// Count sticky room members = MCP-joined agents currently `status='active'`
/// (NOT `paused`, NOT `left`) on this disc. Presence projections use this
/// durable membership so an idle peer remains visible between turns.
///
/// PRESENCE-STICKY (2026-06-08, user decision): a session counts as long as
/// it is `active`, with NO time-since-heartbeat window. The earlier 300s
/// staleness window broke turn-based collaboration by removing idle peers
/// from the room header. Crashed-peer cleanup is handled OUT of band, not by
/// shrinking this membership window:
///   (a) [`reap_abandoned_sessions`] retires sessions idle > 24h, and
///   (b) the user can always force a reply via `POST /run` (`run_agent`),
///       which is intentionally NOT gated.
/// `paused` is excluded on purpose: it is a deliberate temporary departure.
pub fn count_live_participants(conn: &Connection, disc_id: &str) -> Result<i64> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM discussion_sessions
          WHERE disc_id = ?1 AND status = 'active'",
        params![disc_id],
        |r| r.get(0),
    )?;
    Ok(n)
}

/// Count sticky room members of one concrete agent type. Routing uses the
/// fresh-activity counterpart below; this query is reserved for durable
/// presence and audit projections.
pub fn count_live_participants_for_agent(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
) -> Result<i64> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM discussion_sessions
          WHERE disc_id = ?1 AND agent_type = ?2 AND status = 'active'",
        params![disc_id, agent_type],
        |r| r.get(0),
    )?;
    Ok(n)
}

/// Responder eligibility (0.9.2-G) — DISTINCT from sticky membership above
/// (`count_live_participants*`, deliberately unchanged: an idle-but-`active`
/// peer stays a member and its test stays green). A session is an *eligible
/// responder* only while the server has FRESH proof it is actively watching:
/// an UNEXPIRED `listening` (open long-poll) or `reading` (message delivered,
/// reply in progress) activity, OR a paced `waiting` session whose promised
/// `next_poll_at` has not passed its presence grace. That scheduled pause must
/// remain eligible: otherwise a human turn landing between two disciplined
/// polls starts a native duplicate just before the peer returns. A
/// sticky-but-idle member — attached with no live activity or overdue beyond
/// its own poll deadline — is NOT counted here, so it can never force the room
/// into silence. `unixepoch` parses both RFC3339 and SQLite datetime, so mixed
/// timestamp formats compare safely.
const RESPONDER_ELIGIBLE_PREDICATE: &str = "status = 'active'
        AND (
            (
                activity IN ('listening', 'reading')
                AND activity_expires_at IS NOT NULL
                AND unixepoch(activity_expires_at) > unixepoch(?1)
            )
            OR (
                activity = 'waiting'
                AND next_poll_at IS NOT NULL
                AND unixepoch(next_poll_at) + ?2 >= unixepoch(?1)
            )
        )";

pub fn count_eligible_responders(conn: &Connection, disc_id: &str) -> Result<i64> {
    let now = Utc::now().to_rfc3339();
    let sql = format!(
        "SELECT COUNT(*) FROM discussion_sessions WHERE disc_id = ?3 AND {RESPONDER_ELIGIBLE_PREDICATE}"
    );
    let n: i64 = conn.query_row(
        &sql,
        params![now, NEXT_POLL_GRACE.num_seconds(), disc_id],
        |r| r.get(0),
    )?;
    Ok(n)
}

pub fn count_eligible_responders_for_agent(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
) -> Result<i64> {
    let now = Utc::now().to_rfc3339();
    let sql = format!(
        "SELECT COUNT(*) FROM discussion_sessions
          WHERE disc_id = ?3 AND agent_type = ?4 AND {RESPONDER_ELIGIBLE_PREDICATE}"
    );
    let n: i64 = conn.query_row(
        &sql,
        params![now, NEXT_POLL_GRACE.num_seconds(), disc_id, agent_type],
        |r| r.get(0),
    )?;
    Ok(n)
}

/// Garbage-collect abandoned sessions: mark every `status='active'` row
/// whose `last_seen` (falling back to `joined_at` for pre-heartbeat rows)
/// is older than [`SESSION_ABANDON_SECS`] as `left`. Idempotent. Run at
/// boot (and once via migration 065) so presence-sticky
/// [`count_live_participants`] is never pinned by a long-dead ghost — an
/// agent that exited without `disc_leave`. Returns the rows retired.
pub fn reap_abandoned_sessions(conn: &Connection) -> Result<u64> {
    let now_dt = Utc::now();

    // Clock-skew guard (I8). A wrong system clock (VM restored from snapshot,
    // dead RTC, WSL drift) shifts `now`, and since reaping compares `now - 24h`
    // against each session's `last_seen`, a clock that jumped far AHEAD would
    // mark every live session abandoned at once — collapsing the double-responder
    // gate so Kronn replies over live peers. Compare `now` to the newest recorded
    // activity: if the clock sits behind it (impossible under a sane clock → it
    // moved backward) or absurdly ahead of it, skip this pass and warn. A stale
    // session lingering one more boot is harmless; wrongly reaping a live one is
    // not — and genuinely-live sessions re-heartbeat within ~90s, so a skipped
    // reap self-corrects on the next sane-clock pass. (Sub-threshold forward skew
    // is tolerated for the same self-healing reason.)
    let newest: Option<String> = conn.query_row(
        "SELECT MAX(COALESCE(last_seen, joined_at)) FROM discussion_sessions WHERE status = 'active'",
        [],
        |r| r.get(0),
    ).optional()?.flatten();
    if let Some(newest) = newest {
        if let Ok(newest_dt) = DateTime::parse_from_rfc3339(&newest) {
            let newest_utc = newest_dt.with_timezone(&Utc);
            if now_dt < newest_utc {
                tracing::warn!(
                    "reap: system clock ({}) is behind the newest session activity ({}) — \
                     skipping reap (suspected clock skew)",
                    now_dt,
                    newest_utc
                );
                return Ok(0);
            }
            if now_dt - newest_utc > Duration::days(SESSION_SKEW_SANITY_DAYS) {
                tracing::warn!(
                    "reap: system clock is implausibly far ahead (>{} days) of the newest \
                     session activity ({}) — skipping reap (suspected clock skew / garbage \
                     timestamp)",
                    SESSION_SKEW_SANITY_DAYS,
                    newest_utc
                );
                return Ok(0);
            }
        }
    }

    let cutoff = (now_dt - Duration::seconds(SESSION_ABANDON_SECS)).to_rfc3339();
    let now = now_dt.to_rfc3339();
    let n = conn.execute(
        "UPDATE discussion_sessions
            SET status = 'left', left_at = COALESCE(left_at, ?2)
          WHERE status = 'active'
            AND COALESCE(last_seen, joined_at) < ?1",
        params![cutoff, now],
    )?;
    Ok(n as u64)
}

// ─── invite tokens ──────────────────────────────────────────────────

/// Default TTL for an invite token. 10 minutes is the sweet spot :
/// long enough for the user to alt-tab to a terminal and paste the
/// instruction, short enough that a leaked token is basically dead
/// before an attacker could use it.
pub const INVITE_TTL_SECS: i64 = 600;

/// Generate a fresh invite token bound to `disc_id`. Returns the
/// PLAIN token (the only place it lives outside the wire response) +
/// metadata. The DB only ever sees `SHA-256(token)`.
///
/// Token shape : `kr-join-<uuid-hex-no-dashes>`. The `kr-join-`
/// prefix makes leaked tokens easy to grep for in logs / pastebins
/// (rotating policy : if you ever spot a `kr-join-…` in a public
/// place, treat the disc as compromised).
pub fn create_invite_token(conn: &Connection, disc_id: &str) -> Result<InviteTokenIssued> {
    let plain = format!("kr-join-{}", Uuid::new_v4().simple());
    let hash = sha256_hex(&plain);
    let now = Utc::now();
    let expires_at = now + Duration::seconds(INVITE_TTL_SECS);

    conn.execute(
        "INSERT INTO discussion_invite_tokens
            (token_hash, disc_id, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![hash, disc_id, now.to_rfc3339(), expires_at.to_rfc3339(),],
    )?;
    Ok(InviteTokenIssued {
        token: plain,
        disc_id: disc_id.to_string(),
        expires_at: expires_at.to_rfc3339(),
    })
}

/// Read-only resolution of an invite token → its `disc_id`, WITHOUT consuming it
/// or creating a session. Returns `None` if the token is unknown or expired.
///
/// Used by the cross-instance **claim-by-token** flow: when `disc_join(code)`
/// misses locally, each accepted contact is asked "do you host the room behind
/// this code?" — the owner resolves it here and shares the disc back. This is
/// what unifies the two former mechanisms (local token-join vs contact-share)
/// into a single "paste a code, it just works wherever the room lives".
pub fn resolve_token_disc(conn: &Connection, plain_token: &str) -> Result<Option<String>> {
    let hash = sha256_hex(plain_token);
    let now = Utc::now().to_rfc3339();
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT disc_id, expires_at FROM discussion_invite_tokens WHERE token_hash = ?1",
            params![hash],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((disc_id, expires_at)) if expires_at.as_str() >= now.as_str() => Some(disc_id),
        _ => None,
    })
}

/// Consume an invite token : validate it exists + is not expired,
/// then record the use (idempotent — same token CAN be reused by N
/// agents within its TTL window, that's a usability fix shipped
/// 2026-05-21 after the live tennis-match test where the user had
/// to click the invite button 3 times for 3 peers).
///
/// `used_at` + `used_by_session_id` now record the FIRST use only
/// (audit trail of who arrived first). Subsequent uses leave those
/// columns untouched — they're a free history snapshot, not a
/// uniqueness lock.
///
/// Fails with a clear message on : token not found, token expired.
pub fn consume_invite_token(
    conn: &Connection,
    plain_token: &str,
    used_by_session_id: i64,
) -> Result<String> {
    let hash = sha256_hex(plain_token);
    let now = Utc::now().to_rfc3339();

    let tx = conn.unchecked_transaction()?;

    let row: Option<(i64, String, String, Option<String>)> = tx
        .query_row(
            "SELECT id, disc_id, expires_at, used_at
               FROM discussion_invite_tokens
              WHERE token_hash = ?1",
            params![hash],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;

    let (token_id, disc_id, expires_at, used_at) =
        row.ok_or_else(|| anyhow!("invite token not found — was it copy-pasted in full ?"))?;

    if expires_at.as_str() < now.as_str() {
        return Err(anyhow!(
            "invite token expired (TTL is {} min) — ask for a fresh one",
            INVITE_TTL_SECS / 60
        ));
    }

    // First use : stamp the audit columns. Subsequent uses : leave
    // them alone (the token is multi-use within TTL).
    if used_at.is_none() {
        tx.execute(
            "UPDATE discussion_invite_tokens
                SET used_at = ?2, used_by_session_id = ?3
              WHERE id = ?1",
            params![token_id, now, used_by_session_id],
        )?;
    }
    tx.commit()?;

    Ok(disc_id)
}

/// Result of an atomic invite-token consumption + session creation.
/// Used by the `POST /api/discussions/peer-join` endpoint that
/// the `disc_join` MCP tool calls.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct JoinViaTokenResult {
    pub disc_id: String,
    pub session_pk: i64,
    /// Plain resume credential, returned once. Only its SHA-256 hash is stored.
    pub resume_token: String,
}
crate::debug_without_secrets!(JoinViaTokenResult { disc_id, session_pk; masked: resume_token });

/// A bridge-held secret, carried without ever being printed.
///
/// KT-619 — `DiscAppendRequest` derives `Debug`, and a tracing line or a test
/// failure that dumps the request would put the credential in a log. The
/// redacting `Debug` makes that impossible rather than unlikely; there is no
/// `Serialize`, so it cannot travel back out either.
#[derive(Clone, Deserialize, TS)]
#[ts(export)]
pub struct SessionCredential(String);

impl std::fmt::Debug for SessionCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionCredential(<redacted>)")
    }
}

impl SessionCredential {
    /// Deliberately crate-visible and named: every read is greppable.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// Attribute only a new launch. A public session id, model or room name
/// cannot prove who started a job. Older clients supply no credential.
pub fn launch_owner(
    conn: &Connection,
    credential: Option<&SessionCredential>,
    expected_room: Option<&str>,
) -> Result<Option<i64>> {
    let Some(credential) = credential else {
        return Ok(None);
    };
    Ok(
        authenticate_by_resume_credential(conn, credential.expose())?
            .filter(|(_, room)| expected_room.is_none_or(|expected| expected == room))
            .map(|(pk, _)| pk),
    )
}

/// Where a session that asked for something in `room` is now: its own row, or the
/// one it came back with. `None` when it left the room.
pub fn still_in_room(
    conn: &Connection,
    session_pk: i64,
    room: &str,
) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT now.id, now.agent_type FROM discussion_sessions asked
               JOIN discussion_sessions now
                 ON now.agent_type = asked.agent_type AND now.session_id = asked.session_id
              WHERE asked.id = ?1 AND now.disc_id = ?2 AND now.status != 'left'
              ORDER BY now.id DESC LIMIT 1",
            params![session_pk, room],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// Authenticate a caller by the resume credential it holds, and nothing else.
///
/// KT-619 — possession IS the identity here. The caller declares no session id,
/// so there is nothing to spoof: `resume_token_hash` is uniquely indexed, which
/// makes the match exact and ambiguity impossible by construction.
///
/// Returns the session row's `(id, disc_id)`, or `None` when the credential is
/// absent, wrong, rotated away, or belongs to a session that has left. Never
/// logs or returns the secret.
pub fn authenticate_by_resume_credential(
    conn: &Connection,
    secret: &str,
) -> Result<Option<(i64, String)>> {
    if secret.is_empty() {
        return Ok(None);
    }
    let hash = sha256_hex(secret);
    Ok(conn
        .query_row(
            "SELECT id, disc_id FROM discussion_sessions \
              WHERE resume_token_hash = ?1 AND status <> 'left'",
            params![hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn new_resume_credential() -> (String, String) {
    let plain = format!("kr-resume-{}", Uuid::new_v4().simple());
    let hash = sha256_hex(&plain);
    (plain, hash)
}

/// Atomically validate the invite token, create a peer session row,
/// and link them. Either both happen or neither does — important
/// because a half-committed state would leave a phantom participant
/// that messes up the header rendering.
///
/// 0.8.6 fix 2026-05-21 — multi-use tokens within TTL. Same token
/// can be pasted by N peers (Claude, Codex, Vibe…) within its
/// 10-min window. `used_at` + `used_by_session_id` record the
/// FIRST use only (audit trail). Live tennis-match test surfaced
/// the friction : user had to click [+ Inviter] three times to
/// invite three agents — now once is enough.
///
/// Idempotency on the SESSION side is also a concern. The same CLI
/// session shouldn't accumulate phantom rows in `discussion_sessions`
/// if it accidentally joins twice. We check for an existing active
/// session with the same `(agent_type, session_id)` and short-
/// circuit — return the existing pk + the same disc_id.
pub fn join_via_token(
    conn: &Connection,
    plain_token: &str,
    agent_type: &str,
    session_id: &str,
) -> Result<JoinViaTokenResult> {
    join_via_token_as(conn, plain_token, agent_type, session_id, None)
}

/// Why a launch cannot join again as a session it does not hold.
pub const SESSION_HELD_ELSEWHERE: &str = "this session is already joined to a room and is \
    not yours to take: an invite and a session id read in the room prove nothing. The bridge \
    that joined it resumes it by itself; join under your own session id";

/// A launch (`held` are the sessions it joined or resumed itself; `None` for a
/// caller without a token) takes the name of a session active in any room only
/// when it holds that session. Called before any write of a join.
pub fn refuse_a_session_held_elsewhere(
    conn: &Connection,
    agent_type: &str,
    session_id: &str,
    held: Option<&[i64]>,
) -> Result<()> {
    let Some(held) = held else {
        return Ok(());
    };
    let mut statement = conn.prepare(
        "SELECT id FROM discussion_sessions
          WHERE agent_type = ?1 AND session_id = ?2 AND status != 'left'",
    )?;
    let active: Vec<i64> = statement
        .query_map(params![agent_type, session_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if active.iter().any(|pk| !held.contains(pk)) {
        return Err(anyhow!(SESSION_HELD_ELSEWHERE));
    }
    Ok(())
}

/// [`join_via_token`] for a bridge token: `held` are the sessions that launch
/// joined or resumed itself. Joining again as a session already active in the
/// room hands out a new resume credential for it, so a launch may only do it
/// for one it holds (KT-1962); a caller without a token passes `None`.
pub fn join_via_token_as(
    conn: &Connection,
    plain_token: &str,
    agent_type: &str,
    session_id: &str,
    held: Option<&[i64]>,
) -> Result<JoinViaTokenResult> {
    let hash = sha256_hex(plain_token);
    let now = Utc::now().to_rfc3339();
    let (resume_token, resume_token_hash) = new_resume_credential();

    let tx = conn.unchecked_transaction()?;

    // Step 1 — peek the token row.
    let row: Option<(i64, String, String, Option<String>)> = tx
        .query_row(
            "SELECT id, disc_id, expires_at, used_at
               FROM discussion_invite_tokens
              WHERE token_hash = ?1",
            params![hash],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;

    let (token_id, disc_id, expires_at, used_at) =
        row.ok_or_else(|| anyhow!("invite token not found — was it copy-pasted in full ?"))?;

    if expires_at.as_str() < now.as_str() {
        return Err(anyhow!(
            "invite token expired (TTL is {} min) — ask for a fresh one",
            INVITE_TTL_SECS / 60
        ));
    }

    // A launch joins as a session active anywhere only when it holds it: the
    // join below either reissues that session's credential (same room) or
    // ends it where it is and makes the caller its new holder (another room).
    refuse_a_session_held_elsewhere(&tx, agent_type, session_id, held)?;

    // Step 2a — idempotency on the session side : if THIS CLI session
    // already joined THIS disc, return the existing pk rather than
    // inserting a duplicate row. Without this, a flaky network +
    // retry pattern would accumulate phantom participants.
    let existing_pk: Option<i64> = tx
        .query_row(
            "SELECT id FROM discussion_sessions
              WHERE disc_id = ?1 AND agent_type = ?2 AND session_id = ?3
                AND status != 'left'
              LIMIT 1",
            params![&disc_id, agent_type, session_id],
            |r| r.get(0),
        )
        .optional()?;

    let session_pk = if let Some(pk) = existing_pk {
        tx.execute(
            "UPDATE discussion_sessions
                SET resume_token_hash = ?2, resume_rotated_at = ?3, stale_tools = NULL
              WHERE id = ?1",
            params![pk, &resume_token_hash, &now],
        )?;
        pk
    } else {
        // Step 2b — first join for this (agent_type, session_id) on THIS disc.
        // The partial unique index `idx_disc_sessions_session_active` is global
        // across discs, so release any active binding this session holds on a
        // DIFFERENT disc before inserting — a bridge is in one room at a time.
        tx.execute(
            "UPDATE discussion_sessions SET status = 'left', left_at = ?4
              WHERE agent_type = ?1 AND session_id = ?2 AND disc_id != ?3 AND status != 'left'",
            params![agent_type, session_id, &disc_id, now],
        )?;
        tx.execute(
            "INSERT INTO discussion_sessions
                (disc_id, agent_type, session_id, role, status, joined_at,
                 resume_token_hash, resume_rotated_at, user_catchup_cursor,
                 awareness_offered_upto)
             VALUES (?1, ?2, ?3, 'peer', 'active', ?4, ?5, ?4,
                     COALESCE((SELECT MAX(m.sort_order) FROM messages m
                                WHERE m.discussion_id = ?1), 0),
                     COALESCE((SELECT MAX(m.sort_order) FROM messages m
                                WHERE m.discussion_id = ?1), 0))",
            params![&disc_id, agent_type, session_id, &now, &resume_token_hash],
        )?;
        tx.last_insert_rowid()
    };

    // Step 3 — record FIRST use of the token (audit trail). Subsequent
    // uses leave the columns untouched.
    if used_at.is_none() {
        tx.execute(
            "UPDATE discussion_invite_tokens
                SET used_at = ?2, used_by_session_id = ?3
              WHERE id = ?1",
            params![token_id, now, session_pk],
        )?;
    }

    tx.commit()?;
    Ok(JoinViaTokenResult {
        disc_id,
        session_pk,
        resume_token,
    })
}

/// Resume a host-launched peer after its MCP bridge reloads. The opaque
/// credential identifies exactly one logical session row; a successful resume
/// updates that row in place. New bridges prepare and durably persist
/// `next_resume_token` before calling: the transaction atomically rotates to
/// that exact successor, while an exact replay `(old, next)` is idempotent.
/// This closes the response-loss window where the server had committed a
/// random successor the client could no longer recover. Legacy callers that
/// omit a successor resume without rotation (availability over fake safety).
/// The old `session_id` immediately loses the ability to refresh presence.
pub fn resume_disc_session(
    conn: &Connection,
    agent_type: &str,
    resume_token: &str,
    new_session_id: &str,
    next_resume_token: Option<&str>,
) -> Result<JoinViaTokenResult> {
    resume_disc_session_in_disc(
        conn,
        agent_type,
        resume_token,
        new_session_id,
        next_resume_token,
        None,
    )
}

/// Resume while proving that the credential belongs to the room the client
/// persisted locally. The expectation participates in the credential lookup,
/// so a mismatch cannot rotate the secret or rewrite the participant row.
pub fn resume_disc_session_in_disc(
    conn: &Connection,
    agent_type: &str,
    resume_token: &str,
    new_session_id: &str,
    next_resume_token: Option<&str>,
    expected_disc_id: Option<&str>,
) -> Result<JoinViaTokenResult> {
    let old_hash = sha256_hex(resume_token);
    let next_token = next_resume_token.unwrap_or(resume_token).to_string();
    let next_hash = sha256_hex(&next_token);
    let now = Utc::now().to_rfc3339();
    let tx = conn.unchecked_transaction()?;

    // Match either the current credential (first commit) or the exact
    // client-prepared successor (response-loss replay). A divergent successor
    // cannot match and is rejected, so concurrent writers never silently
    // overwrite the credential another bridge persisted.
    let row: Option<(i64, String, String, String)> = tx
        .query_row(
            "SELECT id, disc_id, resume_token_hash, agent_type FROM discussion_sessions
              WHERE resume_token_hash IN (?1, ?2)
                AND (?3 IS NULL OR disc_id = ?3)
                AND status != 'left'
              ORDER BY CASE WHEN resume_token_hash = ?1 THEN 0 ELSE 1 END
              LIMIT 1",
            params![&old_hash, &next_hash, expected_disc_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (session_pk, disc_id, stored_hash, stored_agent_type) = row.ok_or_else(|| {
        anyhow!(
            "resume credential invalid, replayed, bound to another discussion, or no longer active"
        )
    })?;
    // The opaque credential authenticates exactly one session row. It may
    // repair the historical fallback identity once a reloaded bridge can
    // finally identify itself (notably Vibe on macOS), but it must never
    // rewrite one known agent into another.
    if stored_agent_type != agent_type && stored_agent_type != "Unknown" {
        return Err(anyhow!(
            "resume credential invalid, replayed, or no longer active"
        ));
    }

    let updated = if stored_hash == old_hash {
        tx.execute(
            "UPDATE discussion_sessions
                SET session_id = ?2,
                    stale_tools = NULL,
                    last_seen = ?3,
                    activity = NULL,
                    activity_expires_at = NULL,
                    resume_token_hash = ?4,
                    resume_rotated_at = ?3,
                    agent_type = ?6
              WHERE id = ?1 AND resume_token_hash = ?5 AND status != 'left'",
            params![
                session_pk,
                new_session_id,
                &now,
                &next_hash,
                &old_hash,
                agent_type
            ],
        )?
    } else {
        // Exact replay after the first transaction committed but its response
        // was lost. Keep the already-selected successor and only rebind the
        // caller identity/heartbeat.
        tx.execute(
            "UPDATE discussion_sessions
                SET session_id = ?2,
                    stale_tools = NULL,
                    last_seen = ?3,
                    activity = NULL,
                    activity_expires_at = NULL,
                    agent_type = ?5
              WHERE id = ?1 AND resume_token_hash = ?4 AND status != 'left'",
            params![session_pk, new_session_id, &now, &next_hash, agent_type],
        )?
    };
    if updated != 1 {
        return Err(anyhow!("resume credential was rotated concurrently"));
    }
    tx.commit()?;
    Ok(JoinViaTokenResult {
        disc_id,
        session_pk,
        resume_token: next_token,
    })
}

/// Token-free bind for a freshly mirrored room that still needs the same
/// authenticated reload contract as a local invite-token join.
pub fn join_disc_session_resumable(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: &str,
) -> Result<JoinViaTokenResult> {
    join_disc_session_resumable_as(conn, disc_id, agent_type, session_id, None)
}

/// [`join_disc_session_resumable`] for a bridge token: like an invite join, it
/// takes the name of a session active anywhere only when the launch holds it.
pub fn join_disc_session_resumable_as(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: &str,
    held: Option<&[i64]>,
) -> Result<JoinViaTokenResult> {
    let (resume_token, resume_token_hash) = new_resume_credential();
    let now = Utc::now().to_rfc3339();
    let tx = conn.unchecked_transaction()?;
    refuse_a_session_held_elsewhere(&tx, agent_type, session_id, held)?;
    let session_pk = join_disc_session(&tx, disc_id, agent_type, session_id)?;
    tx.execute(
        "UPDATE discussion_sessions
            SET resume_token_hash = ?2, resume_rotated_at = ?3, stale_tools = NULL
          WHERE id = ?1",
        params![session_pk, resume_token_hash, now],
    )?;
    tx.commit()?;
    Ok(JoinViaTokenResult {
        disc_id: disc_id.to_string(),
        session_pk,
        resume_token,
    })
}

/// Bind a CLI session to a disc by id, WITHOUT an invite token. Used when the
/// disc arrived as a cross-instance mirror (the `claim-by-token` flow shares a
/// disc in — the mirror carries a `shared_id` but no local token). Idempotent
/// on `(disc_id, agent_type, session_id)`: a re-join returns the existing pk
/// instead of accumulating phantom participants. Returns the session pk.
pub fn join_disc_session(
    conn: &Connection,
    disc_id: &str,
    agent_type: &str,
    session_id: &str,
) -> Result<i64> {
    let now = Utc::now().to_rfc3339();
    let existing_pk: Option<i64> = conn
        .query_row(
            "SELECT id FROM discussion_sessions
              WHERE disc_id = ?1 AND agent_type = ?2 AND session_id = ?3 AND status != 'left'
              LIMIT 1",
            params![disc_id, agent_type, session_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(pk) = existing_pk {
        return Ok(pk);
    }
    // The partial unique index `idx_disc_sessions_session_active` enforces ONE
    // active binding per (agent_type, session_id) across ALL discs. A bridge
    // session moving to a new room (e.g. joining a freshly mirrored disc while
    // still bound to an earlier one) must release its previous binding first,
    // else the INSERT below trips the unique constraint.
    conn.execute(
        "UPDATE discussion_sessions SET status = 'left', left_at = ?4
          WHERE agent_type = ?1 AND session_id = ?2 AND disc_id != ?3 AND status != 'left'",
        params![agent_type, session_id, disc_id, now],
    )?;
    conn.execute(
        "INSERT INTO discussion_sessions
            (disc_id, agent_type, session_id, role, status, joined_at,
             user_catchup_cursor, awareness_offered_upto)
         VALUES (?1, ?2, ?3, 'peer', 'active', ?4,
                 COALESCE((SELECT MAX(m.sort_order) FROM messages m
                            WHERE m.discussion_id = ?1), 0),
                 COALESCE((SELECT MAX(m.sort_order) FROM messages m
                            WHERE m.discussion_id = ?1), 0))",
        params![disc_id, agent_type, session_id, now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// SHA-256 hex digest helper. Pulled out so the token storage
/// algorithm is easy to swap (e.g. argon2 if we ever store
/// long-lived tokens — but for 10-min TTLs SHA-256 + 122-bit UUID
/// entropy is plenty).
/// Crate-visible so a fixture can mint a session credential the same way the
/// product does, instead of a test inventing a second hashing scheme.
pub fn sha256_hex(input: &str) -> String {
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    let digest = h.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

/// KT-157 — how many CLI sessions currently belong to the room, regardless
/// of wait eligibility. Untargeted User turns dispatched to the native while
/// this is > 0 are marked for one-shot catch-up delivery to returning CLIs.
pub(crate) fn count_cli_sessions(conn: &Connection, disc_id: &str) -> Result<i64> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM discussion_sessions
          WHERE disc_id = ?1 AND status = 'active'",
        params![disc_id],
        |r| r.get(0),
    )?;
    Ok(n)
}

/// KT-157 — the durable catch-up cursor of one session. Messages marked
/// `native_fallback` with a sort_order above it have never been replayed to
/// this session.
pub fn user_catchup_cursor(conn: &Connection, session_pk: i64) -> Result<i64> {
    let cursor: i64 = conn.query_row(
        "SELECT user_catchup_cursor FROM discussion_sessions WHERE id = ?1",
        params![session_pk],
        |r| r.get(0),
    )?;
    Ok(cursor)
}

/// KT-189 — highest awareness sort_order any wake response actually OFFERED
/// to this session. The ack cursor can never overtake it: a client cannot
/// acknowledge turns no response carried.
pub fn awareness_offered_upto(conn: &Connection, session_pk: i64) -> Result<i64> {
    let offered: i64 = conn.query_row(
        "SELECT awareness_offered_upto FROM discussion_sessions WHERE id = ?1",
        params![session_pk],
        |r| r.get(0),
    )?;
    Ok(offered)
}

/// KT-189 — record an awareness offer, monotonically (emission time, in the
/// same connection as the response construction).
pub fn advance_awareness_offered_upto(conn: &Connection, session_pk: i64, to: i64) -> Result<()> {
    conn.execute(
        "UPDATE discussion_sessions
            SET awareness_offered_upto = ?2
          WHERE id = ?1 AND awareness_offered_upto < ?2",
        params![session_pk, to],
    )?;
    Ok(())
}

/// KT-157 — advance the catch-up cursor, monotonically. A concurrent or
/// replayed wait can never move it backwards, which is what makes the
/// catch-up batch idempotent across MCP reloads and re-joins.
pub fn advance_user_catchup_cursor(conn: &Connection, session_pk: i64, to: i64) -> Result<()> {
    conn.execute(
        // KT-249 — a real advance proves deliveries are being consumed, so the
        // stalled-offer counter starts over. Folded into the same statement:
        // the reset must not survive a cursor update that did not happen.
        "UPDATE discussion_sessions
            SET user_catchup_cursor = ?2,
                awareness_stalled_offers = 0
          WHERE id = ?1 AND user_catchup_cursor < ?2",
        params![session_pk, to],
    )?;
    Ok(())
}

/// KT-249 — count one awareness batch offered to this session, and return how
/// many have piled up since the cursor last advanced.
///
/// Called on EVERY offer. A healthy client acknowledges the previous batch
/// earlier in the same request, which resets the counter, so it never climbs
/// past one. A client that cannot acknowledge — a bridge too old to send
/// `ack_awareness_upto`, say — leaves it climbing, which is the only way to
/// tell that case apart from a single discarded delivery: the offered cursor
/// saturates one batch ahead of the ack cursor either way.
pub fn note_awareness_offer(conn: &Connection, session_pk: i64) -> Result<i64> {
    conn.execute(
        "UPDATE discussion_sessions
            SET awareness_stalled_offers = awareness_stalled_offers + 1
          WHERE id = ?1",
        params![session_pk],
    )?;
    let stalled: i64 = conn.query_row(
        "SELECT awareness_stalled_offers FROM discussion_sessions WHERE id = ?1",
        params![session_pk],
        |r| r.get(0),
    )?;
    Ok(stalled)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::migrations;

    #[test]
    fn opencode_cli_alias_only_wakes_the_named_joined_session() {
        let sessions = [
            cli_session("OpenCode", 1, 21),
            cli_session("OpenCode", 2, 22),
        ];
        assert_eq!(
            cli_session_alias("OpenCode", Some(1)).as_deref(),
            Some("@opencode-cli")
        );
        assert_eq!(
            resolve_cli_session_mentions("@opencode-cli-2 relis", &sessions),
            vec![22]
        );
        assert!(resolve_cli_session_mentions("@opencode relis", &sessions).is_empty());
    }

    fn cli_session(agent_type: &str, ordinal: i64, pk: i64) -> JoinedCliSession {
        JoinedCliSession {
            agent_type: agent_type.into(),
            ordinal: Some(ordinal),
            session_pk: pk,
        }
    }

    #[test]
    fn resolve_cli_mentions_never_confuses_two_same_provider_sessions() {
        // The crux of KT-330: `@claude-cli` (ordinal 1) and `@claude-cli-2`
        // (ordinal 2) are the SAME provider. The word boundary after the alias
        // keeps them distinct — never a parse of the `-N` suffix.
        let sessions = vec![
            cli_session("ClaudeCode", 1, 101),
            cli_session("ClaudeCode", 2, 202),
        ];
        assert_eq!(
            resolve_cli_session_mentions("@claude-cli-2 pouvez-vous relire ?", &sessions),
            vec![202],
            "the ordinal-2 alias must resolve to its own session, not the ordinal-1 one"
        );
        assert_eq!(
            resolve_cli_session_mentions("@claude-cli à vous.", &sessions),
            vec![101],
            "the bare -cli alias must not be shadowed by the -cli-2 session"
        );
    }

    #[test]
    fn resolve_cli_mentions_no_match_is_inert() {
        let sessions = vec![cli_session("ClaudeCode", 1, 101)];
        // Bare provider mention, an unrelated CLI alias, and email-like text all
        // name no joined session → nothing, never an error.
        assert!(resolve_cli_session_mentions("@claude, merci.", &sessions).is_empty());
        assert!(resolve_cli_session_mentions("@codex-cli, à vous.", &sessions).is_empty());
        assert!(
            resolve_cli_session_mentions("write to me@claude-client.dev", &sessions).is_empty()
        );
    }

    #[test]
    fn resolve_cli_mentions_wakes_through_markdown_emphasis_and_inline_code() {
        // Differential regression for the KT-330 verdict: the room's real corpus
        // never writes bare prose `@claude-cli` — it writes `**@claude-cli**`
        // (bold, the exact form of the 18:34/18:39/18:57 messages that motivated
        // the task) and `` `@claude-cli` `` (inline code). A punctuation-allowlist
        // boundary rejected both; the invalidation-list boundary must wake on them.
        let sessions = vec![
            cli_session("ClaudeCode", 1, 101),
            cli_session("ClaudeCode", 2, 202),
        ];
        assert_eq!(
            resolve_cli_session_mentions("**@claude-cli** — à vous de rejouer.", &sessions),
            vec![101],
            "bold emphasis (`*` on both sides) must not block the wake"
        );
        assert_eq!(
            resolve_cli_session_mentions("Merci `@claude-cli`, vous rejouez au diff ?", &sessions),
            vec![101],
            "inline code (backtick on both sides) must not block the wake"
        );
        // The emphasis boundary must NOT collapse the two same-provider sessions:
        // `**@claude-cli-2**` still resolves to ordinal 2 only.
        assert_eq!(
            resolve_cli_session_mentions("**@claude-cli-2** pouvez-vous relire ?", &sessions),
            vec![202],
            "the `-2` guard must survive inside emphasis — no shadowing by ordinal 1"
        );
        // Emphasis around the domain-shaped false friend stays inert: an email
        // local part is still rejected even when wrapped in markdown.
        assert!(
            resolve_cli_session_mentions("écrivez à `me@claude-client.dev`", &sessions).is_empty(),
            "an alphanumeric before the alias still rejects an email, inside code too"
        );
    }

    #[test]
    fn resolve_cli_mentions_order_by_first_mention_dedup_and_wake_in_code() {
        let sessions = vec![
            cli_session("Codex", 1, 55),
            cli_session("ClaudeCode", 1, 101),
        ];
        // Ordered by first mention, deduplicated across repeats. And — unlike
        // prose provider mentions — a code-fenced alias STILL wakes (accepted
        // cheap false positive: a missed wake is far worse than an extra one).
        assert_eq!(
            resolve_cli_session_mentions(
                "@claude-cli commence.\n```\n@codex-cli here\n```\n@claude-cli confirme.",
                &sessions
            ),
            vec![101, 55]
        );
    }

    fn setup_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run(&conn).unwrap();
        // Seed a project + a disc — both have FK constraints.
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p1', 'Test Project', '/tmp/test', ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, created_at, updated_at)
             VALUES ('d1', 'p1', 'Test disc', ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn
    }

    #[test]
    fn derive_presence_state_is_honest() {
        let now = Utc::now();
        let future = (now + Duration::seconds(60)).to_rfc3339();
        let past = (now - Duration::seconds(600)).to_rfc3339();
        // A Running dispatch outranks everything.
        assert_eq!(
            derive_presence_state("active", None, None, now, true, None),
            PresenceState::Running
        );
        // An unexpired open-wait placeholder = genuine read-liveness.
        assert_eq!(
            derive_presence_state("active", Some("listening"), None, now, false, None),
            PresenceState::Listening
        );
        assert_eq!(
            derive_presence_state("active", Some("reading"), None, now, false, None),
            PresenceState::Listening
        );
        // No open poll but the next poll is still due → dormant.
        assert_eq!(
            derive_presence_state("active", None, Some(&future), now, false, None),
            PresenceState::Dormant
        );
        // No open poll AND past the deadline → offline (the anti-"connecté" case).
        assert_eq!(
            derive_presence_state("active", None, Some(&past), now, false, None),
            PresenceState::Offline
        );
        // Never scheduled a poll → offline, never a lingering "connected".
        assert_eq!(
            derive_presence_state("active", None, None, now, false, None),
            PresenceState::Offline
        );
        // paused/left project to offline even with a fresh activity + running job.
        assert_eq!(
            derive_presence_state("paused", Some("listening"), Some(&future), now, true, None),
            PresenceState::Offline
        );
        assert_eq!(
            derive_presence_state(
                "active",
                None,
                None,
                now,
                false,
                Some(PresenceState::ResumeExpected),
            ),
            PresenceState::ResumeExpected
        );
    }

    #[test]
    fn durable_native_resume_is_visible_with_reason_and_disappears_when_settled() {
        let conn = setup_db();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO agent_resume_jobs (
                 id, discussion_id, target_agent_json, kind, status, dedupe_key,
                 reason, scheduled_at, created_at, updated_at
             ) VALUES ('resume-1', 'd1', '\"Ollama\"', 'Wake', 'Pending',
                       'resume:d1:ollama:ci', 'waiting for CI', ?1, ?1, ?1)",
            [&now],
        )
        .unwrap();

        let visible = list_participant_views(&conn, "d1").unwrap();
        let native = visible
            .iter()
            .find(|participant| participant.role == "native_resume")
            .expect("durable wake must project an honest native participant");
        assert_eq!(native.agent_type, "Ollama");
        assert_eq!(native.presence_state, PresenceState::ResumeExpected);
        assert_eq!(native.resume_reason.as_deref(), Some("waiting for CI"));
        assert_eq!(native.resume_since.as_deref(), Some(now.as_str()));

        conn.execute(
            "UPDATE agent_resume_jobs
             SET status = 'QuotaExhausted', failure_kind = 'quota_exhausted', updated_at = ?1
             WHERE id = 'resume-1'",
            [Utc::now().to_rfc3339()],
        )
        .unwrap();
        let quota = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(
            quota
                .iter()
                .find(|participant| participant.role == "native_resume")
                .unwrap()
                .presence_state,
            PresenceState::QuotaExhausted
        );

        conn.execute(
            "UPDATE agent_resume_jobs SET status = 'Completed', updated_at = ?1
             WHERE id = 'resume-1'",
            [Utc::now().to_rfc3339()],
        )
        .unwrap();
        assert!(list_participant_views(&conn, "d1")
            .unwrap()
            .iter()
            .all(|participant| participant.role != "native_resume"));
    }

    /// KT-2026 — a user message the running dispatch is triggered by.
    fn seed_trigger_message(conn: &Connection) {
        let msg = crate::models::DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: "u1".to_string(),
            role: crate::models::MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            content: "go".to_string(),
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
        crate::db::discussions::insert_message(conn, "d1", &msg).unwrap();
    }

    /// KT-2026 — the discussion's own agent and exact model, then one Running
    /// dispatch (`agent_override` names another agent, or none = the own one).
    fn seed_running_dispatch(
        conn: &Connection,
        discussion_model: Option<&str>,
        agent_override: Option<&str>,
    ) {
        seed_trigger_message(conn);
        conn.execute(
            "UPDATE discussions SET agent = 'ClaudeCode', model = ?1 WHERE id = 'd1'",
            [discussion_model],
        )
        .unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO agent_dispatch_jobs
                 (id, discussion_id, trigger_message_id, trigger_sort_order, dedupe_key,
                  agent_override_json, status, available_at, created_at, updated_at)
             VALUES ('j1', 'd1', 'u1', 0, 'mention:u1:run', ?1, 'Running', ?2, ?2, ?2)",
            params![agent_override, now],
        )
        .unwrap();
    }

    fn native_rows(conn: &Connection) -> Vec<ParticipantView> {
        list_participant_views(conn, "d1")
            .unwrap()
            .into_iter()
            .filter(|participant| participant.role == "native_resume")
            .collect()
    }

    #[test]
    fn own_agent_running_turn_is_the_main_run_with_its_exact_model() {
        let conn = setup_db();
        seed_running_dispatch(&conn, Some("claude-exact-7"), None);
        let rows = native_rows(&conn);
        assert_eq!(rows.len(), 1, "the own agent's run is one row");
        assert_eq!(rows[0].agent_type, "ClaudeCode");
        assert_eq!(rows[0].presence_state, PresenceState::Running);
        assert!(
            rows[0].is_main_agent,
            "the discussion's own agent is the main run"
        );
        assert_eq!(rows[0].run_model.as_deref(), Some("claude-exact-7"));
    }

    #[test]
    fn own_agent_running_turn_without_exact_model_reports_none_not_a_guess() {
        let conn = setup_db();
        seed_running_dispatch(&conn, None, None);
        let rows = native_rows(&conn);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].is_main_agent);
        assert_eq!(
            rows[0].run_model, None,
            "no exact model: the tier decides, nothing is claimed"
        );
    }

    #[test]
    fn one_off_agent_running_turn_keeps_its_own_row_and_not_the_discussion_model() {
        let conn = setup_db();
        seed_running_dispatch(&conn, Some("claude-exact-7"), Some("\"Ollama\""));
        let rows = native_rows(&conn);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].agent_type, "Ollama");
        assert!(
            !rows[0].is_main_agent,
            "a one-off agent is not the main run"
        );
        assert_eq!(
            rows[0].run_model, None,
            "the discussion's exact model belongs to its own agent only"
        );
    }

    #[test]
    fn own_agent_turn_with_a_per_message_tier_drops_the_exact_model() {
        let conn = setup_db();
        seed_running_dispatch(&conn, Some("claude-exact-7"), None);
        conn.execute(
            "INSERT INTO message_targets
                 (message_id, target_kind, agent_type, connection_id, cli_session_id, position, model_tier)
             VALUES ('u1', 'discussion_agent', 'ClaudeCode', NULL, NULL, 0, 'economy')",
            [],
        )
        .unwrap();
        let rows = native_rows(&conn);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].is_main_agent);
        assert_eq!(
            rows[0].run_model, None,
            "a tier on this turn decides the model: the exact one does not run"
        );
    }

    #[test]
    fn participant_view_walks_listening_dormant_offline() {
        let conn = setup_db();
        create_session(&conn, "d1", "Codex", Some("s1"), "peer").unwrap();

        // Fresh join, nothing proves reachability yet → offline / unknown.
        let v = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].presence_state, PresenceState::Offline);
        assert_eq!(v[0].write_state, WriteState::Unknown);
        assert_eq!(v[0].wake_mode, WakeMode::ExternalPoll);
        assert!(!v[0].read_live);

        // Open wait → listening + read_live.
        set_session_activity(&conn, "d1", "Codex", Some("s1"), "listening", 90).unwrap();
        let v = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(v[0].presence_state, PresenceState::Listening);
        assert!(v[0].read_live);

        // Pacing pause: activity expired but next poll still due → dormant.
        set_session_activity(&conn, "d1", "Codex", Some("s1"), "listening", -1).unwrap();
        set_next_poll_at(
            &conn,
            "d1",
            "Codex",
            Some("s1"),
            Utc::now() + Duration::seconds(60),
        )
        .unwrap();
        let v = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(v[0].presence_state, PresenceState::Dormant);
        assert!(!v[0].read_live, "dormant is not currently reading");

        // A CLI blocked on a local permission dialog cannot keep its old
        // listening lease alive. Even while its next poll remains scheduled,
        // the public capability is explicitly read_live=false.
        assert_ne!(v[0].presence_state, PresenceState::Listening);

        // A landed append flips write-liveness to ok (independent of read side).
        mark_write_ok(&conn, "d1", "Codex", Some("s1"), Utc::now()).unwrap();
        let v = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(v[0].write_state, WriteState::Ok);
        assert!(v[0].last_write_at.is_some());

        // A STALE success decays to unknown — an old write is not current
        // liveness (Codex review #191.2). Backdate last_write_at past the window.
        conn.execute(
            "UPDATE discussion_sessions SET last_write_at = ?1 WHERE disc_id = 'd1'",
            params![(Utc::now() - Duration::seconds(600)).to_rfc3339()],
        )
        .unwrap();
        let v = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(
            v[0].write_state,
            WriteState::Unknown,
            "a stale ok must not read as current write-liveness"
        );

        // Blew past the deadline → offline, never a lingering "connecté".
        set_next_poll_at(
            &conn,
            "d1",
            "Codex",
            Some("s1"),
            Utc::now() - Duration::seconds(600),
        )
        .unwrap();
        let v = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(v[0].presence_state, PresenceState::Offline);
    }

    #[test]
    fn participant_view_hides_offline_siblings_when_same_agent_is_reachable() {
        let conn = setup_db();
        let old_id = create_session(&conn, "d1", "Vibe", Some("v-old"), "peer").unwrap();
        // The row a reconnecting CLI leaves behind: nobody has heard from it.
        backdate_last_seen(&conn, "v-old");
        let live_id = create_session(&conn, "d1", "Vibe", Some("v-live"), "peer").unwrap();
        set_session_activity(&conn, "d1", "Vibe", Some("v-live"), "listening", 90).unwrap();

        let vibe: Vec<_> = list_participant_views(&conn, "d1")
            .unwrap()
            .into_iter()
            .filter(|participant| participant.agent_type == "Vibe")
            .collect();
        assert_eq!(
            vibe.len(),
            1,
            "a reachable Vibe session must mask its stale offline sibling"
        );
        assert_eq!(vibe[0].id, live_id);
        assert_ne!(vibe[0].id, old_id);
        assert_eq!(vibe[0].presence_state, PresenceState::Listening);
    }

    #[test]
    fn participant_view_keeps_only_newest_when_all_same_agent_sessions_are_offline() {
        let conn = setup_db();
        create_session(&conn, "d1", "Vibe", Some("v1"), "peer").unwrap();
        create_session(&conn, "d1", "Vibe", Some("v2"), "peer").unwrap();
        let newest_id = create_session(&conn, "d1", "Vibe", Some("v3"), "peer").unwrap();
        // Reconnect history: every row went silent long ago.
        for session in ["v1", "v2", "v3"] {
            backdate_last_seen(&conn, session);
        }

        let vibe: Vec<_> = list_participant_views(&conn, "d1")
            .unwrap()
            .into_iter()
            .filter(|participant| participant.agent_type == "Vibe")
            .collect();
        assert_eq!(
            vibe.len(),
            1,
            "offline reconnect history must project as one actionable chip"
        );
        assert_eq!(vibe[0].id, newest_id);
        assert_eq!(vibe[0].presence_state, PresenceState::Offline);
    }

    /// A wreck is a row nobody has heard from: past the recently-seen window.
    fn backdate_last_seen(conn: &Connection, session_id: &str) {
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?1 WHERE session_id = ?2",
            params![
                (Utc::now() - RECENTLY_SEEN_WINDOW - Duration::seconds(60)).to_rfc3339(),
                session_id
            ],
        )
        .unwrap();
    }

    #[test]
    fn two_concurrent_sessions_of_one_provider_are_both_shown_while_they_work() {
        // Two Claude CLIs joined to one room, both busy — neither keeps a poll
        // open, so both read Offline. They are alive: their `last_seen` is
        // fresh. Hiding either one made a live peer unmentionable.
        let conn = setup_db();
        let second = create_session(&conn, "d1", "ClaudeCode", Some("c-2"), "peer").unwrap();
        let third = create_session(&conn, "d1", "ClaudeCode", Some("c-3"), "peer").unwrap();

        let claude: Vec<_> = list_participant_views(&conn, "d1")
            .unwrap()
            .into_iter()
            .filter(|participant| participant.agent_type == "ClaudeCode")
            .collect();
        let ids: Vec<i64> = claude.iter().map(|participant| participant.id).collect();
        assert_eq!(
            ids,
            vec![second, third],
            "both live sessions must be projected"
        );
        // And each keeps its own stable number, so both stay addressable.
        assert_eq!(claude[0].cli_ordinal, Some(1));
        assert_eq!(claude[1].cli_ordinal, Some(2));
    }

    #[test]
    fn a_working_session_is_not_hidden_by_a_listening_sibling() {
        // The exact shape of the incident: one session listening, the other
        // working. The first rule used to hide the second.
        let conn = setup_db();
        let working = create_session(&conn, "d1", "ClaudeCode", Some("c-work"), "peer").unwrap();
        let listening =
            create_session(&conn, "d1", "ClaudeCode", Some("c-listen"), "peer").unwrap();
        set_session_activity(&conn, "d1", "ClaudeCode", Some("c-listen"), "listening", 90).unwrap();

        let ids: Vec<i64> = list_participant_views(&conn, "d1")
            .unwrap()
            .into_iter()
            .filter(|participant| participant.agent_type == "ClaudeCode")
            .map(|participant| participant.id)
            .collect();
        assert_eq!(ids, vec![working, listening]);
    }

    #[test]
    fn deferred_obligation_for_absent_agent_surfaces_as_dormant_participant() {
        // 0.9.2-G tie-in: a dispatch deferred by `RuntimeUnavailable` (Pending +
        // runtime_unavailable last_error) for an agent with no live session must
        // appear as an honest "waiting for a runtime" participant, not vanish.
        let conn = setup_db();
        let msg = crate::models::DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            model: None,
            lint_report: None,
            id: "u1".to_string(),
            role: crate::models::MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            content: "@ollama?".to_string(),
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
        crate::db::discussions::insert_message(&conn, "d1", &msg).unwrap();
        let available_at = (Utc::now() + Duration::seconds(30)).to_rfc3339();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO agent_dispatch_jobs
                 (id, discussion_id, trigger_message_id, trigger_sort_order, dedupe_key,
                  agent_override_json, status, available_at, last_error, created_at, updated_at)
             VALUES ('j1', 'd1', 'u1', 0, 'mention:u1:Ollama',
                  '\"Ollama\"', 'Pending', ?1, 'runtime_unavailable: Binary not found', ?2, ?2)",
            params![available_at, now],
        )
        .unwrap();

        let v = list_participant_views(&conn, "d1").unwrap();
        let ob = v
            .iter()
            .find(|p| p.agent_type == "Ollama")
            .expect("the deferred obligation must surface as a participant");
        assert_eq!(ob.presence_state, PresenceState::Dormant);
        assert_eq!(ob.wake_mode, WakeMode::NativeDispatch);
        assert_eq!(ob.session_id, None);
        assert!(!ob.read_live);
        assert_eq!(ob.next_poll_at.as_deref(), Some(available_at.as_str()));

        // A lingering offline row must not mask the native obligation or create
        // a contradictory duplicate chip.
        create_session(&conn, "d1", "Ollama", Some("os1"), "peer").unwrap();
        let v2 = list_participant_views(&conn, "d1").unwrap();
        let ollama: Vec<_> = v2.iter().filter(|p| p.agent_type == "Ollama").collect();
        assert_eq!(ollama.len(), 1, "one actionable chip per absent agent");
        assert_eq!(ollama[0].wake_mode, WakeMode::NativeDispatch);

        // Once the external peer really opens its read channel, it suppresses
        // the synthetic obligation.
        set_session_activity(&conn, "d1", "Ollama", Some("os1"), "listening", 90).unwrap();
        let v3 = list_participant_views(&conn, "d1").unwrap();
        let ollama: Vec<_> = v3.iter().filter(|p| p.agent_type == "Ollama").collect();
        assert_eq!(ollama.len(), 1, "a live session must not be duplicated");
        assert_eq!(ollama[0].presence_state, PresenceState::Listening);
        assert_eq!(ollama[0].wake_mode, WakeMode::ExternalPoll);
    }

    #[test]
    fn resolve_token_disc_returns_disc_for_valid_token() {
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        // The read-only resolver maps a live token → its disc (no consume).
        assert_eq!(
            resolve_token_disc(&conn, &issued.token).unwrap().as_deref(),
            Some("d1")
        );
        // Unknown token → None (the cross-instance "we don't host it" signal).
        assert!(resolve_token_disc(&conn, "kr-join-deadbeef")
            .unwrap()
            .is_none());
    }

    #[test]
    fn resolve_token_disc_rejects_expired_token() {
        let conn = setup_db();
        let plain = "kr-join-expired";
        conn.execute(
            "INSERT INTO discussion_invite_tokens (token_hash, disc_id, created_at, expires_at)
             VALUES (?1, 'd1', ?2, ?2)",
            params![sha256_hex(plain), "2000-01-01T00:00:00+00:00"],
        )
        .unwrap();
        assert!(resolve_token_disc(&conn, plain).unwrap().is_none());
    }

    #[test]
    fn join_disc_session_is_idempotent_and_distinct_per_session() {
        let conn = setup_db();
        // Token-free bind (used for cross-instance mirror discs).
        let pk1 = join_disc_session(&conn, "d1", "ClaudeCode", "sess-1").unwrap();
        let pk2 = join_disc_session(&conn, "d1", "ClaudeCode", "sess-1").unwrap();
        assert_eq!(pk1, pk2, "re-join of same session returns the same pk");
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM discussion_sessions WHERE disc_id='d1' AND session_id='sess-1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "no phantom duplicate session rows");
        let pk3 = join_disc_session(&conn, "d1", "ClaudeCode", "sess-2").unwrap();
        assert_ne!(pk1, pk3, "a different session id is a distinct participant");
    }

    #[test]
    fn resume_rotates_secret_reuses_row_and_invalidates_old_session_identity() {
        let conn = setup_db();
        let invite = create_invite_token(&conn, "d1").unwrap();
        let joined = join_via_token(&conn, &invite.token, "Codex", "old-child-ppid").unwrap();
        assert!(joined.resume_token.starts_with("kr-resume-"));
        let stored: String = conn
            .query_row(
                "SELECT resume_token_hash FROM discussion_sessions WHERE id = ?1",
                params![joined.session_pk],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(stored, joined.resume_token, "database stores only a digest");

        let successor = "kr-resume-11111111111111111111111111111111";
        let resumed = resume_disc_session(
            &conn,
            "Codex",
            &joined.resume_token,
            "new-child-ppid",
            Some(successor),
        )
        .unwrap();
        assert_eq!(
            resumed.session_pk, joined.session_pk,
            "resume updates the same row"
        );
        assert_eq!(resumed.disc_id, "d1");
        assert_ne!(
            resumed.resume_token, joined.resume_token,
            "credential rotates"
        );

        assert_eq!(resumed.resume_token, successor);

        let replay = resume_disc_session(
            &conn,
            "Codex",
            &joined.resume_token,
            "replay-child",
            Some("kr-resume-22222222222222222222222222222222"),
        )
        .unwrap_err();
        assert!(replay.to_string().contains("invalid, replayed"));
        let wrong_agent = resume_disc_session(
            &conn,
            "ClaudeCode",
            &resumed.resume_token,
            "attacker-child",
            Some("kr-resume-33333333333333333333333333333333"),
        )
        .unwrap_err();
        assert!(wrong_agent.to_string().contains("invalid, replayed"));

        set_session_activity(
            &conn,
            "d1",
            "Codex",
            Some("old-child-ppid"),
            "listening",
            60,
        )
        .unwrap();
        let row = list_sessions(&conn, "d1", false).unwrap().pop().unwrap();
        assert_eq!(row.session_id.as_deref(), Some("new-child-ppid"));
        assert!(
            row.activity.is_none(),
            "the superseded child identity cannot refresh presence"
        );
    }

    #[test]
    fn resume_exact_successor_replay_is_idempotent_but_divergence_is_rejected() {
        let conn = setup_db();
        let invite = create_invite_token(&conn, "d1").unwrap();
        let joined = join_via_token(&conn, &invite.token, "Codex", "before").unwrap();
        let next = "kr-resume-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

        let first = resume_disc_session(
            &conn,
            "Codex",
            &joined.resume_token,
            "after-first",
            Some(next),
        )
        .unwrap();
        let replay = resume_disc_session(
            &conn,
            "Codex",
            &joined.resume_token,
            "after-response-loss",
            Some(next),
        )
        .unwrap();
        assert_eq!(replay.session_pk, first.session_pk);
        assert_eq!(replay.resume_token, next);

        let divergent = resume_disc_session(
            &conn,
            "Codex",
            &joined.resume_token,
            "racer",
            Some("kr-resume-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        )
        .unwrap_err();
        assert!(divergent.to_string().contains("invalid, replayed"));

        let row = list_sessions(&conn, "d1", false).unwrap().pop().unwrap();
        assert_eq!(row.session_id.as_deref(), Some("after-response-loss"));
    }

    #[test]
    fn resume_expected_discussion_mismatch_is_rejected_without_mutation() {
        let conn = setup_db();
        let invite = create_invite_token(&conn, "d1").unwrap();
        let joined = join_via_token(&conn, &invite.token, "Codex", "before").unwrap();
        let hash_before: String = conn
            .query_row(
                "SELECT resume_token_hash FROM discussion_sessions WHERE id = ?1",
                [joined.session_pk],
                |row| row.get(0),
            )
            .unwrap();

        let error = resume_disc_session_in_disc(
            &conn,
            "Codex",
            &joined.resume_token,
            "must-not-win",
            Some("kr-resume-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            Some("d-other"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("another discussion"));

        let row = list_sessions(&conn, "d1", false).unwrap().pop().unwrap();
        assert_eq!(row.session_id.as_deref(), Some("before"));
        let hash_after: String = conn
            .query_row(
                "SELECT resume_token_hash FROM discussion_sessions WHERE id = ?1",
                [joined.session_pk],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            hash_after, hash_before,
            "a rejected room must not rotate the secret"
        );

        let valid = resume_disc_session_in_disc(
            &conn,
            "Codex",
            &joined.resume_token,
            "after",
            Some("kr-resume-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            Some("d1"),
        )
        .unwrap();
        assert_eq!(
            valid.disc_id, "d1",
            "the unconsumed credential remains usable"
        );
    }

    #[test]
    fn resume_credential_promotes_unknown_agent_but_never_rewrites_known_agent() {
        let conn = setup_db();
        let invite = create_invite_token(&conn, "d1").unwrap();
        let joined = join_via_token(&conn, &invite.token, "Unknown", "vibe-before").unwrap();

        let resumed = resume_disc_session(
            &conn,
            "Vibe",
            &joined.resume_token,
            "vibe-after",
            Some("kr-resume-dddddddddddddddddddddddddddddddd"),
        )
        .unwrap();
        assert_eq!(resumed.session_pk, joined.session_pk);
        let row = list_sessions(&conn, "d1", false).unwrap().pop().unwrap();
        assert_eq!(row.agent_type, "Vibe");
        assert_eq!(row.session_id.as_deref(), Some("vibe-after"));

        let rewrite = resume_disc_session(
            &conn,
            "Codex",
            &resumed.resume_token,
            "wrong-agent",
            Some("kr-resume-eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"),
        )
        .unwrap_err();
        assert!(rewrite.to_string().contains("invalid, replayed"));
    }

    #[test]
    fn legacy_resume_without_successor_is_non_rotating_and_retryable() {
        let conn = setup_db();
        let invite = create_invite_token(&conn, "d1").unwrap();
        let joined = join_via_token(&conn, &invite.token, "Codex", "before").unwrap();

        let first =
            resume_disc_session(&conn, "Codex", &joined.resume_token, "legacy-one", None).unwrap();
        let retry =
            resume_disc_session(&conn, "Codex", &joined.resume_token, "legacy-two", None).unwrap();
        assert_eq!(first.resume_token, joined.resume_token);
        assert_eq!(retry.resume_token, joined.resume_token);
        assert_eq!(first.session_pk, retry.session_pk);
    }

    #[test]
    fn resuming_one_same_agent_peer_never_supersedes_its_sibling() {
        let conn = setup_db();
        let invite = create_invite_token(&conn, "d1").unwrap();
        let first = join_via_token(&conn, &invite.token, "Codex", "codex-a-old").unwrap();
        let second = join_via_token(&conn, &invite.token, "Codex", "codex-b").unwrap();

        let resumed = resume_disc_session(
            &conn,
            "Codex",
            &first.resume_token,
            "codex-a-new",
            Some("kr-resume-cccccccccccccccccccccccccccccccc"),
        )
        .unwrap();
        assert_eq!(resumed.session_pk, first.session_pk);

        let rows = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(rows.len(), 2, "two legitimate Codex peers remain active");
        assert!(rows
            .iter()
            .any(|r| r.session_id.as_deref() == Some("codex-a-new")));
        assert!(rows
            .iter()
            .any(|r| r.session_id.as_deref() == Some("codex-b")));
        assert_ne!(first.session_pk, second.session_pk);
    }

    #[test]
    fn list_sessions_surfaces_last_seen_for_presence_freshness() {
        let conn = setup_db();
        // A bound session starts with no heartbeat…
        join_disc_session(&conn, "d1", "ClaudeCode", "sess-1").unwrap();
        let before = list_sessions(&conn, "d1", false).unwrap();
        let s = before
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-1"))
            .unwrap();
        assert!(s.last_seen.is_none(), "no activity yet → last_seen None");
        // …and after a heartbeat (every disc_append calls this), it's surfaced
        // so the UI can show "active" vs "silent" instead of a dead-looking room.
        touch_session_by_agent(&conn, "d1", "ClaudeCode").unwrap();
        let after = list_sessions(&conn, "d1", false).unwrap();
        let s = after
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-1"))
            .unwrap();
        assert!(
            s.last_seen.is_some(),
            "heartbeat must surface in list_sessions"
        );
    }

    #[test]
    fn session_activity_is_set_cleared_and_expires_at_read_time() {
        // 0.8.12 PR B — the activity placeholder lifecycle.
        let conn = setup_db();
        join_disc_session(&conn, "d1", "ClaudeCode", "sess-1").unwrap();

        // No activity until a wait opens.
        let s = &list_sessions(&conn, "d1", false).unwrap()[0];
        assert!(s.activity.is_none());

        // "listening" with a live TTL surfaces.
        set_session_activity(&conn, "d1", "ClaudeCode", None, "listening", 60).unwrap();
        let s = &list_sessions(&conn, "d1", false).unwrap()[0];
        assert_eq!(s.activity.as_deref(), Some("listening"));

        // clear (disc_append / disc_leave) removes it instantly.
        clear_session_activity(&conn, "d1", "ClaudeCode", None).unwrap();
        let s = &list_sessions(&conn, "d1", false).unwrap()[0];
        assert!(s.activity.is_none(), "cleared activity must vanish");

        // An EXPIRED activity reads as None — read-side expiry, no reaper.
        set_session_activity(&conn, "d1", "ClaudeCode", None, "reading", -1).unwrap();
        let s = &list_sessions(&conn, "d1", false).unwrap()[0];
        assert!(s.activity.is_none(), "expired activity must read as None");
    }

    #[test]
    fn session_activity_is_scoped_to_one_session_of_the_agent_type() {
        // Copilot round 9: two concurrent sessions of the SAME agent type
        // (multi-machine) must not inherit each other's placeholder.
        let conn = setup_db();
        join_disc_session(&conn, "d1", "ClaudeCode", "sess-mac").unwrap();
        conn.execute(
            "INSERT INTO discussion_sessions
                (disc_id, agent_type, session_id, role, status, joined_at)
             VALUES ('d1', 'ClaudeCode', 'sess-wsl', 'peer', 'active', datetime('now'))",
            [],
        )
        .unwrap();

        set_session_activity(&conn, "d1", "ClaudeCode", Some("sess-mac"), "listening", 60).unwrap();
        let rows = list_sessions(&conn, "d1", false).unwrap();
        let mac = rows
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-mac"))
            .unwrap();
        let wsl = rows
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-wsl"))
            .unwrap();
        assert_eq!(mac.activity.as_deref(), Some("listening"));
        assert!(
            wsl.activity.is_none(),
            "the sibling session must not inherit the placeholder"
        );

        // Scoped clear removes only the targeted session's activity.
        set_session_activity(&conn, "d1", "ClaudeCode", Some("sess-wsl"), "reading", 60).unwrap();
        clear_session_activity(&conn, "d1", "ClaudeCode", Some("sess-mac")).unwrap();
        let rows = list_sessions(&conn, "d1", false).unwrap();
        let mac = rows
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-mac"))
            .unwrap();
        let wsl = rows
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-wsl"))
            .unwrap();
        assert!(mac.activity.is_none());
        assert_eq!(
            wsl.activity.as_deref(),
            Some("reading"),
            "scoped clear spares the sibling"
        );
    }

    #[test]
    fn session_activity_only_touches_active_sessions() {
        let conn = setup_db();
        let pk = create_session(&conn, "d1", "Codex", Some("sess-c"), "peer").unwrap();
        set_session_status(&conn, pk, "paused").unwrap();
        set_session_activity(&conn, "d1", "Codex", None, "listening", 60).unwrap();
        let all = list_sessions(&conn, "d1", false).unwrap();
        let s = all
            .iter()
            .find(|s| s.session_id.as_deref() == Some("sess-c"))
            .unwrap();
        assert!(
            s.activity.is_none(),
            "a paused session is not a live listener"
        );
    }

    #[test]
    fn join_disc_session_rebinds_session_across_discs() {
        // Regression: the partial unique index idx_disc_sessions_session_active
        // is GLOBAL across discs, so a bridge session already active on one disc
        // that joins a second one (e.g. a freshly mirrored cross-instance disc)
        // must release the first binding rather than trip the unique constraint.
        let conn = setup_db();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, created_at, updated_at)
             VALUES ('d2', 'p1', 'Mirror disc', ?1, ?1)",
            params![now],
        )
        .unwrap();

        let pk_d1 = join_disc_session(&conn, "d1", "ClaudeCode", "sess-1").unwrap();
        // Previously panicked here with UNIQUE constraint failed.
        let pk_d2 = join_disc_session(&conn, "d2", "ClaudeCode", "sess-1").unwrap();
        assert_ne!(pk_d1, pk_d2, "the new disc gets its own active row");

        // The old binding is released, exactly one active binding remains.
        let active: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM discussion_sessions
                  WHERE agent_type='ClaudeCode' AND session_id='sess-1' AND status != 'left'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(active, 1, "a bridge session is active in exactly one room");
        let d1_status: String = conn
            .query_row(
                "SELECT status FROM discussion_sessions WHERE id = ?1",
                params![pk_d1],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(d1_status, "left", "the previous binding is marked left");
    }

    #[test]
    fn migration_backfills_owner_row_for_existing_sourced_disc() {
        // Pre-condition : if a disc was created with source_agent set
        // (via migration 054), the new migration 060 must seed one
        // owner row for it. setup_db's disc has no source_agent so
        // it gets 0 seed rows — we add one manually with source_agent
        // and re-run migrations to assert.
        let conn = Connection::open_in_memory().unwrap();
        // Run migrations UP TO 059 only (we want to insert a sourced
        // disc BEFORE 060 fires). Simulated by running all then
        // hand-deleting the seed row we'd otherwise inherit.
        migrations::run(&conn).unwrap();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p2', 'Test', '/tmp', ?1, ?1)",
            params![now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO discussions
                (id, project_id, title, source_agent, source_session_id, created_at, updated_at)
             VALUES ('d2', 'p2', 'Sourced disc', 'ClaudeCode', 'sess-abc', ?1, ?1)",
            params![now],
        )
        .unwrap();
        // Simulate the migration backfill on the new row by replaying
        // the INSERT…SELECT clause (the migration ran but on an empty
        // discussions table earlier). This guards the SELECT clause
        // logic, which is what we actually want to test.
        conn.execute(
            "INSERT INTO discussion_sessions
                (disc_id, agent_type, session_id, role, status, joined_at)
             SELECT id, source_agent, source_session_id, 'owner', 'active', created_at
               FROM discussions
              WHERE id = 'd2'",
            [],
        )
        .unwrap();
        let sessions = list_sessions(&conn, "d2", false).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].agent_type, "ClaudeCode");
        assert_eq!(sessions[0].session_id.as_deref(), Some("sess-abc"));
        assert_eq!(sessions[0].role, "owner");
        assert_eq!(sessions[0].status, "active");
    }

    #[test]
    fn create_session_returns_rowid_and_is_listable() {
        let conn = setup_db();
        let id = create_session(&conn, "d1", "Codex", Some("sess-1"), "peer").unwrap();
        assert!(id > 0);
        let list = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].agent_type, "Codex");
        assert_eq!(list[0].role, "peer");
        assert_eq!(list[0].status, "active");
        // KT-37 — a fresh session has no declared model (never a guess).
        assert_eq!(list[0].model, None);
    }

    #[test]
    fn set_session_model_records_and_updates_declared_model() {
        // KT-37 — a JOIN participant may DECLARE its model. Declared at join,
        // durable: a real value sets it, a later explicit value updates it, and
        // the list + participant view both surface it. Omission never reaches
        // this writer (the join handler only calls it for a real declaration),
        // so a prior value is never overwritten by an absent one.
        let conn = setup_db();
        let id = create_session(&conn, "d1", "Codex", Some("sess-1"), "peer").unwrap();
        assert_eq!(list_sessions(&conn, "d1", false).unwrap()[0].model, None);

        set_session_model(&conn, id, "gpt-5-codex").unwrap();
        assert_eq!(
            list_sessions(&conn, "d1", false).unwrap()[0]
                .model
                .as_deref(),
            Some("gpt-5-codex")
        );

        set_session_model(&conn, id, "gpt-5-codex-high").unwrap();
        let views = list_participant_views(&conn, "d1").unwrap();
        assert_eq!(
            views.iter().find(|v| v.id == id).unwrap().model.as_deref(),
            Some("gpt-5-codex-high"),
            "the participant view surfaces the declared model"
        );
    }

    #[test]
    fn create_session_rejects_invalid_role() {
        let conn = setup_db();
        let err = create_session(&conn, "d1", "Codex", Some("sess-1"), "admin").unwrap_err();
        assert!(err.to_string().contains("invalid role"));
    }

    #[test]
    fn mark_session_left_is_idempotent() {
        let conn = setup_db();
        let id = create_session(&conn, "d1", "Codex", Some("sess-1"), "peer").unwrap();
        mark_session_left(&conn, id).unwrap();
        mark_session_left(&conn, id).unwrap(); // no-op
        let active = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(active.len(), 0, "left session must not show in active list");
        let all = list_sessions(&conn, "d1", true).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].status, "left");
        assert!(all[0].left_at.is_some());
    }

    #[test]
    fn set_session_status_toggles_active_paused() {
        let conn = setup_db();
        let id = create_session(&conn, "d1", "Codex", Some("sess-1"), "peer").unwrap();
        set_session_status(&conn, id, "paused").unwrap();
        let list = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(list[0].status, "paused");
        set_session_status(&conn, id, "active").unwrap();
        let list2 = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(list2[0].status, "active");
    }

    #[test]
    fn find_active_session_by_cli_returns_match() {
        let conn = setup_db();
        create_session(&conn, "d1", "Codex", Some("sess-X"), "peer").unwrap();
        let hit = find_active_session(&conn, "Codex", "sess-X").unwrap();
        assert!(hit.is_some());
        let miss = find_active_session(&conn, "Codex", "sess-other").unwrap();
        assert!(miss.is_none());
    }

    #[test]
    fn find_active_session_excludes_left_sessions() {
        let conn = setup_db();
        let id = create_session(&conn, "d1", "Codex", Some("sess-X"), "peer").unwrap();
        mark_session_left(&conn, id).unwrap();
        let hit = find_active_session(&conn, "Codex", "sess-X").unwrap();
        assert!(hit.is_none(), "left sessions must not match");
    }

    #[test]
    fn count_active_participants_ignores_left() {
        let conn = setup_db();
        create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        create_session(&conn, "d1", "Codex", Some("b"), "peer").unwrap();
        let id3 = create_session(&conn, "d1", "GeminiCli", Some("c"), "peer").unwrap();
        mark_session_left(&conn, id3).unwrap();
        assert_eq!(count_active_participants(&conn, "d1").unwrap(), 2);
    }

    #[test]
    fn count_live_participants_only_counts_active() {
        // Double-responder guard (2026-06-04): only `active` sessions are
        // live responders. `paused` (won't reply) and `left` must NOT count,
        // else Kronn would wrongly suppress its own auto-response.
        let conn = setup_db();
        let id_active = create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        let id_paused = create_session(&conn, "d1", "Codex", Some("b"), "peer").unwrap();
        let id_left = create_session(&conn, "d1", "GeminiCli", Some("c"), "peer").unwrap();
        set_session_status(&conn, id_paused, "paused").unwrap();
        mark_session_left(&conn, id_left).unwrap();
        // active=1, paused=1, left=1
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            1,
            "only the active session is a live responder"
        );
        assert_eq!(
            count_active_participants(&conn, "d1").unwrap(),
            2,
            "active+paused for the UI badge"
        );
        // Pausing the last active one → no live responder (Kronn should auto-spawn).
        set_session_status(&conn, id_active, "paused").unwrap();
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            0,
            "all paused → no live responder"
        );
    }

    #[test]
    fn count_live_participants_for_agent_is_target_specific() {
        let conn = setup_db();
        create_session(&conn, "d1", "ClaudeCode", Some("claude"), "owner").unwrap();
        let codex = create_session(&conn, "d1", "Codex", Some("codex"), "peer").unwrap();

        assert_eq!(
            count_live_participants_for_agent(&conn, "d1", "ClaudeCode").unwrap(),
            1
        );
        assert_eq!(
            count_live_participants_for_agent(&conn, "d1", "Codex").unwrap(),
            1
        );
        assert_eq!(
            count_live_participants_for_agent(&conn, "d1", "GeminiCli").unwrap(),
            0
        );

        set_session_status(&conn, codex, "paused").unwrap();
        assert_eq!(
            count_live_participants_for_agent(&conn, "d1", "Codex").unwrap(),
            0,
            "a paused target cannot answer the mention"
        );
    }

    #[test]
    fn count_live_participants_is_presence_sticky() {
        // PRESENCE-STICKY (2026-06-08): an `active` session counts no matter
        // how old its last_seen is — a turn-based CLI peer idles for many
        // minutes between human turns but is NOT gone. The earlier 300s
        // window wrongly dropped it → double-responder. Only `paused`/`left`
        // stop counting.
        let conn = setup_db();
        let id_fresh = create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        let id_old = create_session(&conn, "d1", "Codex", Some("b"), "peer").unwrap();
        // Force the peer's heartbeat to 48 min ago (the ca495847 repro gap) —
        // well past the OLD 5min window, but it must STILL count now.
        let old_ts = (Utc::now() - Duration::minutes(48)).to_rfc3339();
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?2 WHERE id = ?1",
            params![id_old, old_ts],
        )
        .unwrap();
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            2,
            "an idle-but-active peer still counts (sticky)"
        );

        // paused / left drop out.
        set_session_status(&conn, id_fresh, "paused").unwrap();
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            1,
            "paused no longer a live responder"
        );
        mark_session_left(&conn, id_old).unwrap();
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            0,
            "left no longer a live responder"
        );
    }

    #[test]
    fn eligible_responders_track_activity_not_sticky_membership() {
        // 0.9.2-G: responder eligibility is DISTINCT from sticky membership.
        // A member (`active`) with no fresh server activity is still counted
        // as a member (sticky, unchanged) but is NOT an eligible responder —
        // so it can't force the room into silence.
        let conn = setup_db();
        let claude = create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        let _codex = create_session(&conn, "d1", "Codex", Some("b"), "peer").unwrap();

        // Freshly joined: both are sticky members, but neither has a live
        // long-poll yet → zero eligible responders.
        assert_eq!(count_live_participants(&conn, "d1").unwrap(), 2);
        assert_eq!(
            count_eligible_responders(&conn, "d1").unwrap(),
            0,
            "a member with no live activity is not an eligible responder"
        );

        // Codex opens a long-poll (listening, fresh) → eligible; Claude idle.
        set_session_activity(&conn, "d1", "Codex", Some("b"), "listening", 90).unwrap();
        assert_eq!(count_eligible_responders(&conn, "d1").unwrap(), 1);
        assert_eq!(
            count_eligible_responders_for_agent(&conn, "d1", "Codex").unwrap(),
            1
        );
        assert_eq!(
            count_eligible_responders_for_agent(&conn, "d1", "ClaudeCode").unwrap(),
            0,
            "an idle member is not an eligible responder for its @mention"
        );
        // Sticky membership is unchanged by eligibility.
        assert_eq!(count_live_participants(&conn, "d1").unwrap(), 2);

        // `reading` (delivered, reply in progress) is eligible too.
        set_session_activity(&conn, "d1", "ClaudeCode", Some("a"), "reading", 90).unwrap();
        assert_eq!(count_eligible_responders(&conn, "d1").unwrap(), 2);

        // Expired activity → no longer eligible, but STILL a sticky member.
        set_session_activity(&conn, "d1", "Codex", Some("b"), "listening", -100).unwrap();
        assert_eq!(
            count_eligible_responders_for_agent(&conn, "d1", "Codex").unwrap(),
            0,
            "expired activity is not an eligible responder"
        );
        assert_eq!(
            count_live_participants_for_agent(&conn, "d1", "Codex").unwrap(),
            1,
            "expired activity remains a sticky member"
        );

        // paused drops out of both.
        set_session_status(&conn, claude, "paused").unwrap();
        assert_eq!(
            count_eligible_responders_for_agent(&conn, "d1", "ClaudeCode").unwrap(),
            0,
            "paused is neither a member nor an eligible responder"
        );
    }

    #[test]
    fn waiting_responder_is_eligible_until_its_next_poll_grace_expires() {
        let conn = setup_db();
        create_session(&conn, "d1", "ClaudeCode", Some("paced"), "peer").unwrap();

        // A timed-out long poll leaves a raw `waiting` marker. Its activity TTL
        // may expire before the wider presence grace, but next_poll_at remains
        // the server's durable promise that this peer will poll again.
        set_session_activity(&conn, "d1", "ClaudeCode", Some("paced"), "waiting", -1).unwrap();
        set_next_poll_at(
            &conn,
            "d1",
            "ClaudeCode",
            Some("paced"),
            Utc::now() + Duration::seconds(60),
        )
        .unwrap();
        assert_eq!(
            count_eligible_responders_for_agent(&conn, "d1", "ClaudeCode").unwrap(),
            1,
            "a peer inside its server-paced wait still owns the next turn"
        );

        set_next_poll_at(
            &conn,
            "d1",
            "ClaudeCode",
            Some("paced"),
            Utc::now() - NEXT_POLL_GRACE - Duration::seconds(1),
        )
        .unwrap();
        assert_eq!(
            count_eligible_responders_for_agent(&conn, "d1", "ClaudeCode").unwrap(),
            0,
            "an overdue waiting peer must stop suppressing the native fallback"
        );
        assert_eq!(
            count_live_participants_for_agent(&conn, "d1", "ClaudeCode").unwrap(),
            1,
            "responder expiry must not erase sticky room membership"
        );
    }

    #[test]
    fn reap_abandoned_sessions_retires_only_long_dead_active_rows() {
        // The crashed-peer safety valve for presence-sticky: a session idle
        // beyond SESSION_ABANDON_SECS (24h) is marked 'left' so it stops
        // pinning the gate. A recently-active peer is untouched.
        let conn = setup_db();
        let id_recent = create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        let id_dead = create_session(&conn, "d1", "Codex", Some("b"), "peer").unwrap();
        // Recent peer: last_seen 1h ago (well within 24h) → kept.
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?2 WHERE id = ?1",
            params![id_recent, (Utc::now() - Duration::hours(1)).to_rfc3339()],
        )
        .unwrap();
        // Dead ghost: last_seen 3 days ago → reaped.
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?2 WHERE id = ?1",
            params![id_dead, (Utc::now() - Duration::days(3)).to_rfc3339()],
        )
        .unwrap();

        let reaped = reap_abandoned_sessions(&conn).unwrap();
        assert_eq!(reaped, 1, "only the 3-day-old ghost is retired");
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            1,
            "recent peer still live, ghost gone"
        );
        // Idempotent: a second pass reaps nothing.
        assert_eq!(reap_abandoned_sessions(&conn).unwrap(), 0, "idempotent");
    }

    /// I8: if the system clock is BEHIND the newest recorded activity (a session
    /// heartbeated "in the future" = the clock rolled back), reaping must skip —
    /// a transient wrong clock must never retire live sessions.
    #[test]
    fn reap_skips_when_clock_is_behind_recorded_activity() {
        let conn = setup_db();
        let id_future = create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        let id_ghost = create_session(&conn, "d1", "Codex", Some("b"), "peer").unwrap();
        // Newest activity is in the FUTURE → now < newest → suspected skew.
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?2 WHERE id = ?1",
            params![id_future, (Utc::now() + Duration::hours(1)).to_rfc3339()],
        )
        .unwrap();
        // A normally-reapable 3-day-old ghost — must be spared while skew suspected.
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?2 WHERE id = ?1",
            params![id_ghost, (Utc::now() - Duration::days(3)).to_rfc3339()],
        )
        .unwrap();

        assert_eq!(
            reap_abandoned_sessions(&conn).unwrap(),
            0,
            "clock behind activity → skip reap"
        );
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            2,
            "no session reaped under suspected skew"
        );
    }

    /// I8: if `now` is absurdly far AHEAD of all recorded activity (>10 years — a
    /// garbage/far-future clock), skip rather than mass-reap every session.
    #[test]
    fn reap_skips_when_clock_is_absurdly_ahead_of_activity() {
        let conn = setup_db();
        let id = create_session(&conn, "d1", "ClaudeCode", Some("a"), "owner").unwrap();
        conn.execute(
            "UPDATE discussion_sessions SET last_seen = ?2 WHERE id = ?1",
            params![
                id,
                (Utc::now() - Duration::days(SESSION_SKEW_SANITY_DAYS + 30)).to_rfc3339()
            ],
        )
        .unwrap();

        assert_eq!(
            reap_abandoned_sessions(&conn).unwrap(),
            0,
            "clock absurdly ahead → skip reap"
        );
        assert_eq!(
            count_live_participants(&conn, "d1").unwrap(),
            1,
            "session spared under suspected skew"
        );
    }

    #[test]
    fn create_invite_token_yields_kr_join_prefix() {
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        assert!(
            issued.token.starts_with("kr-join-"),
            "token = {}",
            issued.token
        );
        assert_eq!(issued.disc_id, "d1");
        // Plain token must NOT be stored in DB.
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM discussion_invite_tokens
                  WHERE token_hash = ?1",
                params![issued.token],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            count, 0,
            "plain token must never appear in token_hash column"
        );
        // The HASH should exist.
        let hash = sha256_hex(&issued.token);
        let count_by_hash: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM discussion_invite_tokens
                  WHERE token_hash = ?1",
                params![hash],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_by_hash, 1);
    }

    #[test]
    fn consume_invite_token_is_multi_use_within_ttl() {
        // 0.8.6 fix 2026-05-21 — tokens are NOT single-use anymore.
        // Same token can be consumed by N peers within its 10-min TTL.
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        let session_a = create_session(&conn, "d1", "Codex", Some("sess-a"), "peer").unwrap();
        let session_b = create_session(&conn, "d1", "GeminiCli", Some("sess-b"), "peer").unwrap();

        // First use OK.
        assert_eq!(
            consume_invite_token(&conn, &issued.token, session_a).unwrap(),
            "d1"
        );
        // Second use ALSO OK (different agent reusing the same invite link).
        assert_eq!(
            consume_invite_token(&conn, &issued.token, session_b).unwrap(),
            "d1"
        );
    }

    #[test]
    fn consume_invite_token_records_first_use_only_for_audit() {
        // Audit trail : the token row tracks WHO used it first.
        // Subsequent uses don't overwrite the audit columns.
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        let session_a = create_session(&conn, "d1", "Codex", Some("sess-a"), "peer").unwrap();
        let session_b = create_session(&conn, "d1", "GeminiCli", Some("sess-b"), "peer").unwrap();

        consume_invite_token(&conn, &issued.token, session_a).unwrap();
        consume_invite_token(&conn, &issued.token, session_b).unwrap();

        let first_user_pk: i64 = conn
            .query_row(
                "SELECT used_by_session_id FROM discussion_invite_tokens
              WHERE disc_id = 'd1' LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            first_user_pk, session_a,
            "audit column must record FIRST use, not last",
        );
    }

    #[test]
    fn consume_invite_token_rejects_unknown_token() {
        let conn = setup_db();
        let _ = create_session(&conn, "d1", "Codex", Some("sess"), "peer").unwrap();
        let err = consume_invite_token(&conn, "kr-join-totallymadeup", 1).unwrap_err();
        assert!(err.to_string().contains("not found"));
    }

    #[test]
    fn consume_invite_token_rejects_expired_token() {
        let conn = setup_db();
        let session_id = create_session(&conn, "d1", "Codex", Some("sess"), "peer").unwrap();
        // Insert an expired token directly (bypass create_invite_token's
        // chrono::Utc::now to forge the past).
        let plain = "kr-join-expiredtokenfortest";
        let hash = sha256_hex(plain);
        let created = (Utc::now() - Duration::seconds(1200)).to_rfc3339();
        let expired = (Utc::now() - Duration::seconds(600)).to_rfc3339();
        conn.execute(
            "INSERT INTO discussion_invite_tokens
                (token_hash, disc_id, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![hash, "d1", created, expired],
        )
        .unwrap();
        let err = consume_invite_token(&conn, plain, session_id).unwrap_err();
        assert!(err.to_string().contains("expired"), "got: {err}");
    }

    #[test]
    fn join_via_token_atomically_creates_session_and_marks_token_used() {
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        let result = join_via_token(&conn, &issued.token, "Codex", "sess-peer-1").unwrap();
        assert_eq!(result.disc_id, "d1");
        assert!(result.session_pk > 0);

        // Session row visible.
        let sessions = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].agent_type, "Codex");
        assert_eq!(sessions[0].role, "peer");
        assert_eq!(sessions[0].status, "active");

        // Token marked used.
        let used: Option<String> = conn
            .query_row(
                "SELECT used_at FROM discussion_invite_tokens WHERE id = (
                    SELECT id FROM discussion_invite_tokens WHERE disc_id = 'd1'
                 )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(used.is_some());
    }

    /// KT-1962: joining again as a session active in the room reissues its
    /// credential, so a launch does it only for a session it holds.
    #[test]
    fn a_launch_joins_again_only_as_a_session_it_holds() {
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        let first = join_via_token(&conn, &issued.token, "ClaudeCode", "sess-A").unwrap();
        let hash_of = |pk: i64| -> String {
            conn.query_row(
                "SELECT resume_token_hash FROM discussion_sessions WHERE id = ?1",
                [pk],
                |row| row.get(0),
            )
            .unwrap()
        };
        let kept = hash_of(first.session_pk);
        for held in [&[][..], &[first.session_pk + 1][..]] {
            let refused =
                join_via_token_as(&conn, &issued.token, "ClaudeCode", "sess-A", Some(held))
                    .unwrap_err();
            assert_eq!(refused.to_string(), SESSION_HELD_ELSEWHERE);
            assert_eq!(hash_of(first.session_pk), kept, "the credential is kept");
        }
        // The launch that holds it, a caller without a token, and a new
        // session of any launch join as before.
        let held = [first.session_pk];
        let again =
            join_via_token_as(&conn, &issued.token, "ClaudeCode", "sess-A", Some(&held)).unwrap();
        assert_eq!(again.session_pk, first.session_pk);
        assert!(join_via_token(&conn, &issued.token, "ClaudeCode", "sess-A").is_ok());
        let fresh =
            join_via_token_as(&conn, &issued.token, "ClaudeCode", "sess-B", Some(&[])).unwrap();
        assert_ne!(fresh.session_pk, first.session_pk);

        // Through another room: the join would end the session where it is
        // and hand its name to the caller.
        conn.execute(
            "INSERT INTO discussions(id, title, created_at, updated_at)
             VALUES ('d-other', 'other', 'now', 'now')",
            [],
        )
        .unwrap();
        let elsewhere = create_invite_token(&conn, "d-other").unwrap();
        let refused = join_via_token_as(&conn, &elsewhere.token, "ClaudeCode", "sess-A", Some(&[]))
            .unwrap_err();
        assert_eq!(refused.to_string(), SESSION_HELD_ELSEWHERE);
        let status: String = conn
            .query_row(
                "SELECT status FROM discussion_sessions WHERE id = ?1",
                [first.session_pk],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "active", "the session stays where it is");
        // A room joined through a contact, without an invite: the same rule,
        // in the join's own transaction.
        for (room, held, taken) in [
            ("d1", Some(&[][..]), false),
            ("d-other", Some(&[][..]), false),
            ("d1", Some(&held[..]), true),
            ("d1", None, true),
        ] {
            let joined = join_disc_session_resumable_as(&conn, room, "ClaudeCode", "sess-A", held);
            assert_eq!(joined.is_ok(), taken, "{room} {held:?}");
        }
        // Its holder moves it.
        let moved = join_via_token_as(&conn, &elsewhere.token, "ClaudeCode", "sess-A", Some(&held))
            .unwrap();
        assert_eq!(moved.disc_id, "d-other");
    }

    #[test]
    fn join_via_token_is_multi_use_within_ttl() {
        // 0.8.6 fix 2026-05-21 — multi-use token. 3 peers can join
        // with the same token within the TTL window. Lets the user
        // click [+ Inviter] once for N peers.
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();

        let r1 = join_via_token(&conn, &issued.token, "ClaudeCode", "sess-A").unwrap();
        let r2 = join_via_token(&conn, &issued.token, "Codex", "sess-B").unwrap();
        let r3 = join_via_token(&conn, &issued.token, "GeminiCli", "sess-C").unwrap();

        // 3 distinct sessions, all on the same disc.
        assert_eq!(r1.disc_id, "d1");
        assert_eq!(r2.disc_id, "d1");
        assert_eq!(r3.disc_id, "d1");
        assert_ne!(r1.session_pk, r2.session_pk);
        assert_ne!(r2.session_pk, r3.session_pk);

        let sessions = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(sessions.len(), 3);
        let agents: Vec<&str> = sessions.iter().map(|s| s.agent_type.as_str()).collect();
        assert!(agents.contains(&"ClaudeCode"));
        assert!(agents.contains(&"Codex"));
        assert!(agents.contains(&"GeminiCli"));
    }

    #[test]
    fn join_via_token_is_idempotent_on_same_session_pair() {
        // Same (agent_type, session_id) joining twice with the same
        // token → return the existing pk, don't insert a duplicate.
        // Guards against flaky-network retry duplicates.
        let conn = setup_db();
        let issued = create_invite_token(&conn, "d1").unwrap();
        let r1 = join_via_token(&conn, &issued.token, "Codex", "sess-X").unwrap();
        let r2 = join_via_token(&conn, &issued.token, "Codex", "sess-X").unwrap();
        assert_eq!(r1.session_pk, r2.session_pk, "same pk on re-join");
        let sessions = list_sessions(&conn, "d1", false).unwrap();
        assert_eq!(sessions.len(), 1, "no phantom duplicate row");
    }

    #[test]
    fn join_via_token_rolls_back_session_when_token_expired() {
        let conn = setup_db();
        // Forge an expired token directly.
        let plain = "kr-join-deadtokenfortesting";
        let hash = sha256_hex(plain);
        let created = (Utc::now() - Duration::seconds(1200)).to_rfc3339();
        let expired = (Utc::now() - Duration::seconds(600)).to_rfc3339();
        conn.execute(
            "INSERT INTO discussion_invite_tokens
                (token_hash, disc_id, created_at, expires_at)
             VALUES (?1, 'd1', ?2, ?3)",
            params![hash, created, expired],
        )
        .unwrap();

        let err = join_via_token(&conn, plain, "Codex", "sess-X").unwrap_err();
        assert!(err.to_string().contains("expired"));
        let sessions = list_sessions(&conn, "d1", true).unwrap();
        assert_eq!(sessions.len(), 0, "expired token must not seed a session");
    }

    #[test]
    fn sha256_hex_is_deterministic_and_hex_shaped() {
        let a = sha256_hex("abc");
        let b = sha256_hex("abc");
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
