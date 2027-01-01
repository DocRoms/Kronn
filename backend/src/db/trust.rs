//! KT-1492 — trust levels: where a human set them, which one is in force for a
//! room or a workflow, and the journal of what a level granted on its own.
//!
//! Only the human routes call [`set_level`] and [`clear_level`]; an agent's
//! token has no route to them without a valid strong-confirmation code. Gates
//! call [`grant`], which fails closed: an unreadable setting never grants.
//! What a level approves runs under the vault sandbox when the host has one
//! (`core::trust_sandbox`).
//!
//! Lowering a level withdraws what it granted: every grant is journalled with
//! the kind and id of the object it approved, stays `active` while that object
//! holds the approval, and [`set_level`] / [`clear_level`] / [`delete_and_withdraw`]
//! take the approval back and journal a `withdrawn` line for each. A grant is
//! judged by the level now in force for the room or workflow it came from, not
//! by the scope that first gave it: a room set to Standard takes back what it
//! got from the instance, and an unrelated room keeps its own.
//!
//! A gate that approves an object grants and writes in one transaction
//! ([`grant_and_write`]) on the one database connection, so a level lowered
//! meanwhile either comes first (nothing is approved) or comes after (the
//! approval is withdrawn): no approval escapes the journal.

use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};

use crate::core::trust as policy;
use serde::{Deserialize, Serialize};

use crate::models::{
    EffectiveTrust, TrustApproval, TrustAuditEntry, TrustLevel, TrustProofKind, TrustProofRefusal,
    TrustScope, TrustSetBy, TrustSetting, TrustWithdrawal,
};

/// Who is asking a gate: the rooms and the workflow run of an agent's launch.
/// Nothing known (a human, a peer) resolves to the instance level alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrustOrigin {
    pub discussion_ids: Vec<String>,
    pub workflow_run_id: Option<String>,
    pub workflow_id: Option<String>,
    pub project_id: Option<String>,
}

impl TrustOrigin {
    pub fn room(discussion_id: &str) -> Self {
        Self {
            discussion_ids: vec![discussion_id.to_owned()],
            ..Self::default()
        }
    }

    pub fn workflow(workflow_id: &str) -> Self {
        Self {
            workflow_id: Some(workflow_id.to_owned()),
            ..Self::default()
        }
    }
}

fn scope_key(scope: TrustScope, scope_id: Option<&str>) -> String {
    match scope {
        TrustScope::Instance => String::new(),
        _ => scope_id.unwrap_or_default().to_owned(),
    }
}

/// A scope's own setting, if a human set one.
pub fn get_setting(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
) -> Result<TrustSetting> {
    let key = scope_key(scope, scope_id);
    let row: Option<(String, String, String, bool)> = conn
        .query_row(
            "SELECT level, set_by, set_at, grants FROM trust_settings \
             WHERE scope = ?1 AND scope_id = ?2",
            params![scope.as_str(), key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let (level, set_by, set_at, grants) = match row {
        Some((level, by, at, grants)) => (TrustLevel::parse(&level), Some(by), Some(at), grants),
        None => (None, None, None, true),
    };
    Ok(TrustSetting {
        scope,
        scope_id: (scope != TrustScope::Instance).then_some(key),
        level,
        set_by,
        set_at,
        grants,
    })
}

/// The instance level: Standard until a human chooses another (a level that
/// only confines has nothing wider to lower).
pub fn instance_level(conn: &Connection) -> Result<TrustLevel> {
    let setting = get_setting(conn, TrustScope::Instance, None)?;
    Ok(match setting.level {
        Some(level) if setting.grants => level,
        _ => TrustLevel::Standard,
    })
}

/// Whether a level write passed the raise gates: only then may its row grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gated {
    Yes,
    No,
}

/// Whether a written row grants (KT-2103): a gated write, Standard (the floor
/// grants nothing), or a lowering of a row that already granted, which cannot
/// give more than the owner confirmed. Any other row only confines.
fn row_grants(gated: Gated, previous: Option<(TrustLevel, bool)>, level: TrustLevel) -> bool {
    gated == Gated::Yes
        || level == TrustLevel::Standard
        || previous.is_some_and(|(was, grants)| grants && level <= was)
}

/// A human sets a scope's level, as a gated write. Journalled as a `setting`
/// line. Lowering it withdraws what the scope granted at the higher level; the
/// withdrawn approvals are returned (each is journalled too).
pub fn set_level(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    level: TrustLevel,
    set_by: &str,
) -> Result<Vec<Withdrawn>> {
    set_level_as(conn, scope, scope_id, level, set_by, Gated::Yes)
}

/// [`set_level`], for a write that did or did not pass the raise gates.
pub fn set_level_as(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    level: TrustLevel,
    set_by: &str,
    gated: Gated,
) -> Result<Vec<Withdrawn>> {
    let previous = get_setting(conn, scope, scope_id)?;
    let grants = row_grants(
        gated,
        previous.level.map(|was| (was, previous.grants)),
        level,
    );
    // A write that changes nothing leaves the row and the journal as
    // they are, so repeating it cannot push older lines out.
    if previous.level == Some(level) && previous.grants == grants {
        return withdraw_for_level(conn, set_by, Some(set_by));
    }
    let key = scope_key(scope, scope_id);
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO trust_settings (scope, scope_id, level, set_by, set_at, grants) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(scope, scope_id) DO UPDATE SET \
           level = excluded.level, set_by = excluded.set_by, set_at = excluded.set_at, \
           grants = excluded.grants",
        params![scope.as_str(), key, level.as_str(), set_by, now, grants],
    )?;
    journal(
        conn,
        Entry {
            event: "setting",
            level,
            source: scope,
            source_id: (scope != TrustScope::Instance).then_some(key.as_str()),
            subject: &format!("trust level set to {}", level.as_str()),
            detail: &format!(
                "by {set_by}; was {}{}",
                previous.level.map_or("inherited", TrustLevel::as_str),
                if grants { "" } else { "; confines only" }
            ),
            facts: Some(Facts {
                previous_level: previous.level,
                confines_only: !grants,
                ..Facts::set_by(Writer::Owner(set_by), gated)
            }),
            ..Entry::default()
        },
    )?;
    withdraw_for_level(conn, set_by, Some(set_by))
}

/// A human drops a scope's own setting, as a gated write: it inherits again.
/// `false` when it had none. What the scope granted and the inherited level
/// does not grant is withdrawn.
pub fn clear_level(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    cleared_by: &str,
) -> Result<bool> {
    clear_level_withdrawing(conn, scope, scope_id, cleared_by, Gated::Yes)
        .map(|(removed, _)| removed)
}

/// [`clear_level`], for a write that did or did not pass the raise gates, and
/// what it took back.
pub fn clear_level_withdrawing(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    cleared_by: &str,
    gated: Gated,
) -> Result<(bool, Vec<Withdrawn>)> {
    let previous = get_setting(conn, scope, scope_id)?.level;
    let key = scope_key(scope, scope_id);
    let removed = conn.execute(
        "DELETE FROM trust_settings WHERE scope = ?1 AND scope_id = ?2",
        params![scope.as_str(), key],
    )?;
    let mut withdrawn = Vec::new();
    if removed > 0 {
        journal(
            conn,
            Entry {
                event: "setting",
                level: TrustLevel::Standard,
                source: scope,
                source_id: (scope != TrustScope::Instance).then_some(key.as_str()),
                subject: "trust level override removed",
                detail: &format!(
                    "by {cleared_by}; was {}",
                    previous.map_or("inherited", TrustLevel::as_str)
                ),
                facts: Some(Facts {
                    previous_level: previous,
                    cleared: true,
                    ..Facts::set_by(Writer::Owner(cleared_by), gated)
                }),
                ..Entry::default()
            },
        )?;
        withdrawn = withdraw_for_level(conn, cleared_by, Some(cleared_by))?;
    }
    Ok((removed > 0, withdrawn))
}

/// The rooms whose `code` grant was just taken back: a turn running there still
/// has the checkout open for writing.
pub fn rooms_losing_code(withdrawn: &[Withdrawn]) -> Vec<String> {
    let mut rooms: Vec<String> = withdrawn
        .iter()
        .filter(|entry| {
            entry.kind == TrustObject::ROOM_SCOPE_GRANT
                && entry.approval == TrustApproval::CodeWriteOtherProject
        })
        .filter_map(|entry| entry.room.clone())
        .collect();
    rooms.sort();
    rooms.dedup();
    rooms
}

fn workflow_of_run(conn: &Connection, run_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT workflow_id FROM workflow_runs WHERE id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// What a launch opened: a room, a workflow run (a Quick Prompt batch is one,
/// its rooms carry it), or an audit (its validation room carries it).
#[derive(Debug, Clone, Copy)]
pub enum Opened<'a> {
    Room(&'a str),
    Run(&'a str),
    Audit(&'a str),
}

impl Opened<'_> {
    fn key(self) -> (&'static str, String) {
        match self {
            Opened::Room(id) => ("room", id.to_owned()),
            Opened::Run(id) => ("run", id.to_owned()),
            Opened::Audit(id) => ("audit", id.to_owned()),
        }
    }
}

/// The launch behind `origin` opened `opened`: whatever runs there is
/// held to that launch's level (see [`effective`]). Recorded before anything
/// is launched there. An origin that names no room or run holds what it opens
/// to Standard: nothing it was held to can be read back.
pub fn record_opener(conn: &Connection, opened: Opened<'_>, origin: &TrustOrigin) -> Result<()> {
    let (kind, id) = opened.key();
    let now = Utc::now().to_rfc3339();
    let mut lenders: Vec<(&str, &str)> = origin
        .discussion_ids
        .iter()
        .map(|room| ("room", room.as_str()))
        .chain(
            origin
                .workflow_run_id
                .iter()
                .map(|run| ("run", run.as_str())),
        )
        .filter(|lender| *lender != (kind, id.as_str()))
        .collect();
    if origin.discussion_ids.is_empty() && origin.workflow_run_id.is_none() {
        lenders.push(("held", ""));
    }
    for (lender_kind, lender_id) in lenders {
        conn.execute(
            "INSERT OR IGNORE INTO trust_lenders \
             (opened_kind, opened_id, lender_kind, lender_id, recorded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, id, lender_kind, lender_id, now],
        )?;
    }
    Ok(())
}

/// Drop what [`record_opener`] wrote for something that was then not created.
pub fn forget_opener(conn: &Connection, opened: Opened<'_>) -> Result<()> {
    let (kind, id) = opened.key();
    conn.execute(
        "DELETE FROM trust_lenders WHERE opened_kind = ?1 AND opened_id = ?2",
        params![kind, id],
    )?;
    Ok(())
}

/// A node of a delegation chain: a room, a run, an audit, or a lender that
/// holds to Standard (an opener that named nothing, a deleted lender).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Lender {
    Room(String),
    Run(String),
    Audit(String),
    Held(String),
}

fn strings(conn: &Connection, sql: &str, id: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement
        .query_map([id], |row| row.get::<_, Option<String>>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .flatten()
        .filter(|id| !id.is_empty())
        .collect())
}

/// The runs a room belongs to.
fn runs_of_room(conn: &Connection, room: &str) -> Result<Vec<String>> {
    strings(
        conn,
        "SELECT workflow_run_id FROM discussions WHERE id = ?1",
        room,
    )
}

/// What lent its level to a room, a run or an audit: the room that delegated a
/// task to it, the launch that opened it, the run it belongs to and the audit
/// it validates (a room), the run that started it (a run).
fn lenders_of(conn: &Connection, node: &Lender) -> Result<Vec<Lender>> {
    let (kind, id) = match node {
        Lender::Room(id) => ("room", id.as_str()),
        Lender::Run(id) => ("run", id.as_str()),
        Lender::Audit(id) => ("audit", id.as_str()),
        Lender::Held(_) => return Ok(Vec::new()),
    };
    let mut found = Vec::new();
    match node {
        Lender::Room(room) => {
            found.extend(
                strings(
                    conn,
                    "SELECT DISTINCT parent_discussion_id FROM task_executions \
                     WHERE sub_discussion_id = ?1 LIMIT 65",
                    room,
                )?
                .into_iter()
                .map(Lender::Room),
            );
            found.extend(runs_of_room(conn, room)?.into_iter().map(Lender::Run));
            found.extend(
                strings(
                    conn,
                    "SELECT id FROM audit_runs WHERE validation_discussion_id = ?1 LIMIT 65",
                    room,
                )?
                .into_iter()
                .map(Lender::Audit),
            );
        }
        Lender::Run(run) => {
            for column in ["parent_run_id", "triggered_by_run_id"] {
                found.extend(
                    strings(
                        conn,
                        &format!("SELECT {column} FROM workflow_runs WHERE id = ?1"),
                        run,
                    )?
                    .into_iter()
                    .map(Lender::Run),
                );
            }
        }
        Lender::Audit(_) | Lender::Held(_) => {}
    }
    let mut statement = conn.prepare_cached(
        "SELECT lender_kind, lender_id FROM trust_lenders \
         WHERE opened_kind = ?1 AND opened_id = ?2 LIMIT 65",
    )?;
    let opened = statement
        .query_map([kind, id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    found.extend(opened.into_iter().map(|(kind, id)| match kind.as_str() {
        "room" => Lender::Room(id),
        "run" => Lender::Run(id),
        // `held`, or anything this build cannot read: Standard.
        _ => Lender::Held(id),
    }));
    Ok(found)
}

/// What an opener that named nothing is shown as, in the source of a level.
pub const UNNAMED_OPENER: &str = "an agent that names no room";

/// The level a human gave a lender itself, read as `walker` reads a room: a
/// room's rows, a run's workflow's; Standard for a held lender.
fn lender_level(
    conn: &Connection,
    node: &Lender,
    walker: Walker<'_>,
) -> Result<Option<(TrustLevel, TrustScope, String)>> {
    Ok(match node {
        Lender::Room(room) => scope_cap(conn, TrustScope::Room, room, walker)?
            .0
            .map(|level| (level, TrustScope::Room, room.clone())),
        Lender::Run(run) => match workflow_of_run(conn, run)? {
            Some(workflow) => scope_cap(conn, TrustScope::Workflow, &workflow, walker)?
                .0
                .map(|level| (level, TrustScope::Workflow, workflow)),
            None => None,
        },
        Lender::Audit(_) => None,
        Lender::Held(id) => Some((
            TrustLevel::Standard,
            TrustScope::Instance,
            if id.is_empty() {
                UNNAMED_OPENER.to_owned()
            } else {
                id.clone()
            },
        )),
    })
}

/// The lowest level a human gave anything that lent its level to `origin`:
/// up every chain of delegations (a task's principal room, the
/// launch that opened a room or a run, the run a room belongs to, the run that
/// started a run), whatever the rooms on the way set themselves. The origin's
/// own rooms and run are not judged here ([`effective_unbounded`] does), except
/// a room with no setting, which is held to the workflow of its run. More
/// lenders than can be read hold it to Standard. An agent's walk reads its row
/// before each scope's level, so an exception the owner gave it in a lender counts.
/// `under` is the room that delegates to a room not created yet: a lender, as
/// it will be once that room exists, so its run caps it whatever its own rows.
fn lent_level(
    conn: &Connection,
    origin: &TrustOrigin,
    under: Option<&str>,
    walker: Walker<'_>,
) -> Result<Option<(TrustLevel, TrustScope, String)>> {
    let mut lowest: Option<(TrustLevel, TrustScope, String)> = None;
    let mut lower = |found: Option<(TrustLevel, TrustScope, String)>| {
        if let Some(found) = found {
            if lowest.as_ref().is_none_or(|kept| found.0 < kept.0) {
                lowest = Some(found);
            }
        }
    };
    let mut seen: Vec<Lender> = Vec::new();
    for room in &origin.discussion_ids {
        seen.push(Lender::Room(room.clone()));
        // Only a granting row makes the room's level its own: a row that only
        // confines still leaves its run's workflow to cap it.
        let unset = !scope_cap(conn, TrustScope::Room, room, walker)?.1;
        for run in runs_of_room(conn, room)? {
            let run = Lender::Run(run);
            if unset {
                lower(lender_level(conn, &run, walker)?);
            }
            if !seen.contains(&run) {
                seen.push(run);
            }
        }
    }
    if let Some(run) = &origin.workflow_run_id {
        let run = Lender::Run(run.clone());
        if !seen.contains(&run) {
            seen.push(run);
        }
    }
    if let Some(parent) = under {
        let parent = Lender::Room(parent.to_owned());
        if !seen.contains(&parent) {
            lower(lender_level(conn, &parent, walker)?);
            seen.push(parent);
        }
    }
    let mut frontier = seen.clone();
    while let Some(current) = frontier.pop() {
        for next in lenders_of(conn, &current)? {
            if seen.contains(&next) {
                continue;
            }
            if seen.len() >= DELEGATION_ROOMS {
                let (scope, id) = match next {
                    Lender::Room(id) => (TrustScope::Room, id),
                    Lender::Run(run) => (
                        TrustScope::Workflow,
                        workflow_of_run(conn, &run)?.unwrap_or(run),
                    ),
                    Lender::Audit(id) | Lender::Held(id) => (TrustScope::Instance, id),
                };
                return Ok(Some((TrustLevel::Standard, scope, id)));
            }
            seen.push(next.clone());
            lower(lender_level(conn, &next, walker)?);
            frontier.push(next);
        }
    }
    Ok(lowest)
}

/// Whose rows a delegation walk reads: the rooms' own levels, or one agent's
/// row before each room's level (with or without the old switch's rows).
#[derive(Clone, Copy)]
enum Walker<'a> {
    Rooms,
    Agent(&'a str, bool),
}

/// A room's rows as the walk meets them: the lowest level up to the first row
/// that grants, and whether one granted (the walk stops there).
fn room_cap(
    conn: &Connection,
    room: &str,
    walker: Walker<'_>,
) -> Result<(Option<TrustLevel>, bool)> {
    scope_cap(conn, TrustScope::Room, room, walker)
}

/// What a room or a workflow lends, as the rooms' walk and each of `agents`'
/// walks (without and with old-switch rows) read it; `None` for the instance,
/// which lends nothing. Measured whether or not the scope lends yet: what it
/// opens later is capped by the rows it has then, so a write that lifts one of
/// these caps lifts what it will lend.
pub fn lent_caps(
    conn: &Connection,
    scope: TrustScope,
    id: Option<&str>,
    agents: &[String],
) -> Result<Option<Vec<Option<TrustLevel>>>> {
    let Some(id) = id.filter(|_| scope != TrustScope::Instance) else {
        return Ok(None);
    };
    let mut caps = vec![scope_cap(conn, scope, id, Walker::Rooms)?.0];
    for agent in agents {
        for migration in [false, true] {
            caps.push(scope_cap(conn, scope, id, Walker::Agent(agent, migration))?.0);
        }
    }
    Ok(Some(caps))
}

/// [`room_cap`] for any scope with an id: a room, or a workflow.
fn scope_cap(
    conn: &Connection,
    scope: TrustScope,
    id: &str,
    walker: Walker<'_>,
) -> Result<(Option<TrustLevel>, bool)> {
    let rows: Vec<(TrustLevel, bool)> = match walker {
        Walker::Rooms => setting_rows(conn, scope, Some(id))?
            .into_iter()
            .map(|(row, grants)| (row.level, grants))
            .collect(),
        Walker::Agent(agent, migration) => agent_rows(conn, scope, Some(id), agent, migration)?
            .into_iter()
            .map(|(row, grants)| (row.level, grants))
            .collect(),
    };
    let mut lowest: Option<TrustLevel> = None;
    for (level, grants) in rows {
        if lowest.is_none_or(|kept| level < kept) {
            lowest = Some(level);
        }
        if grants {
            return Ok((lowest, true));
        }
    }
    Ok((lowest, false))
}

/// The lowest level a human gave a room up the delegation chain of `room`: a
/// worker's room was opened from its principal's (KT-1964). A branch stops at
/// the first room whose rows grant; rows that only confine cap the branch and
/// the walk goes on to its parents. An agent's walk reads its row before each
/// room's level, so a worker follows what the owner gave that agent in the
/// principal. A room several rooms delegated to is held to the lowest of them.
/// A chain too long to follow is held to Standard.
fn delegating_room_level(
    conn: &Connection,
    room: &str,
    walker: Walker<'_>,
) -> Result<Option<(TrustLevel, String)>> {
    let mut seen = vec![room.to_owned()];
    let mut frontier = vec![room.to_owned()];
    let mut lowest: Option<(TrustLevel, String)> = None;
    while let Some(current) = frontier.pop() {
        let mut statement = conn.prepare_cached(
            "SELECT DISTINCT parent_discussion_id FROM task_executions \
             WHERE sub_discussion_id = ?1 LIMIT 65",
        )?;
        let parents: Vec<String> = statement
            .query_map([&current], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for parent in parents {
            if seen.contains(&parent) {
                continue;
            }
            if seen.len() >= DELEGATION_ROOMS {
                return Ok(Some((TrustLevel::Standard, parent)));
            }
            seen.push(parent.clone());
            let (level, stops) = room_cap(conn, &parent, walker)?;
            if let Some(level) = level {
                if lowest.as_ref().is_none_or(|(kept, _)| level < *kept) {
                    lowest = Some((level, parent.clone()));
                }
            }
            if !stops {
                frontier.push(parent);
            }
        }
    }
    Ok(lowest)
}

/// How many rooms and runs of a delegation chain are read before giving up.
const DELEGATION_ROOMS: usize = 64;

/// The level in force for `origin`: the narrowest explicit setting (a room,
/// then the workflow, then the instance), else Standard. When an agent's
/// rooms disagree, the lowest of their levels wins. The workflow is the one
/// `origin` runs in (a run, or a workflow's own launch): a room that merely
/// edits a workflow never takes that workflow's level. A worker's room with no
/// setting of its own is held to the level a human gave the room that
/// delegated to it: that level lowers what the worker would get, never raises it.
/// A setting written without the raise gates only lowers what the wider ones give.
pub fn effective(conn: &Connection, origin: &TrustOrigin) -> Result<EffectiveTrust> {
    effective_from(conn, origin, None)
}

/// [`effective`] for a room with no setting that only `parent` delegated to:
/// what any such room gets, whether one exists or not.
pub fn effective_under(conn: &Connection, parent: &str) -> Result<EffectiveTrust> {
    effective_from(conn, &TrustOrigin::default(), Some(parent))
}

/// The cap a room puts on the rooms it delegated to: its own rows up to the
/// first that grants, else the lowest of its confining rows and the rooms that
/// delegated to it.
fn delegation_cap_from(
    conn: &Connection,
    room: &str,
    walker: Walker<'_>,
) -> Result<Option<(TrustLevel, String)>> {
    let (level, stops) = room_cap(conn, room, walker)?;
    let own = level.map(|level| (level, room.to_owned()));
    if stops {
        return Ok(own);
    }
    Ok(match (own, delegating_room_level(conn, room, walker)?) {
        (Some(own), Some(up)) => Some(if up.0 < own.0 { up } else { own }),
        (own, up) => own.or(up),
    })
}

fn effective_from(
    conn: &Connection,
    origin: &TrustOrigin,
    under: Option<&str>,
) -> Result<EffectiveTrust> {
    let mut room: Option<EffectiveTrust> = None;
    let mut cap: Option<EffectiveTrust> = None;
    let mut delegated = match under {
        Some(parent) => delegation_cap_from(conn, parent, Walker::Rooms)?,
        None => None,
    };
    for id in &origin.discussion_ids {
        match walk_settings(setting_rows(conn, TrustScope::Room, Some(id))?, &mut cap) {
            Some(found) => keep_lowest(&mut room, found),
            None => {
                if let Some((level, parent)) = delegating_room_level(conn, id, Walker::Rooms)? {
                    if delegated.as_ref().is_none_or(|(kept, _)| level < *kept) {
                        delegated = Some((level, parent));
                    }
                }
            }
        }
    }
    let resolved = match room {
        Some(found) => found,
        None => effective_unbounded(conn, origin, &mut cap)?,
    };
    let resolved = match cap {
        Some(cap) if cap.level < resolved.level => cap,
        _ => resolved,
    };
    let resolved = match delegated {
        // At the same level, the delegating room's human level is what decides.
        Some((level, id))
            if level < resolved.level || (level == resolved.level && !resolved.explicit) =>
        {
            EffectiveTrust {
                level,
                source: TrustScope::Room,
                source_id: Some(id),
                explicit: true,
            }
        }
        _ => resolved,
    };
    // Whatever lent the launch its level caps it, even over its own room's.
    Ok(match lent_level(conn, origin, under, Walker::Rooms)? {
        Some((level, source, id)) if level < resolved.level => EffectiveTrust {
            level,
            source,
            source_id: Some(id),
            explicit: true,
        },
        _ => resolved,
    })
}

/// A resolved level, whichever resolution found it.
trait Leveled {
    fn level(&self) -> TrustLevel;
}

impl Leveled for EffectiveTrust {
    fn level(&self) -> TrustLevel {
        self.level
    }
}

impl Leveled for AgentTrust {
    fn level(&self) -> TrustLevel {
        self.level
    }
}

fn keep_lowest<T: Leveled>(kept: &mut Option<T>, found: T) {
    if kept
        .as_ref()
        .is_none_or(|lowest| found.level() < lowest.level())
    {
        *kept = Some(found);
    }
}

/// A scope's own setting as a row of the walk, with whether it grants.
fn setting_rows(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
) -> Result<Vec<(EffectiveTrust, bool)>> {
    let setting = get_setting(conn, scope, scope_id)?;
    Ok(setting
        .level
        .map(|level| {
            let trust = EffectiveTrust {
                level,
                source: scope,
                source_id: (scope != TrustScope::Instance)
                    .then(|| scope_id.unwrap_or_default().to_owned()),
                explicit: true,
            };
            (trust, setting.grants)
        })
        .into_iter()
        .collect())
}

/// Rows narrowest first: the first that grants decides; a row that only
/// confines, met before it, is kept in `cap` (the lowest of them).
fn walk_settings<T: Leveled>(rows: Vec<(T, bool)>, cap: &mut Option<T>) -> Option<T> {
    for (row, grants) in rows {
        if grants {
            return Some(row);
        }
        keep_lowest(cap, row);
    }
    None
}

fn effective_unbounded(
    conn: &Connection,
    origin: &TrustOrigin,
    cap: &mut Option<EffectiveTrust>,
) -> Result<EffectiveTrust> {
    let workflow_id = match (&origin.workflow_id, &origin.workflow_run_id) {
        (Some(id), _) => Some(id.clone()),
        (None, Some(run)) => workflow_of_run(conn, run)?,
        (None, None) => None,
    };
    let mut rows = Vec::new();
    if let Some(id) = workflow_id {
        rows.extend(setting_rows(conn, TrustScope::Workflow, Some(&id))?);
    }
    rows.extend(setting_rows(conn, TrustScope::Instance, None)?);
    Ok(walk_settings(rows, cap).unwrap_or(EffectiveTrust {
        level: TrustLevel::default(),
        source: TrustScope::Instance,
        source_id: None,
        explicit: false,
    }))
}

/// Who wrote an agent exception: a human, or the boot migration of the old
/// per-agent switch (which decides confinement only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentLevelOrigin {
    Human,
    Migration,
}

impl AgentLevelOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Migration => "migration",
        }
    }
}

/// The instance and every scope that carries its own level: each outranks
/// `(instance, agent)`, so a switch must be written for it too.
fn scopes_with_levels(tx: &Connection) -> Result<Vec<(TrustScope, Option<String>, TrustLevel)>> {
    let mut scopes: Vec<(TrustScope, Option<String>, TrustLevel)> = vec![(
        TrustScope::Instance,
        None,
        get_setting(tx, TrustScope::Instance, None)?
            .level
            .unwrap_or_default(),
    )];
    let mut statement =
        tx.prepare("SELECT scope, scope_id, level FROM trust_settings WHERE scope != 'instance'")?;
    let found: Vec<(String, String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    for (scope, id, level) in found {
        if let (Some(scope), Some(level)) = (TrustScope::parse(&scope), TrustLevel::parse(&level)) {
            scopes.push((scope, Some(id), level));
        }
    }
    Ok(scopes)
}

/// The migration rows that keep `agent` as its switch has it, in each scope
/// that has no row for it yet. Switch on: unconfined where a scope's level
/// would confine it. Switch off under a scope at Accès complet: confined, as
/// it is today.
/// `by` names the writer in the journal: the boot carry or the switch itself.
fn write_switch_rows(
    tx: &Connection,
    scopes: &[(TrustScope, Option<String>, TrustLevel)],
    agent: &str,
    switch_on: bool,
    by: Writer<'_>,
) -> Result<usize> {
    // Turned off, the switch only lowers and its route asks nothing: its lines
    // are not gated. The boot carry runs once, without any caller.
    let gated = if switch_on || matches!(by, Writer::Migration) {
        Gated::Yes
    } else {
        Gated::No
    };
    let mut written = 0;
    for (scope, id, level) in scopes {
        let wanted = match (switch_on, level) {
            (true, _) => Some(TrustLevel::Full),
            (false, TrustLevel::Full) => Some(TrustLevel::Standard),
            (false, _) => None,
        };
        let Some(wanted) = wanted else { continue };
        if let Some((level, origin, grants)) = get_agent_row(tx, *scope, id.as_deref(), agent)? {
            // A row that only confines never holds the switch's Standard off: it
            // is lowered to it, and stays its writer's.
            if !switch_on && !grants && level != TrustLevel::Standard {
                write_agent_level(tx, *scope, id.as_deref(), agent, wanted, origin, by, gated)?;
                written += 1;
            }
            continue;
        }
        write_agent_level(
            tx,
            *scope,
            id.as_deref(),
            agent,
            wanted,
            AgentLevelOrigin::Migration,
            by,
            gated,
        )?;
        written += 1;
    }
    Ok(written)
}

/// The old per-agent switch turned on or off after the boot migration (the
/// shim of `/config/agent-access`): the rows the switch wrote before are
/// replaced by the ones the new position needs, so the level rows stay the one
/// source of truth. A row a human wrote is never touched. Turning it off never
/// lifts: the rows that confine (Standard) stay, only the unconfined ones go.
/// A row that only confines (a cap a deletion lowered it to) is kept either way.
pub fn apply_agent_switch(conn: &Connection, agent: &str, switch_on: bool, by: &str) -> Result<()> {
    // Inside a caller's transaction (a measured write), it is part of that one.
    if !conn.is_autocommit() {
        return replace_switch_rows(conn, agent, switch_on, by);
    }
    let tx = conn.unchecked_transaction()?;
    replace_switch_rows(&tx, agent, switch_on, by)?;
    tx.commit()?;
    Ok(())
}

fn replace_switch_rows(tx: &Connection, agent: &str, switch_on: bool, by: &str) -> Result<()> {
    let stale: Vec<(String, String, String)> = {
        let mut statement = tx.prepare(
            "SELECT scope, scope_id, level FROM trust_agent_levels \
             WHERE agent = ?1 AND origin = 'migration' AND grants = 1 \
               AND (?2 OR level != 'standard')",
        )?;

        statement
            .query_map(params![agent, switch_on], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?
    };
    let scopes = scopes_with_levels(tx)?;
    for (scope, id, level) in stale {
        if let Some(scope) = TrustScope::parse(&scope) {
            let id = (!id.is_empty()).then_some(id.as_str());
            // A row the switch on would write again as it is stays, so
            // turning it on twice leaves no line.
            let rewritten_as_is = switch_on
                && TrustLevel::parse(&level) == Some(TrustLevel::Full)
                && scopes
                    .iter()
                    .any(|(kept, kept_id, _)| *kept == scope && kept_id.as_deref() == id);
            if !rewritten_as_is {
                let gated = if switch_on { Gated::Yes } else { Gated::No };
                clear_agent_level_as(tx, scope, id, agent, by, gated)?;
            }
        }
    }
    write_switch_rows(tx, &scopes, agent, switch_on, Writer::OldSwitch)?;
    Ok(())
}

/// Row that records the boot migration of the per-agent switch as done: it
/// outlives the journal's pruning and is never read as an agent's level.
const SWITCH_MIGRATION_MARKER: &str = "__switch_migration__";

/// The `set_by` text stored for the boot carry of the old switch, and for the
/// switch turned after it.
const MIGRATION_BY: &str = "migration";
const OLD_SWITCH_BY: &str = "old switch";

/// Who writes a level row. The journal takes the kind from here, never from the
/// stored `set_by` text: an owner's display name can read "migration".
#[derive(Debug, Clone, Copy)]
enum Writer<'a> {
    /// The owner, under their display name ("" or "human" when they have none).
    Owner(&'a str),
    Migration,
    OldSwitch,
}

impl<'a> Writer<'a> {
    fn text(self) -> &'a str {
        match self {
            Self::Owner(name) => name,
            Self::Migration => MIGRATION_BY,
            Self::OldSwitch => OLD_SWITCH_BY,
        }
    }
}

/// One-time carry of the old per-agent "full access" switch into level rows
/// (KT-2103), for the agents whose launch follows a level. Idempotent: a marker
/// row stops a second run, and a row that exists is never overwritten. Returns
/// how many rows it wrote.
pub fn migrate_agent_switches(conn: &Connection, switches: &[(String, bool)]) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    if get_agent_level(&tx, TrustScope::Instance, None, SWITCH_MIGRATION_MARKER)?.is_some() {
        return Ok(0);
    }
    let scopes = scopes_with_levels(&tx)?;
    let mut written = 0;
    for (agent, switch_on) in switches {
        written += write_switch_rows(&tx, &scopes, agent, *switch_on, Writer::Migration)?;
    }
    write_agent_level(
        &tx,
        TrustScope::Instance,
        None,
        SWITCH_MIGRATION_MARKER,
        TrustLevel::Standard,
        AgentLevelOrigin::Migration,
        Writer::Migration,
        Gated::Yes,
    )?;
    tx.commit()?;
    Ok(written)
}

impl From<&AgentTrust> for crate::core::access::AccessSource {
    fn from(trust: &AgentTrust) -> Self {
        Self {
            scope: trust.source,
            id: trust.source_id.clone(),
            agent_exception: trust.agent_exception,
            migrated: trust.migrated,
        }
    }
}

/// The key an agent is stored under: its serialized name.
pub fn agent_key(agent: &crate::models::AgentType) -> String {
    serde_json::to_value(agent)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The level in force for one agent, and where it comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTrust {
    pub level: TrustLevel,
    pub source: TrustScope,
    pub source_id: Option<String>,
    /// The winning row is an exception for this agent, not the scope's level.
    pub agent_exception: bool,
    /// The winning exception came from the boot migration.
    pub migrated: bool,
    /// A row that grants decided it; false is the Standard default.
    pub explicit: bool,
    /// The lowest row met that only confines (written without the raise gates):
    /// whatever decides, the level is no higher.
    pub cap: Option<TrustLevel>,
}

/// One scope's exception for `agent`.
pub fn get_agent_level(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
) -> Result<Option<(TrustLevel, AgentLevelOrigin)>> {
    Ok(get_agent_row(conn, scope, scope_id, agent)?.map(|(level, origin, _)| (level, origin)))
}

/// [`get_agent_level`], with whether the row grants (false: it only confines).
pub fn get_agent_row(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
) -> Result<Option<(TrustLevel, AgentLevelOrigin, bool)>> {
    let row: Option<(String, String, bool)> = conn
        .query_row(
            "SELECT level, origin, grants FROM trust_agent_levels \
             WHERE scope = ?1 AND scope_id = ?2 AND agent = ?3",
            params![scope.as_str(), scope_key(scope, scope_id), agent],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(row.and_then(|(level, origin, grants)| {
        let origin = match origin.as_str() {
            "migration" => AgentLevelOrigin::Migration,
            _ => AgentLevelOrigin::Human,
        };
        TrustLevel::parse(&level).map(|level| (level, origin, grants))
    }))
}

/// A stored migration row: `(scope, scope_id, agent, level)`.
pub type MigrationRow = (TrustScope, Option<String>, String, TrustLevel);

/// Every row the boot migration of the old switch wrote that is still stored,
/// the marker aside.
pub fn migration_rows(conn: &Connection) -> Result<Vec<MigrationRow>> {
    let mut statement = conn.prepare(
        "SELECT scope, scope_id, agent, level FROM trust_agent_levels \
         WHERE origin = 'migration' AND agent != ?1 ORDER BY scope, scope_id, agent",
    )?;
    let rows: Vec<(String, String, String, String)> = statement
        .query_map([SWITCH_MIGRATION_MARKER], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(scope, id, agent, level)| {
            let scope = TrustScope::parse(&scope)?;
            let id = (scope != TrustScope::Instance).then_some(id);
            Some((scope, id, agent, TrustLevel::parse(&level)?))
        })
        .collect())
}

/// Every exception of a scope, for the panel.
pub fn agent_levels_of(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
) -> Result<Vec<(String, TrustLevel, AgentLevelOrigin)>> {
    let mut statement = conn.prepare(
        "SELECT agent, level, origin FROM trust_agent_levels \
         WHERE scope = ?1 AND scope_id = ?2 AND agent != '__switch_migration__' ORDER BY agent",
    )?;
    let rows: Vec<(String, String, String)> = statement
        .query_map(params![scope.as_str(), scope_key(scope, scope_id)], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(agent, level, origin)| {
            let origin = if origin == "migration" {
                AgentLevelOrigin::Migration
            } else {
                AgentLevelOrigin::Human
            };
            TrustLevel::parse(&level).map(|level| (agent, level, origin))
        })
        .collect())
}

/// A human sets one agent's level in a scope, as a gated write (and the boot
/// migration, with `AgentLevelOrigin::Migration`). The exception decides
/// confinement; it never approves anything, so no grant is withdrawn.
pub fn set_agent_level(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
    level: TrustLevel,
    origin: AgentLevelOrigin,
    set_by: &str,
) -> Result<()> {
    set_agent_level_as(
        conn,
        scope,
        scope_id,
        agent,
        level,
        origin,
        set_by,
        Gated::Yes,
    )
}

/// [`set_agent_level`], for a write that did or did not pass the raise gates.
/// Only a human row that granted can be lowered and still grant: a migration
/// row never stood against a human's level.
#[allow(clippy::too_many_arguments)]
pub fn set_agent_level_as(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
    level: TrustLevel,
    origin: AgentLevelOrigin,
    set_by: &str,
    gated: Gated,
) -> Result<()> {
    write_agent_level(
        conn,
        scope,
        scope_id,
        agent,
        level,
        origin,
        Writer::Owner(set_by),
        gated,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_agent_level(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
    level: TrustLevel,
    origin: AgentLevelOrigin,
    writer: Writer<'_>,
    gated: Gated,
) -> Result<()> {
    let set_by = writer.text();
    let stored = get_agent_row(conn, scope, scope_id, agent)?;
    let previous = stored.map(|(level, _, _)| level);
    let grants = row_grants(
        gated,
        stored
            .filter(|(_, was, _)| *was == AgentLevelOrigin::Human)
            .map(|(level, _, grants)| (level, grants)),
        level,
    );
    // An unchanged row (level, origin, grants) writes nothing.
    if stored == Some((level, origin, grants)) {
        return Ok(());
    }
    let key = scope_key(scope, scope_id);
    conn.execute(
        "INSERT INTO trust_agent_levels \
           (scope, scope_id, agent, level, origin, set_by, set_at, grants) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT(scope, scope_id, agent) DO UPDATE SET \
           level = excluded.level, origin = excluded.origin, \
           set_by = excluded.set_by, set_at = excluded.set_at, grants = excluded.grants",
        params![
            scope.as_str(),
            key,
            agent,
            level.as_str(),
            origin.as_str(),
            set_by,
            Utc::now().to_rfc3339(),
            grants
        ],
    )?;
    // The marker row is an event, not an agent's level: the journal says so.
    let switch_migration = agent == SWITCH_MIGRATION_MARKER;
    let subject = if switch_migration {
        "old per-agent switches carried into level rows".to_owned()
    } else {
        format!("{agent} access level set to {}", level.as_str())
    };
    journal(
        conn,
        Entry {
            event: "setting",
            level,
            source: scope,
            source_id: (scope != TrustScope::Instance).then_some(key.as_str()),
            subject: &subject,
            detail: &format!(
                "by {set_by}; was {}{}",
                previous.map_or("inherited", TrustLevel::as_str),
                if grants { "" } else { "; confines only" }
            ),
            agent: Some(agent),
            facts: Some(Facts {
                previous_level: previous,
                confines_only: !grants,
                switch_migration,
                ..Facts::set_by(writer, gated)
            }),
            ..Entry::default()
        },
    )
}

/// A human drops one agent's exception, as a gated write: it follows the scope
/// again. `false` when it had none.
pub fn clear_agent_level(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
    cleared_by: &str,
) -> Result<bool> {
    clear_agent_level_as(conn, scope, scope_id, agent, cleared_by, Gated::Yes)
}

/// [`clear_agent_level`], for a write that did or did not pass the raise gates.
pub fn clear_agent_level_as(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
    cleared_by: &str,
    gated: Gated,
) -> Result<bool> {
    let previous = get_agent_level(conn, scope, scope_id, agent)?.map(|(level, _)| level);
    let key = scope_key(scope, scope_id);
    let removed = conn.execute(
        "DELETE FROM trust_agent_levels WHERE scope = ?1 AND scope_id = ?2 AND agent = ?3",
        params![scope.as_str(), key, agent],
    )?;
    if removed > 0 {
        journal(
            conn,
            Entry {
                event: "setting",
                level: TrustLevel::Standard,
                source: scope,
                source_id: (scope != TrustScope::Instance).then_some(key.as_str()),
                subject: &format!("{agent} access level override removed"),
                detail: &format!(
                    "by {cleared_by}; was {}",
                    previous.map_or("inherited", TrustLevel::as_str)
                ),
                agent: Some(agent),
                facts: Some(Facts {
                    previous_level: previous,
                    cleared: true,
                    ..Facts::set_by(Writer::Owner(cleared_by), gated)
                }),
                ..Entry::default()
            },
        )?;
    }
    Ok(removed > 0)
}

/// One level row as a trust route would change it.
#[derive(Debug, Clone, Copy)]
pub enum LevelChange<'a> {
    /// The scope's own level set, or dropped (`None`).
    Scope(Option<TrustLevel>),
    /// One agent's row set by a human, or dropped (`None`).
    Agent(&'a str, Option<TrustLevel>),
}

/// What `read` finds once `change` is made in a scope, the database left as it
/// was: a write judged before the gates decide whether it may be made. The row
/// is the one a write without the gates would store (it may only confine).
pub fn with_change<T>(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    change: LevelChange<'_>,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    // A savepoint, so a measured write can judge inside its own transaction.
    conn.execute_batch("SAVEPOINT trust_with_change")?;
    let found = changed_then_read(conn, scope, scope_id, change, read);
    conn.execute_batch("ROLLBACK TO trust_with_change; RELEASE trust_with_change")?;
    found
}

fn changed_then_read<T>(
    tx: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    change: LevelChange<'_>,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let key = scope_key(scope, scope_id);
    match change {
        LevelChange::Scope(Some(level)) => {
            let previous = get_setting(tx, scope, scope_id)?;
            let grants = row_grants(
                Gated::No,
                previous.level.map(|was| (was, previous.grants)),
                level,
            );
            tx.execute(
                "INSERT INTO trust_settings (scope, scope_id, level, set_by, set_at, grants) \
                 VALUES (?1, ?2, ?3, '', '', ?4) \
                 ON CONFLICT(scope, scope_id) DO UPDATE SET \
                   level = excluded.level, grants = excluded.grants",
                params![scope.as_str(), key, level.as_str(), grants],
            )?
        }
        LevelChange::Scope(None) => tx.execute(
            "DELETE FROM trust_settings WHERE scope = ?1 AND scope_id = ?2",
            params![scope.as_str(), key],
        )?,
        LevelChange::Agent(agent, Some(level)) => {
            let previous = get_agent_row(tx, scope, scope_id, agent)?
                .filter(|(_, origin, _)| *origin == AgentLevelOrigin::Human)
                .map(|(was, _, grants)| (was, grants));
            let grants = row_grants(Gated::No, previous, level);
            tx.execute(
                "INSERT INTO trust_agent_levels \
                   (scope, scope_id, agent, level, origin, set_by, set_at, grants) \
                 VALUES (?1, ?2, ?3, ?4, 'human', '', '', ?5) \
                 ON CONFLICT(scope, scope_id, agent) DO UPDATE SET \
                   level = excluded.level, origin = excluded.origin, grants = excluded.grants",
                params![scope.as_str(), key, agent, level.as_str(), grants],
            )?
        }
        LevelChange::Agent(agent, None) => tx.execute(
            "DELETE FROM trust_agent_levels WHERE scope = ?1 AND scope_id = ?2 AND agent = ?3",
            params![scope.as_str(), key, agent],
        )?,
    };
    read(tx)
}

/// One scope of `scope`'s kind for each distinct set of level rows, `except`
/// left out: two scopes with the same rows and the same lenders give a launch
/// the same levels. The first id of each set.
pub fn scopes_by_rows(
    conn: &Connection,
    scope: TrustScope,
    except: Option<&str>,
) -> Result<Vec<String>> {
    // What lends a room its level is part of what it gives: twins with the same
    // rows under different principals, runs, audits or openers are measured apart.
    let mut statement = conn.prepare_cached(
        "WITH rated(id) AS ( \
           SELECT scope_id FROM trust_settings WHERE scope = 'room' \
           UNION SELECT scope_id FROM trust_agent_levels WHERE scope = 'room') \
         SELECT scope_id, '=' || level || grants FROM trust_settings WHERE scope = ?1 \
         UNION ALL SELECT scope_id, agent || '=' || level || grants || origin \
           FROM trust_agent_levels WHERE scope = ?1 \
         UNION ALL SELECT DISTINCT t.sub_discussion_id, '<' || t.parent_discussion_id \
           FROM task_executions t \
          WHERE ?1 = 'room' AND t.sub_discussion_id != t.parent_discussion_id \
            AND t.sub_discussion_id IN rated \
         UNION ALL SELECT d.id, '@' || d.workflow_run_id FROM discussions d \
          WHERE ?1 = 'room' AND d.workflow_run_id IS NOT NULL AND d.id IN rated \
         UNION ALL SELECT a.validation_discussion_id, '!' || a.id FROM audit_runs a \
          WHERE ?1 = 'room' AND a.validation_discussion_id IN rated \
         UNION ALL SELECT l.opened_id, '^' || l.lender_kind || ':' || l.lender_id \
           FROM trust_lenders l WHERE ?1 = 'room' AND l.opened_kind = 'room' \
            AND l.opened_id IN rated \
         ORDER BY 1, 2",
    )?;
    let rows: Vec<(String, String)> = statement
        .query_map([scope.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut by_scope: Vec<(String, Vec<String>)> = Vec::new();
    for (id, row) in rows {
        if except == Some(id.as_str()) {
            continue;
        }
        match by_scope.last_mut() {
            Some((last, kept)) if *last == id => kept.push(row),
            _ => by_scope.push((id, vec![row])),
        }
    }
    let mut seen = std::collections::HashSet::new();
    Ok(by_scope
        .into_iter()
        .filter(|(_, rows)| seen.insert(rows.clone()))
        .map(|(id, _)| id)
        .collect())
}

/// Whether the old switch of `agent` lives in level rows only: once the boot
/// migration ran, Claude Code's and Codex's switch grants nothing a row does not.
pub fn switch_carried(conn: &Connection, agent: &str) -> Result<bool> {
    Ok(SWITCH_ROW_AGENTS.contains(&agent)
        && get_agent_level(conn, TrustScope::Instance, None, SWITCH_MIGRATION_MARKER)?.is_some())
}

/// The agents whose old switch the boot migration and the shim write as rows.
pub const SWITCH_ROW_AGENTS: [&str; 2] = ["ClaudeCode", "Codex"];

/// One scope's rows for `agent`, narrowest first: its exception, then the
/// scope's own level, each with whether it grants.
fn agent_rows(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    agent: &str,
    migration: bool,
) -> Result<Vec<(AgentTrust, bool)>> {
    let id = (scope != TrustScope::Instance).then(|| scope_id.unwrap_or_default().to_owned());
    let row = |level, agent_exception, migrated| AgentTrust {
        level,
        source: scope,
        source_id: id.clone(),
        agent_exception,
        migrated,
        explicit: true,
        cap: None,
    };
    let mut rows = Vec::with_capacity(2);
    // An old-switch row that only confines is a cap human rows are read under too.
    if let Some((level, origin, grants)) =
        get_agent_row(conn, scope, scope_id, agent)?.filter(|(_, origin, grants)| {
            migration || *origin != AgentLevelOrigin::Migration || !grants
        })
    {
        rows.push((
            row(level, true, origin == AgentLevelOrigin::Migration),
            grants,
        ));
    }
    let setting = get_setting(conn, scope, scope_id)?;
    if let Some(level) = setting.level {
        rows.push((row(level, false, false), setting.grants));
    }
    Ok(rows)
}

/// The level in force for `agent` launched from `origin`: `(room, agent)`, the
/// room, `(workflow, agent)`, the workflow, `(instance, agent)`, the instance,
/// else Standard. Rooms and the delegation cap behave as in [`effective`]: the
/// lowest room wins, and a delegating room only lowers. A row written without
/// the raise gates only lowers what the wider rows give.
pub fn effective_for_agent(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &str,
) -> Result<AgentTrust> {
    resolve_for_agent(conn, origin, agent, true, None)
}

/// [`effective_for_agent`] with only the rows a human wrote: the migration rows
/// of the old switch left out.
pub fn human_effective_for_agent(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &str,
) -> Result<AgentTrust> {
    resolve_for_agent(conn, origin, agent, false, None)
}

/// [`effective_for_agent`] in a room with no row that only `parent` delegated to.
pub fn effective_for_agent_under(
    conn: &Connection,
    parent: &str,
    agent: &str,
) -> Result<AgentTrust> {
    resolve_for_agent(conn, &TrustOrigin::default(), agent, true, Some(parent))
}

fn resolve_for_agent(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &str,
    migration: bool,
    under: Option<&str>,
) -> Result<AgentTrust> {
    let mut room: Option<AgentTrust> = None;
    let mut cap: Option<AgentTrust> = None;
    let walker = Walker::Agent(agent, migration);
    let mut delegated = match under {
        Some(parent) => delegation_cap_from(conn, parent, walker)?,
        None => None,
    };
    for id in &origin.discussion_ids {
        let rows = agent_rows(conn, TrustScope::Room, Some(id), agent, migration)?;
        match walk_settings(rows, &mut cap) {
            Some(found) => keep_lowest(&mut room, found),
            None => {
                if let Some((level, parent)) = delegating_room_level(conn, id, walker)? {
                    if delegated.as_ref().is_none_or(|(kept, _)| level < *kept) {
                        delegated = Some((level, parent));
                    }
                }
            }
        }
    }
    let resolved = match room {
        Some(found) => found,
        None => unbounded_for_agent(conn, origin, agent, migration, &mut cap)?,
    };
    // The delegating room's cap holds the old switch too, as a confining row does.
    let capped = match (cap.as_ref().map(|row| row.level), &delegated) {
        (Some(cap), Some((up, _))) => Some(cap.min(*up)),
        (cap, up) => cap.or(up.as_ref().map(|(level, _)| *level)),
    };
    let resolved = match cap {
        Some(cap) if cap.level < resolved.level => cap,
        _ => resolved,
    };
    let resolved = match delegated {
        // At the same level, the delegating room's human level is what decides.
        Some((level, id))
            if level < resolved.level || (level == resolved.level && !resolved.explicit) =>
        {
            AgentTrust {
                level,
                source: TrustScope::Room,
                source_id: Some(id),
                agent_exception: false,
                migrated: false,
                explicit: true,
                cap: None,
            }
        }
        _ => resolved,
    };
    // Whatever lent the launch its level caps it, even over its own room's, and
    // holds the old switch as the other caps do.
    let lent = lent_level(conn, origin, under, walker)?;
    let capped = match (capped, &lent) {
        (Some(cap), Some((up, _, _))) => Some(cap.min(*up)),
        (cap, up) => cap.or(up.as_ref().map(|(level, _, _)| *level)),
    };
    let resolved = match lent {
        Some((level, source, id)) if level < resolved.level => AgentTrust {
            level,
            source,
            source_id: Some(id),
            agent_exception: false,
            migrated: false,
            explicit: true,
            cap: None,
        },
        _ => resolved,
    };
    Ok(AgentTrust {
        cap: capped,
        ..resolved
    })
}

fn unbounded_for_agent(
    conn: &Connection,
    origin: &TrustOrigin,
    agent: &str,
    migration: bool,
    cap: &mut Option<AgentTrust>,
) -> Result<AgentTrust> {
    let workflow_id = match (&origin.workflow_id, &origin.workflow_run_id) {
        (Some(id), _) => Some(id.clone()),
        (None, Some(run)) => workflow_of_run(conn, run)?,
        (None, None) => None,
    };
    let mut rows = Vec::new();
    if let Some(id) = workflow_id {
        rows.extend(agent_rows(
            conn,
            TrustScope::Workflow,
            Some(&id),
            agent,
            migration,
        )?);
    }
    rows.extend(agent_rows(
        conn,
        TrustScope::Instance,
        None,
        agent,
        migration,
    )?);
    Ok(walk_settings(rows, cap).unwrap_or(AgentTrust {
        level: TrustLevel::default(),
        source: TrustScope::Instance,
        source_id: None,
        agent_exception: false,
        migrated: false,
        explicit: false,
        cap: None,
    }))
}

/// What a grant approved, so lowering the level can take it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustObject {
    pub kind: &'static str,
    pub id: String,
    /// A step name, or the room of a scope grant.
    pub reference: Option<String>,
}

impl TrustObject {
    pub const QUICK_EXEC: &'static str = "quick_exec";
    pub const WORKFLOW_STEP: &'static str = "workflow_step";
    pub const ROOM_SCOPE_GRANT: &'static str = "room_scope_grant";

    pub fn quick_exec(id: &str) -> Self {
        Self {
            kind: Self::QUICK_EXEC,
            id: id.to_owned(),
            reference: None,
        }
    }

    pub fn workflow_step(workflow_id: &str, step: &str) -> Self {
        Self {
            kind: Self::WORKFLOW_STEP,
            id: workflow_id.to_owned(),
            reference: Some(step.to_owned()),
        }
    }

    pub fn room_scope_grant(grant_id: &str, discussion_id: &str) -> Self {
        Self {
            kind: Self::ROOM_SCOPE_GRANT,
            id: grant_id.to_owned(),
            reference: Some(discussion_id.to_owned()),
        }
    }
}

/// Whether the level in force for `origin` grants `approval` on its own, with
/// nothing journalled yet. `None`: ask as before. A host with no sandbox does
/// not stop a level: what it grants then runs without the vault protection,
/// which the panel and the acknowledgement named when the level was raised.
pub fn level_grants(
    conn: &Connection,
    origin: &TrustOrigin,
    approval: TrustApproval,
) -> Result<Option<EffectiveTrust>> {
    // An agent whose launch names no room, run or workflow (a host CLI seen by
    // its marker alone) is judged by nothing it was held to: never granted.
    // An empty id is no id (KT-2212, round 8), as `origin_project` reads it.
    let absent = |id: &Option<String>| id.as_deref().is_none_or(str::is_empty);
    if origin.discussion_ids.iter().all(String::is_empty)
        && absent(&origin.workflow_run_id)
        && absent(&origin.workflow_id)
    {
        return Ok(None);
    }
    let trust = effective(conn, origin)?;
    Ok(policy::grants(trust.level, approval).then_some(trust))
}

/// A gate asks: does the level in force for `origin` grant `approval` on its
/// own? When it does, the grant is journalled ("granted by trust level X") with
/// the object it approved, and the level is returned; otherwise `None` and the
/// gate asks as before. Fails closed: an unreadable setting is an error the
/// gate treats as "ask".
pub fn grant(
    conn: &Connection,
    origin: &TrustOrigin,
    approval: TrustApproval,
    subject: &str,
    project_id: Option<&str>,
    object: Option<TrustObject>,
) -> Result<Option<EffectiveTrust>> {
    grant_named(conn, origin, approval, subject, None, project_id, object)
}

/// Also keep the unformatted name at the time of the grant. The approval and
/// object reference identify how to word it in the reader's language.
pub fn grant_named(
    conn: &Connection,
    origin: &TrustOrigin,
    approval: TrustApproval,
    subject: &str,
    name: Option<&str>,
    project_id: Option<&str>,
    object: Option<TrustObject>,
) -> Result<Option<EffectiveTrust>> {
    let Some(trust) = level_grants(conn, origin, approval)? else {
        return Ok(None);
    };
    let mut origin = origin.clone();
    if project_id.is_some() {
        origin.project_id = project_id.map(str::to_owned);
    }
    journal(
        conn,
        Entry {
            event: "grant",
            approval: Some(approval),
            level: trust.level,
            source: trust.source,
            source_id: trust.source_id.as_deref(),
            origin: &origin,
            subject,
            detail: &format!(
                "granted by trust level {} ({})",
                trust.level.as_str(),
                trust.source.as_str()
            ),
            object: object.as_ref(),
            active: object.is_some(),
            agent: None,
            facts: name.map(|name| Facts {
                grant_name: Some(name.to_owned()),
                ..Facts::default()
            }),
        },
    )?;
    Ok(Some(trust))
}

/// A gate that approves an object: the level is consulted, the grant journalled
/// and `write` (the object's save, handed the open transaction) run as one unit,
/// on the one database connection, so a level lowered meanwhile cannot slip
/// between them. `Ok(false)`: the level no longer grants it, nothing was
/// journalled or written, and the gate asks as before. A failed `write` rolls
/// the grant back with it.
pub fn grant_and_write(
    conn: &Connection,
    origin: &TrustOrigin,
    approval: TrustApproval,
    subject: &str,
    project_id: Option<&str>,
    object: TrustObject,
    write: impl FnOnce(&Connection) -> Result<()>,
) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let granted = grant(&tx, origin, approval, subject, project_id, Some(object))?;
    if granted.is_none() {
        return Ok(false);
    }
    write(&tx)?;
    tx.commit()?;
    Ok(true)
}

/// [`grant_and_write`] with the gate's own re-check (KT-2212, round 7, D7),
/// in one IMMEDIATE transaction: `still` reads, on that transaction, whether
/// the object may still be approved by a level at all (for a Quick Exec line:
/// the origin's project and the human refusals). When it may not, nothing is
/// granted or journalled and `write` runs with `false` (the object is saved
/// without the level's approval). Otherwise the level is consulted as
/// [`grant_and_write`] does, and `write` runs with `true`. A decision a human
/// committed between the gate's first read and this write is therefore seen.
#[allow(clippy::too_many_arguments)]
pub fn grant_or_hold_and_write(
    conn: &Connection,
    origin: &TrustOrigin,
    approval: TrustApproval,
    subject: &str,
    project_id: Option<&str>,
    object: TrustObject,
    name: &str,
    still: impl FnOnce(&Connection) -> Result<bool>,
    write: impl FnOnce(&Connection, bool) -> Result<()>,
) -> Result<bool> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if !still(&tx)? {
        write(&tx, false)?;
        tx.commit()?;
        return Ok(true);
    }
    let granted = grant_named(
        &tx,
        origin,
        approval,
        subject,
        Some(name),
        project_id,
        Some(object),
    )?;
    if granted.is_none() {
        return Ok(false);
    }
    write(&tx, true)?;
    tx.commit()?;
    Ok(true)
}

/// What lowering a level took back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawn {
    pub approval: TrustApproval,
    pub kind: String,
    pub id: String,
    pub subject: String,
    /// The room a withdrawn room-scope grant was given to.
    pub room: Option<String>,
}

/// One row of an active grant, as [`withdraw`] reads it.
struct ActiveGrant {
    log_id: String,
    approval: Option<String>,
    kind: Option<String>,
    object_id: Option<String>,
    reference: Option<String>,
    subject: String,
    grant_name: Option<String>,
    level: String,
    source: String,
    source_id: Option<String>,
    discussion_id: Option<String>,
    /// Every room the grant's caller was bound to (JSON), NULL before 281.
    discussion_ids: Option<String>,
    workflow_id: Option<String>,
    project_id: Option<String>,
    /// The run the grant's launch ran in, NULL before 306.
    workflow_run_id: Option<String>,
}

impl ActiveGrant {
    // Unreadable journal metadata must never prevent an approval being withdrawn.
    fn grant_name(row: &rusqlite::Row<'_>) -> Option<String> {
        let json = row.get::<_, String>("facts").ok()?;
        serde_json::from_str::<Facts>(&json).ok()?.grant_name
    }

    /// The rooms the grant came from: the full set when journalled, else the
    /// single room older rows kept.
    fn rooms(&self) -> Vec<String> {
        self.discussion_ids
            .as_deref()
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
            .filter(|rooms| !rooms.is_empty())
            .unwrap_or_else(|| self.discussion_id.iter().cloned().collect())
    }
}

/// Take back every active grant the level now in force for its origin no
/// longer gives: the approval is removed from its object, the grant stops
/// being active, and a `withdrawn` line names it in the journal. A grant is
/// judged by the room or workflow it came from, so lowering a room to Standard
/// takes back what it got from the instance, and a room with a setting of its
/// own keeps what it was granted when the instance level goes down.
pub fn withdraw(conn: &Connection, by: &str) -> Result<Vec<Withdrawn>> {
    withdraw_for_level(conn, by, None)
}

fn withdraw_for_level(conn: &Connection, by: &str, owner: Option<&str>) -> Result<Vec<Withdrawn>> {
    let mut statement = conn.prepare(
        "SELECT id, approval, object_kind, object_id, object_ref, subject, level, \
                source, source_id, discussion_id, workflow_id, project_id, discussion_ids, \
                workflow_run_id, facts \
         FROM trust_audit_log \
         WHERE event = 'grant' AND active = 1 \
         ORDER BY at, rowid",
    )?;
    let grants: Vec<ActiveGrant> = statement
        .query_map([], |row| {
            Ok(ActiveGrant {
                log_id: row.get(0)?,
                approval: row.get(1)?,
                kind: row.get(2)?,
                object_id: row.get(3)?,
                reference: row.get(4)?,
                subject: row.get(5)?,
                grant_name: ActiveGrant::grant_name(row),
                level: row.get(6)?,
                source: row.get(7)?,
                source_id: row.get(8)?,
                discussion_id: row.get(9)?,
                workflow_id: row.get(10)?,
                project_id: row.get(11)?,
                discussion_ids: row.get(12)?,
                workflow_run_id: row.get(13)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    let mut withdrawn = Vec::new();
    for grant in grants {
        let Some(approval) = grant.approval.as_deref().and_then(TrustApproval::parse) else {
            continue;
        };
        let origin = TrustOrigin {
            discussion_ids: grant.rooms(),
            workflow_run_id: grant.workflow_run_id.clone(),
            workflow_id: grant.workflow_id.clone(),
            project_id: grant.project_id.clone(),
        };
        let in_force = effective(conn, &origin)?;
        if policy::grants(in_force.level, approval) {
            continue;
        }
        if let (Some(kind), Some(object_id)) = (grant.kind.as_deref(), grant.object_id.as_deref()) {
            take_back(conn, kind, object_id, grant.reference.as_deref())?;
        }
        conn.execute(
            "UPDATE trust_audit_log SET active = 0 WHERE id = ?1",
            [&grant.log_id],
        )?;
        let object = grant
            .kind
            .as_deref()
            .zip(grant.object_id.as_deref())
            .and_then(|(kind, id)| {
                Some(TrustObject {
                    kind: static_kind(kind)?,
                    id: id.to_owned(),
                    reference: grant.reference.clone(),
                })
            });
        journal(
            conn,
            Entry {
                event: "withdrawn",
                approval: Some(approval),
                level: TrustLevel::parse(&grant.level).unwrap_or_default(),
                source: TrustScope::parse(&grant.source).unwrap_or(TrustScope::Instance),
                source_id: grant.source_id.as_deref(),
                origin: &origin,
                subject: &grant.subject,
                detail: &format!(
                    "withdrawn by {by}: the trust level in force for it is now {} ({})",
                    in_force.level.as_str(),
                    in_force.source.as_str()
                ),
                object: object.as_ref(),
                active: false,
                agent: None,
                facts: Some(Facts {
                    grant_name: grant.grant_name.clone(),
                    withdrawal: Some(TrustWithdrawal::Level {
                        level: in_force.level,
                        source: in_force.source,
                        by: owner
                            .filter(|name| !matches!(*name, "" | "human"))
                            .map(str::to_owned),
                    }),
                    ..Facts::default()
                }),
            },
        )?;
        let room = (grant.kind.as_deref() == Some(TrustObject::ROOM_SCOPE_GRANT))
            .then(|| grant.reference.clone())
            .flatten();
        withdrawn.push(Withdrawn {
            approval,
            kind: grant.kind.unwrap_or_default(),
            id: grant.object_id.unwrap_or_default(),
            subject: grant.subject,
            room,
        });
    }
    Ok(withdrawn)
}

/// A human's decision takes back what a level approved of one object
/// (KT-2212, round 8: a refused Quick Exec line, or a line running a binary a
/// human just blocked), whatever the level in force: its approval is removed
/// (an object a human approved since keeps it: [`take_back`]), each active
/// grant of it stops being active, and a `withdrawn` line names `why`.
/// Returns how many active grants were withdrawn.
pub fn withdraw_object(
    conn: &Connection,
    object: &TrustObject,
    why: &str,
    reason: TrustWithdrawal,
) -> Result<usize> {
    take_back(conn, object.kind, &object.id, object.reference.as_deref())?;
    let mut statement = conn.prepare(
        "SELECT id, approval, subject, level, source, source_id, discussion_id, workflow_id, \
                project_id, discussion_ids, workflow_run_id, facts \
         FROM trust_audit_log \
         WHERE event = 'grant' AND active = 1 \
           AND object_kind = ?1 AND object_id = ?2 AND object_ref IS ?3 \
         ORDER BY at, rowid",
    )?;
    let grants: Vec<ActiveGrant> = statement
        .query_map(
            rusqlite::params![object.kind, object.id, object.reference],
            |row| {
                Ok(ActiveGrant {
                    log_id: row.get(0)?,
                    approval: row.get(1)?,
                    kind: Some(object.kind.to_owned()),
                    object_id: Some(object.id.clone()),
                    reference: object.reference.clone(),
                    subject: row.get(2)?,
                    grant_name: ActiveGrant::grant_name(row),
                    level: row.get(3)?,
                    source: row.get(4)?,
                    source_id: row.get(5)?,
                    discussion_id: row.get(6)?,
                    workflow_id: row.get(7)?,
                    project_id: row.get(8)?,
                    discussion_ids: row.get(9)?,
                    workflow_run_id: row.get(10)?,
                })
            },
        )?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    for grant in &grants {
        conn.execute(
            "UPDATE trust_audit_log SET active = 0 WHERE id = ?1",
            [&grant.log_id],
        )?;
        let origin = TrustOrigin {
            discussion_ids: grant.rooms(),
            workflow_run_id: grant.workflow_run_id.clone(),
            workflow_id: grant.workflow_id.clone(),
            project_id: grant.project_id.clone(),
        };
        journal(
            conn,
            Entry {
                event: "withdrawn",
                approval: grant.approval.as_deref().and_then(TrustApproval::parse),
                level: TrustLevel::parse(&grant.level).unwrap_or_default(),
                source: TrustScope::parse(&grant.source).unwrap_or(TrustScope::Instance),
                source_id: grant.source_id.as_deref(),
                origin: &origin,
                subject: &grant.subject,
                detail: &format!("withdrawn: {why}"),
                object: Some(object),
                active: false,
                agent: None,
                facts: Some(Facts {
                    grant_name: grant.grant_name.clone(),
                    withdrawal: Some(reason.clone()),
                    ..Facts::default()
                }),
            },
        )?;
    }
    Ok(grants.len())
}

/// Whether the journal holds an active level grant of `object`: what lowering
/// a level withdraws. A backup carries no journal, so a restored row's level
/// mark is kept only when this instance still holds its grant (KT-2212, round
/// 12); a mark with no grant would outlive every lowered level.
pub fn has_active_grant(conn: &Connection, object: &TrustObject) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM trust_audit_log \
         WHERE event = 'grant' AND active = 1 \
           AND object_kind = ?1 AND object_id = ?2 AND object_ref IS ?3)",
        rusqlite::params![object.kind, object.id, object.reference],
        |row| row.get(0),
    )?)
}

fn static_kind(kind: &str) -> Option<&'static str> {
    [
        TrustObject::QUICK_EXEC,
        TrustObject::WORKFLOW_STEP,
        TrustObject::ROOM_SCOPE_GRANT,
    ]
    .into_iter()
    .find(|known| *known == kind)
}

/// Remove the approval a level gave to one object. An object a human changed
/// since (the `by trust` mark is gone) or deleted is left as it is.
fn take_back(
    conn: &Connection,
    kind: &str,
    object_id: &str,
    reference: Option<&str>,
) -> Result<()> {
    match kind {
        TrustObject::QUICK_EXEC => {
            // A new `updated_at`: a form that read the approved line sees a
            // newer version and reloads it (KT-2212).
            conn.execute(
                "UPDATE quick_execs SET unmodelled_args_approved = 0, approved_by_trust = 0, \
                 updated_at = ?2 WHERE id = ?1 AND approved_by_trust = 1",
                rusqlite::params![object_id, chrono::Utc::now().to_rfc3339()],
            )?;
        }
        TrustObject::WORKFLOW_STEP => {
            let Some(step_name) = reference else {
                return Ok(());
            };
            let Some(mut workflow) = crate::db::workflows::get_workflow(conn, object_id)? else {
                return Ok(());
            };
            let mut changed = false;
            for step in workflow
                .steps
                .iter_mut()
                .chain(workflow.on_failure.iter_mut())
                .filter(|step| step.name == step_name && step.exec_approved_by_trust == Some(true))
            {
                step.exec_unmodelled_args_approved = None;
                step.exec_approved_by_trust = None;
                changed = true;
            }
            if changed {
                crate::db::workflows::update_workflow_as_agent_by(
                    conn,
                    &workflow,
                    &crate::models::WorkflowAuthor::system("trust level"),
                )?;
            }
        }
        TrustObject::ROOM_SCOPE_GRANT => {
            let Some(room) = reference else {
                return Ok(());
            };
            // Already revoked by a human: nothing is left to take back.
            let _ = crate::db::discussion_scope_grants::revoke(
                conn,
                room,
                object_id,
                "trust level",
                Some("the trust level that granted it was lowered"),
            );
        }
        _ => {}
    }
    Ok(())
}

pub use crate::core::uplink::delete_and_withdraw;

fn withdraw_for_deletion(conn: &Connection, by: &str) -> Result<()> {
    withdraw(conn, by).map(|_| ())
}
inventory::submit! { crate::core::uplink::TrustWithdrawal(withdraw_for_deletion) }

/// Days a line is kept, and the lines kept of [`Kept::General`]. An active
/// grant is exempt from both: it is what a lowered level withdraws.
pub const AUDIT_MAX_DAYS: i64 = 180;
pub const AUDIT_MAX_ROWS: i64 = 10_000;

/// Refused codes, lockout alerts included. Each counts toward the
/// lockout's daily cap, so this cap holds weeks of them.
pub const AUDIT_MAX_REFUSALS: i64 = 1_000;

/// Lines any caller can write without the owner's proof: refused grants, "no
/// enrolment" refusals, level writes that passed no gate.
pub const AUDIT_MAX_UNPROVEN: i64 = 1_000;

/// Lines that needed the owner's proof or the gates. Human-scale in use; the cap
/// only bounds the disk where confirmation alone passes (no authenticator).
pub const AUDIT_MAX_OWNER: i64 = 50_000;

/// How a journal line is kept. Each class is capped on its own, so a flood of
/// one never pushes another out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    /// Grants, withdrawals, and lines written before `facts`: [`AUDIT_MAX_ROWS`].
    General,
    /// A refused code or a lockout alert: [`AUDIT_MAX_REFUSALS`].
    Refusal,
    /// [`AUDIT_MAX_UNPROVEN`].
    Unproven,
    /// What needed the owner's proof or the gates: [`AUDIT_MAX_OWNER`].
    Owner,
}

impl Kept {
    fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Refusal => "refusal",
            Self::Unproven => "unproven",
            Self::Owner => "owner",
        }
    }

    fn cap(self) -> i64 {
        match self {
            Self::General => AUDIT_MAX_ROWS,
            Self::Refusal => AUDIT_MAX_REFUSALS,
            Self::Unproven => AUDIT_MAX_UNPROVEN,
            Self::Owner => AUDIT_MAX_OWNER,
        }
    }
}

/// [`kept_as`] on a stored line, arm for arm. Unreadable facts read as none, as
/// in [`audit_entries`].
const KEPT_AS: &str = "(CASE \
     WHEN facts IS NULL OR NOT json_valid(facts) THEN 'general' \
     WHEN json_extract(facts, '$.grant_name') IS NOT NULL OR json_extract(facts, '$.withdrawal') IS NOT NULL THEN 'general' \
     WHEN json_extract(facts, '$.proof_kind') IS NULL THEN \
       CASE WHEN json_extract(facts, '$.gated') = 1 THEN 'owner' ELSE 'unproven' END \
     WHEN json_extract(facts, '$.proof_refusal') IS NULL THEN 'owner' \
     WHEN json_extract(facts, '$.proof_kind') = 'code' \
      AND json_extract(facts, '$.proof_refusal') IN ('invalid', 'locked', 'recovery_while_locked') \
       THEN 'refusal' \
     ELSE 'unproven' END)";

fn kept_as(facts: Option<&Facts>) -> Kept {
    use TrustProofKind as Kind;
    use TrustProofRefusal as Refused;
    let Some(facts) = facts else {
        return Kept::General;
    };
    // Adding display facts must not move grants or withdrawals to the settings cap.
    if facts.grant_name.is_some() || facts.withdrawal.is_some() {
        return Kept::General;
    }
    // Exhaustive so a new proof or refusal kind must be placed here and in `KEPT_AS`.
    match (facts.proof_kind, facts.proof_refusal) {
        (None, _) if facts.gated => Kept::Owner,
        (None, _) => Kept::Unproven,
        (Some(Kind::Code | Kind::Grant | Kind::ConfirmationOnly | Kind::AdminSecret), None) => {
            Kept::Owner
        }
        (
            Some(Kind::Code),
            Some(Refused::Invalid | Refused::Locked | Refused::RecoveryWhileLocked),
        ) => Kept::Refusal,
        (Some(Kind::Code), Some(Refused::NotEnrolled))
        | (Some(Kind::Grant | Kind::ConfirmationOnly | Kind::AdminSecret), Some(_)) => {
            Kept::Unproven
        }
    }
}

/// Expired lines go, then the oldest of `kept`'s class beyond its cap: a line
/// only ever pushes out lines of its own class.
fn prune(conn: &Connection, kept: Kept) -> Result<()> {
    prune_at(conn, Utc::now(), kept)
}

fn prune_at(conn: &Connection, now: chrono::DateTime<Utc>, kept: Kept) -> Result<()> {
    let cutoff = (now - chrono::Duration::days(AUDIT_MAX_DAYS)).to_rfc3339();
    conn.execute(
        "DELETE FROM trust_audit_log WHERE active = 0 AND at < ?1",
        [cutoff],
    )?;
    let cap = kept.cap();
    conn.execute(
        &format!(
            "DELETE FROM trust_audit_log WHERE active = 0 AND {KEPT_AS} = ?1 AND rowid <= \
             (SELECT rowid FROM trust_audit_log WHERE active = 0 AND {KEPT_AS} = ?1 \
              ORDER BY rowid DESC LIMIT 1 OFFSET ?2)"
        ),
        params![kept.as_str(), cap],
    )?;
    Ok(())
}

/// One journal line to write.
struct Entry<'a> {
    event: &'a str,
    approval: Option<TrustApproval>,
    level: TrustLevel,
    source: TrustScope,
    source_id: Option<&'a str>,
    origin: &'a TrustOrigin,
    subject: &'a str,
    detail: &'a str,
    object: Option<&'a TrustObject>,
    active: bool,
    agent: Option<&'a str>,
    facts: Option<Facts>,
}

/// What a line says, as data (the `facts` column, JSON): the screen words it in
/// the reader's language, where `subject` and `detail` stay English.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Facts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grant_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    withdrawal: Option<TrustWithdrawal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    set_by: Option<TrustSetBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    set_by_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_level: Option<TrustLevel>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cleared: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    confines_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    switch_migration: bool,
    /// A level line whose write passed the raise gates (see [`Kept`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proof_kind: Option<TrustProofKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proof_refusal: Option<TrustProofRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locked_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    object: Option<String>,
}

impl Facts {
    /// A level write by `writer`: the boot carry, the old switch, or the owner
    /// (named unless the instance has no name for them).
    fn set_by(writer: Writer<'_>, gated: Gated) -> Self {
        let (kind, name) = match writer {
            Writer::Migration => (TrustSetBy::Migration, None),
            Writer::OldSwitch => (TrustSetBy::OldSwitch, None),
            Writer::Owner("" | "human") => (TrustSetBy::Human, None),
            Writer::Owner(name) => (TrustSetBy::Human, Some(name.to_owned())),
        };
        Self {
            set_by: Some(kind),
            set_by_name: name,
            gated: gated == Gated::Yes,
            ..Self::default()
        }
    }

    /// A proof line: what authorised the call, and where it was spent.
    fn proof(kind: TrustProofKind, binding: &crate::core::trust_proof::Binding) -> Self {
        Self {
            proof_kind: Some(kind),
            channel: Some(binding.channel.as_str().to_owned()),
            route: Some(binding.route.clone()),
            object: Some(binding.object.clone()),
            ..Self::default()
        }
    }
}

impl Default for Entry<'_> {
    fn default() -> Self {
        static NO_ORIGIN: TrustOrigin = TrustOrigin {
            discussion_ids: Vec::new(),
            workflow_run_id: None,
            workflow_id: None,
            project_id: None,
        };
        Self {
            event: "setting",
            approval: None,
            level: TrustLevel::Standard,
            source: TrustScope::Instance,
            source_id: None,
            origin: &NO_ORIGIN,
            subject: "",
            detail: "",
            object: None,
            active: false,
            agent: None,
            facts: None,
        }
    }
}

fn journal(conn: &Connection, entry: Entry<'_>) -> Result<()> {
    // KT-2152 — a level changed: a code typed before it proves nothing more.
    if entry.event == "setting" {
        crate::core::strong_window::close_all();
    }
    let kept = kept_as(entry.facts.as_ref());
    let origin = entry.origin;
    let workflow_id = match (&origin.workflow_id, &origin.workflow_run_id) {
        (Some(id), _) => Some(id.clone()),
        (None, Some(run)) => workflow_of_run(conn, run)?,
        (None, None) => None,
    };
    conn.execute(
        "INSERT INTO trust_audit_log \
         (id, at, event, approval, level, source, source_id, discussion_id, workflow_id, \
          project_id, subject, detail, object_kind, object_id, object_ref, active, \
          discussion_ids, workflow_run_id, agent, facts) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, \
                 ?19, ?20)",
        params![
            uuid::Uuid::new_v4().to_string(),
            Utc::now().to_rfc3339(),
            entry.event,
            entry.approval.map(TrustApproval::as_str),
            entry.level.as_str(),
            entry.source.as_str(),
            entry.source_id,
            origin.discussion_ids.first(),
            workflow_id,
            origin.project_id,
            entry.subject,
            entry.detail,
            entry.object.map(|o| o.kind),
            entry.object.map(|o| o.id.as_str()),
            entry.object.and_then(|o| o.reference.as_deref()),
            i32::from(entry.active),
            (!origin.discussion_ids.is_empty())
                .then(|| serde_json::to_string(&origin.discussion_ids))
                .transpose()
                .map_err(|e| anyhow::anyhow!(e))?,
            origin.workflow_run_id,
            entry.agent,
            entry
                .facts
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| anyhow::anyhow!(e))?,
        ],
    )?;
    prune(conn, kept)
}

/// A strong-confirmation code was spent (`proof`) or refused (`proof_refused`)
/// on a call, whatever channel carried it. The code itself is never stored: the
/// line names the channel, the route and the object it was spent on. A refusal
/// for a lockout is not journalled (it would let a flood fill the journal).
/// `kind` is a code or a grant; `refused` is None when it was accepted.
pub fn record_proof(
    conn: &Connection,
    kind: TrustProofKind,
    refused: Option<Refusal>,
    binding: &crate::core::trust_proof::Binding,
    reason: &str,
) -> Result<()> {
    journal(
        conn,
        Entry {
            event: if refused.is_none() {
                "proof"
            } else {
                "proof_refused"
            },
            subject: &format!("{} · {}", binding.route, binding.object),
            detail: &format!(
                "confirmation code {reason} through the {} channel",
                binding.channel.as_str()
            ),
            facts: Some(Facts {
                proof_refusal: refused.map(|refused| refused.kind),
                locked_secs: refused.and_then(|refused| refused.locked_secs),
                ..Facts::proof(kind, binding)
            }),
            ..Entry::default()
        },
    )
}

/// Why a code was refused, as [`record_proof`] journals it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub kind: TrustProofRefusal,
    /// The lockout the refusal started, in seconds.
    pub locked_secs: Option<u32>,
}

impl Refusal {
    pub fn new(kind: TrustProofRefusal) -> Self {
        Self {
            kind,
            locked_secs: None,
        }
    }

    pub fn locked(secs: u64) -> Self {
        Self {
            kind: TrustProofRefusal::Locked,
            locked_secs: Some(u32::try_from(secs).unwrap_or(u32::MAX)),
        }
    }
}

/// The journal line of a checked code: its refusal (None when accepted) and the
/// reason it gives. None for a lockout already running or an unreadable record:
/// a flood of attempts must not fill the journal.
pub fn proof_note(
    checked: &std::result::Result<(), crate::core::trust_proof::ProofError>,
) -> Option<(Option<Refusal>, String)> {
    use crate::core::trust_proof::ProofError;
    match checked {
        Ok(()) => Some((None, "accepted".to_owned())),
        Err(ProofError::Invalid) => Some((
            Some(Refusal::new(TrustProofRefusal::Invalid)),
            "missing, wrong or already used".to_owned(),
        )),
        Err(ProofError::NotEnrolled) => Some((
            Some(Refusal::new(TrustProofRefusal::NotEnrolled)),
            "refused: no enrolment".to_owned(),
        )),
        // The failure that starts a lockout is the one line of a flood that is
        // always written: an alert the owner reads in the journal.
        Err(ProofError::NowLocked(secs)) => Some((
            Some(Refusal::locked(*secs)),
            format!("wrong — ALERT: repeated failures, the confirmation is locked for {secs} s"),
        )),
        // A guess at a recovery code during a lockout is no free try: it counts
        // toward the daily cap and leaves a line.
        Err(ProofError::RecoveryRefused(_)) => Some((
            Some(Refusal::new(TrustProofRefusal::RecoveryWhileLocked)),
            "wrong recovery code while locked (counted toward the daily cap)".to_owned(),
        )),
        Err(_) => None,
    }
}

/// KT-2103, decision 7 — a raise accepted on the explicit confirmation alone,
/// since no authenticator is enrolled: the journal says no code was asked.
pub fn record_confirmation_only(
    conn: &Connection,
    binding: &crate::core::trust_proof::Binding,
) -> Result<()> {
    journal(
        conn,
        Entry {
            event: "proof",
            subject: &format!("{} · {}", binding.route, binding.object),
            detail: &format!(
                "no authenticator enrolled: the explicit confirmation alone was accepted through the {} channel",
                binding.channel.as_str()
            ),
            facts: Some(Facts::proof(TrustProofKind::ConfirmationOnly, binding)),
            ..Entry::default()
        },
    )
}

/// An enrolment step the admin secret authorised (`begin` or `confirm`): the
/// journal names the route and the channel, never the secret or a code.
pub fn record_enrolment_step(
    conn: &Connection,
    route: &str,
    channel: crate::core::trust_proof::Channel,
) -> Result<()> {
    journal(
        conn,
        Entry {
            event: "proof",
            subject: &format!("{route} · proof"),
            detail: &format!(
                "enrolment step authorised by the admin secret through the {} channel",
                channel.as_str()
            ),
            facts: Some(Facts {
                proof_kind: Some(TrustProofKind::AdminSecret),
                channel: Some(channel.as_str().to_owned()),
                route: Some(route.to_owned()),
                ..Facts::default()
            }),
            ..Entry::default()
        },
    )
}

/// The journal, newest first.
pub fn audit_entries(conn: &Connection, limit: usize) -> Result<Vec<TrustAuditEntry>> {
    let mut statement = conn.prepare(
        "SELECT id, at, event, approval, level, source, source_id, discussion_id, workflow_id, \
                project_id, subject, detail, object_kind, object_id, object_ref, active, \
                agent, facts \
         FROM trust_audit_log ORDER BY at DESC, rowid DESC LIMIT ?1",
    )?;
    let rows = statement.query_map([limit as i64], |row| {
        let approval: Option<String> = row.get(3)?;
        let level: String = row.get(4)?;
        let source: String = row.get(5)?;
        let agent: Option<String> = row.get(16)?;
        // A line written before the column, or unreadable, has no facts: the
        // reader falls back to its subject and detail.
        let facts: Facts = row
            .get::<_, Option<String>>(17)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        // The marker row names no agent, whenever it was written.
        let marker = agent.as_deref() == Some(SWITCH_MIGRATION_MARKER);
        Ok(TrustAuditEntry {
            id: row.get(0)?,
            at: row.get(1)?,
            event: row.get(2)?,
            approval: approval.as_deref().and_then(TrustApproval::parse),
            level: TrustLevel::parse(&level).unwrap_or_default(),
            source: TrustScope::parse(&source).unwrap_or(TrustScope::Instance),
            source_id: row.get(6)?,
            discussion_id: row.get(7)?,
            workflow_id: row.get(8)?,
            project_id: row.get(9)?,
            subject: row.get(10)?,
            detail: row.get(11)?,
            grant_name: facts.grant_name,
            withdrawal: facts.withdrawal,
            object_kind: row.get(12)?,
            object_id: row.get(13)?,
            object_ref: row.get(14)?,
            active: row.get::<_, i32>(15)? != 0,
            agent: agent.filter(|_| !marker),
            set_by: facts.set_by,
            set_by_name: facts.set_by_name,
            previous_level: facts.previous_level,
            cleared: facts.cleared,
            confines_only: facts.confines_only,
            switch_migration: marker || facts.switch_migration,
            proof_kind: facts.proof_kind,
            proof_refusal: facts.proof_refusal,
            locked_secs: facts.locked_secs,
            channel: facts.channel,
            route: facts.route,
            proof_object: facts.object,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// [`set_level`] for a test written inside a production module: only test
/// builds have it, so the scan keeping level writers on the human routes holds.
#[cfg(any(test, feature = "test-support"))]
pub fn set_level_for_tests(
    conn: &Connection,
    scope: TrustScope,
    scope_id: Option<&str>,
    level: TrustLevel,
    set_by: &str,
) -> Result<Vec<Withdrawn>> {
    set_level(conn, scope, scope_id, level, set_by)
}

/// [`migrate_agent_switches`] for a test written inside a production module.
#[cfg(any(test, feature = "test-support"))]
pub fn migrate_agent_switches_for_tests(
    conn: &Connection,
    switches: &[(String, bool)],
) -> Result<usize> {
    migrate_agent_switches(conn, switches)
}

#[cfg(test)]
#[path = "trust_journal_tests.rs"]
mod trust_journal_tests;
