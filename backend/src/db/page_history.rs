//! KT-2772. The revisions an Artifact keeps. The current one always stays, and so does one an
//! action or a launch refers to: removing it would remove them too.
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{LivePageHistory, RemovableRevisions};

/// What keeps a revision `r` of a page `p`, whatever the limit.
const FREE: &str = "r.id <> p.current_revision_id
       AND NOT EXISTS (SELECT 1 FROM live_page_actions a WHERE a.live_page_revision_id = r.id)
       AND NOT EXISTS (
           SELECT 1 FROM live_page_action_launches l WHERE l.live_page_revision_id = r.id)";

/// The revisions whose ids ?1 lists.
const LISTED: &str = "SELECT value FROM json_each(?1)";

/// Which limit an Artifact is looked at with.
#[derive(Clone, Copy)]
pub enum Limit {
    InForce,
    Follow,
    Keep(u32),
}

/// What a limit or a removal takes away.
#[derive(Default)]
pub struct Going {
    page: String,
    ids: Vec<String>,
    before: u64,
}

pub enum Outcome {
    Done,
    Missing,
    /// What would go is no longer what the person was shown.
    Changed,
}

/// Names a set of revisions, so that a yes is for these only. Empty when nothing goes.
pub fn seen(all: &[Going]) -> String {
    let mut ids: Vec<&str> = all
        .iter()
        .flat_map(|going| going.ids.iter().map(String::as_str))
        .collect();
    if ids.is_empty() {
        return String::new();
    }
    ids.sort_unstable();
    crate::core::repository_resources::sha256(ids.join("\n").as_bytes())
}

/// The oldest revision among the `kept` newest, `None` when there are not more.
fn oldest_kept(conn: &Connection, page_id: &str, kept: u32) -> Result<Option<u64>> {
    let Some(skip) = kept.checked_sub(1) else {
        return Ok(None);
    };
    let found: Option<i64> = conn
        .query_row(
            "SELECT revision FROM live_page_revisions WHERE page_id = ?1
             ORDER BY revision DESC LIMIT 1 OFFSET ?2",
            params![page_id, skip],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.and_then(|revision| u64::try_from(revision).ok()))
}

/// The revisions before `before` that nothing holds.
fn going_before(conn: &Connection, id: &str, before: u64) -> Result<Going> {
    let sql = i64::try_from(before).context("Artifact revision exceeds SQLite range")?;
    let ids = conn
        .prepare_cached(&format!(
            "SELECT r.id FROM live_page_revisions r JOIN live_pages p ON p.id = r.page_id
             WHERE r.page_id = ?1 AND r.revision < ?2 AND {FREE}"
        ))?
        .query_map(params![id, sql], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Going {
        page: id.to_string(),
        ids,
        before,
    })
}

fn going(conn: &Connection, id: &str, kept: u32) -> Result<Going> {
    match oldest_kept(conn, id, kept)? {
        Some(before) => going_before(conn, id, before),
        None => Ok(Going::default()),
    }
}

/// What every Artifact without a limit of its own loses when `kept` stay.
pub fn inherited(conn: &Connection, kept: u32) -> Result<Vec<Going>> {
    let mut all = Vec::new();
    for (id, own) in own_limits(conn)? {
        if own.is_none() {
            let going = going(conn, &id, kept)?;
            if !going.ids.is_empty() {
                all.push(going);
            }
        }
    }
    Ok(all)
}

/// How many revisions go and the room they free. A file counts once, and only when nothing
/// else holds its content.
pub fn weigh(conn: &Connection, all: &[Going]) -> Result<RemovableRevisions> {
    let ids: Vec<&String> = all.iter().flat_map(|going| &going.ids).collect();
    if ids.is_empty() {
        return Ok(RemovableRevisions::default());
    }
    let listed = serde_json::to_string(&ids)?;
    let html: i64 = conn.query_row(
        &format!(
            "SELECT COALESCE(SUM(octet_length(html)), 0) FROM live_page_revisions
             WHERE id IN ({LISTED})"
        ),
        [&listed],
        |row| row.get(0),
    )?;
    let files: i64 = conn.query_row(
        &format!(
            "WITH gone AS MATERIALIZED ({LISTED})
             SELECT COALESCE(SUM(size), 0) FROM (
                 SELECT MAX(f.size_bytes) AS size FROM live_page_revision_files f
                 WHERE f.revision_id IN gone
                   AND NOT EXISTS (SELECT 1 FROM assets a WHERE a.sha256 = f.sha256)
                   AND NOT EXISTS (
                       SELECT 1 FROM live_page_revision_files o
                       WHERE o.sha256 = f.sha256 AND o.revision_id NOT IN gone)
                 GROUP BY f.sha256)"
        ),
        [&listed],
        |row| row.get(0),
    )?;
    Ok(RemovableRevisions {
        revisions: ids.len() as u32,
        bytes: (html + files) as u64,
        before: all.first().map_or(0, |going| going.before),
        seen: seen(all),
    })
}

/// How many revisions all the Artifacts have, and their weight, each content once.
pub fn whole(conn: &Connection) -> Result<(u32, u64)> {
    let (revisions, html): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(octet_length(html)), 0) FROM live_page_revisions",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let files: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size), 0) FROM (
             SELECT MAX(size_bytes) AS size FROM live_page_revision_files GROUP BY sha256)",
        [],
        |row| row.get(0),
    )?;
    Ok((revisions as u32, (html + files) as u64))
}

/// Every Artifact with the limit it has of its own.
pub fn own_limits(conn: &Connection) -> Result<Vec<(String, Option<u32>)>> {
    Ok(conn
        .prepare("SELECT id, revisions_kept FROM live_pages ORDER BY id")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn own_limit(conn: &Connection, id: &str) -> Result<Option<u32>> {
    Ok(conn.query_row(
        "SELECT revisions_kept FROM live_pages WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?)
}

/// How many revisions `page_id` has, and what the limit `asked` would remove.
pub fn of(
    conn: &Connection,
    page_id: &str,
    default: u32,
    asked: Limit,
) -> Result<Option<LivePageHistory>> {
    let Some(id) = super::live_pages::resolve_live_page_id(conn, page_id)? else {
        return Ok(None);
    };
    let kept = own_limit(conn, &id)?;
    let (revisions, html): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(octet_length(html)), 0)
         FROM live_page_revisions WHERE page_id = ?1",
        [&id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let files: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size), 0) FROM (
             SELECT MAX(f.size_bytes) AS size FROM live_page_revision_files f
             JOIN live_page_revisions r ON r.id = f.revision_id
             WHERE r.page_id = ?1 GROUP BY f.sha256)",
        [&id],
        |row| row.get(0),
    )?;
    let limit = match asked {
        Limit::InForce => kept.unwrap_or(default),
        Limit::Follow => default,
        Limit::Keep(asked) => asked,
    };
    let removable = weigh(conn, &[going(conn, &id, limit)?])?;
    Ok(Some(LivePageHistory {
        revisions: revisions as u32,
        bytes: (html + files) as u64,
        kept,
        default_kept: default,
        removable,
    }))
}

/// Gives `page_id` a limit of its own (`None` follows the setting, 0 keeps all) and applies
/// it, when what goes is what `shown` names.
pub fn set_limit(
    conn: &Connection,
    root: &Path,
    page_id: &str,
    kept: Option<u32>,
    default: u32,
    shown: &str,
) -> Result<Outcome> {
    let Some(id) = super::live_pages::resolve_live_page_id(conn, page_id)? else {
        return Ok(Outcome::Missing);
    };
    let all = [going(conn, &id, kept.unwrap_or(default))?];
    if seen(&all) != shown {
        return Ok(Outcome::Changed);
    }
    conn.execute(
        "UPDATE live_pages SET revisions_kept = ?2 WHERE id = ?1",
        params![id, kept],
    )?;
    let [going] = all;
    remove(conn, root, &going)?;
    Ok(Outcome::Done)
}

/// Removes once the revisions before `before`, when they are those `shown` names.
pub fn remove_before(
    conn: &Connection,
    root: &Path,
    page_id: &str,
    before: u64,
    shown: &str,
) -> Result<Outcome> {
    let Some(id) = super::live_pages::resolve_live_page_id(conn, page_id)? else {
        return Ok(Outcome::Missing);
    };
    let all = [going_before(conn, &id, before)?];
    if seen(&all) != shown {
        return Ok(Outcome::Changed);
    }
    let [going] = all;
    remove(conn, root, &going)?;
    Ok(Outcome::Done)
}

/// [`remove`] for the setting of every Artifact: one given its own limit since keeps to it.
pub fn remove_inherited(conn: &Connection, root: &Path, going: &Going) -> Result<usize> {
    let follows = conn
        .prepare_cached("SELECT 1 FROM live_pages WHERE id = ?1 AND revisions_kept IS NULL")?
        .exists([&going.page])?;
    if !follows {
        return Ok(0);
    }
    remove(conn, root, going)
}

/// Removes these revisions, but one something holds since, and the files only they had.
pub fn remove(conn: &Connection, root: &Path, going: &Going) -> Result<usize> {
    if going.ids.is_empty() {
        return Ok(0);
    }
    let listed = serde_json::to_string(&going.ids)?;
    let free = format!(
        "SELECT r.id FROM live_page_revisions r JOIN live_pages p ON p.id = r.page_id
         WHERE r.id IN ({LISTED}) AND {FREE}"
    );
    let tx = conn.unchecked_transaction()?;
    let hashes: Vec<String> = tx
        .prepare(&format!(
            "SELECT DISTINCT sha256 FROM live_page_revision_files WHERE revision_id IN ({free})"
        ))?
        .query_map([&listed], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let gone = tx.execute(
        &format!("DELETE FROM live_page_revisions WHERE id IN ({free})"),
        [&listed],
    )?;
    tx.commit()?;
    for sha256 in &hashes {
        super::assets::drop_unnamed(conn, root, sha256)?;
    }
    Ok(gone)
}

/// Applies the limit of `page_id`: its own, else `default`.
pub fn apply(conn: &Connection, root: &Path, page_id: &str, default: u32) -> Result<usize> {
    let Some(id) = super::live_pages::resolve_live_page_id(conn, page_id)? else {
        return Ok(0);
    };
    let kept = own_limit(conn, &id)?.unwrap_or(default);
    remove(conn, root, &going(conn, &id, kept)?)
}

/// [`apply`] once a revision is saved, which a failure here does not undo.
pub fn after_save(conn: &Connection, root: &Path, page_id: &str, default: u32) {
    if let Err(error) = apply(conn, root, page_id, default) {
        tracing::warn!("Older revisions of an Artifact were not removed: {error:#}");
    }
}

#[cfg(test)]
#[path = "page_history_test.rs"]
mod tests;
