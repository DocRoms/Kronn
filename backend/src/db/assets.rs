//! The rows of the library (KT-2074), and the only code that moves its files in or out.
//! Everything here runs on the write connection, one closure at a time: an add and a
//! delete of the same content never cross.

use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension, Row};

use crate::core::asset_store::{self, AssetRefusal, Received};
use crate::models::{
    Asset, AssetAdded, AssetExport, AssetInDiscussion, AssetLimits, AssetNotDeleted, AssetOrigin,
    AssetPage, AssetSelectionFacts, AssetSort, AssetSource, AssetSourceKind, AssetTagCount,
    AssetUsage, AssetUse, AssetsDeleted, LibraryPlace,
};

const UNKNOWN_TYPE: &str = "application/octet-stream";
const MAX_NAME_CHARS: usize = 200;
pub const MAX_TAGS: usize = 30;
const MAX_TAG_CHARS: usize = 60;
const MAX_DESCRIPTION_CHARS: usize = 2_000;
pub const MAX_PAGE: usize = 200;

/// Where a file comes from, as the caller knows it.
#[derive(Debug, Clone)]
pub struct Origin {
    pub kind: AssetSourceKind,
    pub source_id: String,
    pub discussion_id: Option<String>,
    pub prompt: Option<String>,
    pub recipe_json: Option<String>,
    pub cli_session: Option<i64>,
    pub made_at: Option<String>,
    /// The file of the discussion it is, for a generation that makes several.
    pub file_id: Option<String>,
}

impl Origin {
    pub fn new(kind: AssetSourceKind, source_id: &str) -> Self {
        Self {
            kind,
            source_id: source_id.to_string(),
            discussion_id: None,
            prompt: None,
            recipe_json: None,
            cli_session: None,
            made_at: None,
            file_id: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewAsset {
    /// `None`: General.
    pub project_id: Option<String>,
    pub name: String,
    /// The type the name suggests; kept only when the bytes do not say.
    pub declared_type: Option<String>,
    pub tags: Vec<String>,
    pub creator: String,
    pub origin: Origin,
}

/// Who reads. An agent sees where a file of its projects came from; for any other it
/// sees neither the discussion, nor the prompt, nor the recipe.
#[derive(Debug, Clone)]
pub enum Viewer {
    Owner,
    Agent {
        projects: Vec<String>,
        discussions: Vec<String>,
    },
}

#[derive(Debug, Clone, Default)]
pub struct AssetFilter {
    /// The spaces to look in (`None` inside: General). Empty: nowhere.
    pub spaces: Option<Vec<Option<String>>>,
    /// Words of the name, a tag or the prompt.
    pub query: Option<String>,
    /// `image`, or `image/png`.
    pub media_type: Option<String>,
    pub source: Option<AssetSourceKind>,
    pub tag: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Added during the last days.
    pub since_days: Option<u32>,
    pub used: Option<AssetUse>,
    pub sort: AssetSort,
    pub limit: usize,
    /// The next files after a page, in the default order only.
    pub cursor: Option<String>,
    /// A numbered page, from 1. It wins over `cursor`.
    pub page: Option<usize>,
}

/// An attachment of a discussion holds this file: by its content, or as what it came from
/// when that attachment was never compared.
const IN_DISCUSSION: &str = "(EXISTS (SELECT 1 FROM context_files f
         JOIN discussions d ON d.id = f.discussion_id
             WHERE f.original_size = a.size AND f.sha256 = a.sha256)
     OR EXISTS (SELECT 1 FROM asset_sources s JOIN context_files f ON f.id = s.file_id
         JOIN discussions d ON d.id = f.discussion_id WHERE s.asset_id = a.id))";
const EXPORTED: &str = "EXISTS (SELECT 1 FROM asset_exports e WHERE e.asset_id = a.id)";

/// A name for people: one line, no path, no control character.
pub fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let kept: String = last
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let kept = kept.trim();
    if kept.is_empty() { "file" } else { kept }.to_string()
}

fn clean_description(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(MAX_DESCRIPTION_CHARS)
        .collect();
    kept.trim().to_string()
}

pub fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for tag in tags {
        let tag: String = tag
            .trim()
            .to_lowercase()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_TAG_CHARS)
            .collect();
        if !tag.is_empty() && !kept.contains(&tag) && kept.len() < MAX_TAGS {
            kept.push(tag);
        }
    }
    kept
}

fn media_type(received: &Received, declared: Option<&str>) -> String {
    match (received.recognised, declared) {
        (Some(proved), _) => proved,
        // It says it is a picture, its bytes do not.
        (None, Some(said)) if asset_store::shown_in_place(said) => UNKNOWN_TYPE,
        (None, Some(said)) => said,
        (None, None) => UNKNOWN_TYPE,
    }
    .to_string()
}

fn find_id(conn: &Connection, project: Option<&str>, sha256: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM assets WHERE project_id IS ?1 AND sha256 = ?2",
            params![project, sha256],
            |row| row.get(0),
        )
        .optional()?)
}

/// Refuse what would take a space over its limit. Nothing is ever removed to make room.
fn check_room(
    conn: &Connection,
    project: Option<&str>,
    more: u64,
    limits: AssetLimits,
) -> Result<()> {
    let used = usage(conn, project, limits)?.bytes;
    if used + more > limits.scope_bytes() {
        return Err(AssetRefusal::SpaceFull {
            used_mb: used / AssetLimits::MB,
            limit_mb: limits.scope_mb,
        }
        .into());
    }
    Ok(())
}

/// The same origin is kept once: asking twice adds nothing. Two sessions that bring the
/// same content are two origins.
fn add_source(
    conn: &Connection,
    asset_id: &str,
    origin: &Origin,
    creator: &str,
    now: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO asset_sources
             (asset_id, kind, source_id, discussion_id, prompt, recipe_json, creator, created_at,
              cli_session, made_at, file_id)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
         WHERE NOT EXISTS (SELECT 1 FROM asset_sources
             WHERE asset_id = ?1 AND kind = ?2 AND source_id = ?3
               AND (file_id IS NULL OR ?11 IS NULL OR file_id = ?11)
               AND (source_id <> '' OR (discussion_id IS ?4 AND cli_session IS ?9
                                        AND creator = ?7)))",
        params![
            asset_id,
            origin.kind.as_str(),
            origin.source_id,
            origin.discussion_id,
            origin.prompt,
            origin.recipe_json,
            creator,
            now,
            origin.cli_session,
            origin.made_at,
            origin.file_id
        ],
    )?;
    let made_to_tile = origin
        .recipe_json
        .as_deref()
        .and_then(|recipe| serde_json::from_str::<serde_json::Value>(recipe).ok())
        .is_some_and(|recipe| recipe["seamless"] == true);
    if made_to_tile {
        tiles(conn, asset_id)?;
    }
    Ok(())
}

/// A description already written is never replaced by an incoming one.
fn describe_if_empty(conn: &Connection, asset_id: &str, text: &str) -> Result<()> {
    conn.execute(
        "UPDATE assets SET description = ?2 WHERE id = ?1 AND description = ''",
        params![asset_id, clean_description(text)],
    )?;
    Ok(())
}

fn tiles(conn: &Connection, asset_id: &str) -> Result<()> {
    conn.execute("UPDATE assets SET seamless = 1 WHERE id = ?1", [asset_id])?;
    Ok(())
}

fn add_tags(conn: &Connection, asset_id: &str, tags: &[String]) -> Result<()> {
    for tag in clean_tags(tags) {
        conn.execute(
            "INSERT OR IGNORE INTO asset_tags (asset_id, tag)
             SELECT ?1, ?2 WHERE (SELECT COUNT(*) FROM asset_tags WHERE asset_id = ?1) < ?3",
            params![asset_id, tag, MAX_TAGS as i64],
        )?;
    }
    Ok(())
}

/// A row for content this space does not hold yet. Its bytes are already in place.
fn insert_row(
    conn: &Connection,
    new: &NewAsset,
    sha256: &str,
    media_type: &str,
    size: u64,
    now: &str,
) -> Result<String> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO assets
             (id, project_id, sha256, media_type, size, name, creator, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            id,
            new.project_id,
            sha256,
            media_type,
            size as i64,
            clean_name(&new.name),
            new.creator,
            now
        ],
    )?;
    Ok(id)
}

/// Put a received file in a space. The same content there already gains an origin and
/// the new tags; its name and its size on the limit do not change.
pub fn add(
    conn: &Connection,
    received: &Received,
    new: &NewAsset,
    now: DateTime<Utc>,
) -> Result<AssetAdded> {
    let tx = conn.unchecked_transaction()?;
    let added = add_in(&tx, received, new, now)?;
    tx.commit()?;
    Ok(added)
}

/// [`add`] inside the caller's transaction.
pub(super) fn add_in(
    tx: &Connection,
    received: &Received,
    new: &NewAsset,
    now: DateTime<Utc>,
) -> Result<AssetAdded> {
    let now = now.to_rfc3339();
    let project = new.project_id.as_deref();
    let known = find_id(tx, project, &received.sha256)?;
    if known.is_none() {
        check_room(tx, project, received.size, received.limits)?;
    }
    // Before the row: a crash in between leaves a file the sweep removes, never a row
    // without its bytes.
    received.place()?;
    let already_there = known.is_some();
    let id = match known {
        Some(id) => id,
        None => {
            let kind = media_type(received, new.declared_type.as_deref());
            // A generation is as old as its making, however late it is brought in.
            let made = new
                .origin
                .made_at
                .as_deref()
                .filter(|_| new.origin.kind == AssetSourceKind::MediaJob)
                .and_then(|made| DateTime::parse_from_rfc3339(made).ok())
                .map(|made| made.with_timezone(&Utc).to_rfc3339());
            let born = made.as_deref().unwrap_or(&now);
            insert_row(tx, new, &received.sha256, &kind, received.size, born)?
        }
    };
    add_source(tx, &id, &new.origin, &new.creator, &now)?;
    add_tags(tx, &id, &new.tags)?;
    let asset = get(tx, &id)?.ok_or_else(|| anyhow::anyhow!("the file was not kept"))?;
    Ok(AssetAdded {
        asset,
        already_there,
    })
}

/// Copy a file into another space: a row, no byte. The copy says it is one, and not
/// which discussion or prompt the original came from.
pub fn copy_to(
    conn: &Connection,
    id: &str,
    project: Option<&str>,
    creator: &str,
    limits: AssetLimits,
    now: DateTime<Utc>,
) -> Result<Option<AssetAdded>> {
    let Some(from) = get(conn, id)? else {
        return Ok(None);
    };
    if from.project_id.as_deref() == project {
        return Ok(Some(AssetAdded {
            asset: from,
            already_there: true,
        }));
    }
    let now = now.to_rfc3339();
    let tx = conn.unchecked_transaction()?;
    let known = find_id(&tx, project, &from.sha256)?;
    let already_there = known.is_some();
    let new = NewAsset {
        project_id: project.map(str::to_string),
        name: from.name.clone(),
        declared_type: None,
        tags: from.tags.clone(),
        creator: creator.to_string(),
        origin: Origin::new(AssetSourceKind::Copy, id),
    };
    let copied = match known {
        Some(id) => id,
        None => {
            check_room(&tx, project, from.size, limits)?;
            insert_row(&tx, &new, &from.sha256, &from.media_type, from.size, &now)?
        }
    };
    add_source(&tx, &copied, &new.origin, creator, &now)?;
    if from.seamless {
        tiles(&tx, &copied)?;
    }
    add_tags(&tx, &copied, &new.tags)?;
    describe_if_empty(&tx, &copied, &from.description)?;
    tx.commit()?;
    Ok(get(conn, &copied)?.map(|asset| AssetAdded {
        asset,
        already_there,
    }))
}

/// Every row, for a whole-Kronn archive.
pub fn all(conn: &Connection) -> Result<Vec<Asset>> {
    whole(conn, "SELECT * FROM assets ORDER BY created_at, id", &[])
}

fn whole(conn: &Connection, sql: &str, values: &[&str]) -> Result<Vec<Asset>> {
    let mut assets = conn
        .prepare(sql)?
        .query_map(params_from_iter(values), row_to_asset)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for asset in &mut assets {
        complete(conn, asset)?;
    }
    Ok(assets)
}

/// The files of projects an import is about to delete and insert again, taken out so
/// that they do not follow the deleted rows to General. [`put_back`] returns them.
pub fn set_aside(conn: &Connection, projects: &[String]) -> Result<Vec<(Asset, Vec<AssetExport>)>> {
    let mut aside = Vec::new();
    for project in projects {
        let found = whole(
            conn,
            "SELECT * FROM assets WHERE project_id = ?1",
            &[project],
        )?;
        for asset in found {
            let written = exports(conn, &asset.id)?;
            aside.push((asset, written));
        }
        conn.execute("DELETE FROM assets WHERE project_id = ?1", [project])?;
    }
    Ok(aside)
}

pub fn put_back(conn: &Connection, assets: &[(Asset, Vec<AssetExport>)]) -> Result<()> {
    for (asset, written) in assets {
        let id = put_whole(conn, asset, &asset.media_type)?;
        for export in written {
            note_export(conn, &id, export)?;
        }
    }
    Ok(())
}

/// Add an archive's library to this one, in one transaction. A file this library holds
/// keeps its name and gains the archive's origins and tags; nothing is removed.
pub fn restore(
    conn: &Connection,
    assets: &[Asset],
    files: &std::collections::HashMap<String, Received>,
) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    for asset in assets {
        let received = files
            .get(&asset.sha256)
            .ok_or_else(|| anyhow::anyhow!("no bytes for {}", asset.sha256))?;
        received.place()?;
        // The bytes decide here too: an archive is a file like another.
        let kind = media_type(received, Some(&asset.media_type));
        put_whole(&tx, asset, &kind)?;
    }
    tx.commit()?;
    Ok(assets.len())
}

/// A row with its dates, origins and tags. Without its project, it is in General.
fn put_whole(conn: &Connection, asset: &Asset, media_type: &str) -> Result<String> {
    let one = |sql: &str, id: &str| -> Result<bool> {
        Ok(conn.query_row(sql, [id], |_| Ok(())).optional()?.is_some())
    };
    let project = match asset.project_id.as_deref() {
        Some(id) if one("SELECT 1 FROM projects WHERE id = ?1", id)? => Some(id),
        _ => None,
    };
    let now = Utc::now().to_rfc3339();
    let date = |text: &str| match DateTime::parse_from_rfc3339(text) {
        Ok(_) => text.to_string(),
        Err(_) => now.clone(),
    };
    let id = match find_id(conn, project, &asset.sha256)? {
        Some(id) => id,
        None => {
            let free = uuid::Uuid::parse_str(&asset.id).is_ok()
                && !one("SELECT 1 FROM assets WHERE id = ?1", &asset.id)?;
            let id = if free {
                asset.id.clone()
            } else {
                uuid::Uuid::new_v4().to_string()
            };
            conn.execute(
                "INSERT INTO assets
                     (id, project_id, sha256, media_type, size, name, creator, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    id,
                    project,
                    asset.sha256,
                    media_type,
                    asset.size as i64,
                    clean_name(&asset.name),
                    asset.creator,
                    date(&asset.created_at),
                    date(&asset.updated_at)
                ],
            )?;
            id
        }
    };
    if asset.seamless {
        tiles(conn, &id)?;
    }
    describe_if_empty(conn, &id, &asset.description)?;
    for source in &asset.sources {
        let origin = Origin {
            kind: source.kind,
            source_id: source.source_id.clone().unwrap_or_default(),
            discussion_id: source.discussion_id.clone(),
            prompt: source.prompt.clone(),
            recipe_json: source.recipe_json.clone(),
            cli_session: source.cli_session,
            made_at: source.made_at.clone(),
            file_id: source.file_id.clone(),
        };
        add_source(
            conn,
            &id,
            &origin,
            &source.creator,
            &date(&source.created_at),
        )?;
    }
    add_tags(conn, &id, &asset.tags)?;
    Ok(id)
}

fn row_to_asset(row: &Row<'_>) -> rusqlite::Result<Asset> {
    Ok(Asset {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        name: row.get("name")?,
        description: row.get("description")?,
        media_type: row.get("media_type")?,
        size: row.get::<_, i64>("size")?.max(0) as u64,
        sha256: row.get("sha256")?,
        tags: Vec::new(),
        sources: Vec::new(),
        seamless: row.get("seamless")?,
        creator: row.get("creator")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn complete(conn: &Connection, asset: &mut Asset) -> Result<()> {
    asset.tags = conn
        .prepare_cached("SELECT tag FROM asset_tags WHERE asset_id = ?1 ORDER BY tag")?
        .query_map([&asset.id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut statement = conn.prepare_cached(
        "SELECT kind, source_id, discussion_id, prompt, recipe_json, creator, created_at,
                cli_session, made_at, file_id
         FROM asset_sources WHERE asset_id = ?1 ORDER BY id",
    )?;
    let sources = statement
        .query_map([&asset.id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                AssetSource {
                    kind: AssetSourceKind::Upload,
                    source_id: Some(row.get::<_, String>(1)?).filter(|id| !id.is_empty()),
                    discussion_id: row.get(2)?,
                    prompt: row.get(3)?,
                    recipe_json: row.get(4)?,
                    creator: row.get(5)?,
                    created_at: row.get(6)?,
                    cli_session: row.get(7)?,
                    made_at: row.get(8)?,
                    file_id: row.get(9)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    asset.sources = sources
        .into_iter()
        .filter_map(|(kind, source)| {
            Some(AssetSource {
                kind: AssetSourceKind::parse(&kind)?,
                ..source
            })
        })
        .collect();
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Asset>> {
    let found = conn
        .query_row("SELECT * FROM assets WHERE id = ?1", [id], row_to_asset)
        .optional()?;
    let Some(mut asset) = found else {
        return Ok(None);
    };
    complete(conn, &mut asset)?;
    Ok(Some(asset))
}

/// The origins of a file, named. Run on what [`redact`] left.
pub fn origins(conn: &Connection, asset: &Asset) -> Result<Vec<AssetOrigin>> {
    let name = |sql: &str, id: &dyn rusqlite::ToSql| -> Result<Option<String>> {
        Ok(conn.query_row(sql, [id], |row| row.get(0)).optional()?)
    };
    asset
        .sources
        .iter()
        .map(|source| {
            Ok(AssetOrigin {
                discussion_title: match &source.discussion_id {
                    Some(id) => name("SELECT title FROM discussions WHERE id = ?1", id)?,
                    None => None,
                },
                session_agent: match &source.cli_session {
                    Some(id) => name(
                        "SELECT agent_type FROM discussion_sessions WHERE id = ?1",
                        id,
                    )?,
                    None => None,
                },
                source: source.clone(),
            })
        })
        .collect()
}

/// Attachments that may hold this content and were never compared: `(id, disk_path)`.
pub fn to_compare(conn: &Connection, asset: &Asset) -> Result<Vec<(String, String)>> {
    let mut statement = conn.prepare(
        "SELECT id, disk_path FROM context_files
         WHERE original_size = ?1 AND sha256 IS NULL AND disk_path IS NOT NULL
         ORDER BY created_at DESC, id",
    )?;
    let files = statement
        .query_map([asset.size as i64], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(files)
}

pub fn note_hashes(conn: &Connection, hashes: &[(String, String)]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for (file, sha256) in hashes {
        tx.execute(
            "UPDATE context_files SET sha256 = ?2 WHERE id = ?1",
            [file, sha256],
        )?;
    }
    Ok(tx.commit()?)
}

/// The discussions that hold this content, the latest first.
pub fn discussions_with(conn: &Connection, sha256: &str) -> Result<Vec<AssetInDiscussion>> {
    let mut statement = conn.prepare(
        "SELECT d.id, d.title FROM context_files f JOIN discussions d ON d.id = f.discussion_id
         WHERE f.sha256 = ?1 GROUP BY d.id ORDER BY MAX(f.created_at) DESC, d.id",
    )?;
    let found = statement
        .query_map([sha256], |row| {
            Ok(AssetInDiscussion {
                discussion_id: row.get(0)?,
                title: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

pub fn other_spaces(conn: &Connection, asset: &Asset) -> Result<Vec<Option<String>>> {
    let mut statement = conn.prepare(
        "SELECT project_id FROM assets WHERE sha256 = ?1 AND id <> ?2 ORDER BY project_id",
    )?;
    let found = statement
        .query_map([&asset.sha256, &asset.id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// The same place written again updates its line and counts one more.
pub fn note_export(conn: &Connection, asset_id: &str, export: &AssetExport) -> Result<()> {
    conn.execute(
        "INSERT INTO asset_exports (asset_id, folder, path, media_type, size_bytes, width,
             height, creator, cli_session, exported_at, times)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (asset_id, folder, path) DO UPDATE SET
             media_type = excluded.media_type, size_bytes = excluded.size_bytes,
             width = excluded.width, height = excluded.height, creator = excluded.creator,
             cli_session = excluded.cli_session, exported_at = excluded.exported_at,
             times = times + excluded.times",
        params![
            asset_id,
            export.folder,
            export.path,
            export.media_type,
            i64::try_from(export.size)?,
            export.width,
            export.height,
            export.creator,
            export.cli_session,
            export.exported_at,
            export.times,
        ],
    )?;
    Ok(())
}

pub fn exports(conn: &Connection, asset_id: &str) -> Result<Vec<AssetExport>> {
    let projects: Vec<(String, String)> = conn
        .prepare("SELECT name, path FROM projects")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // A checkout may be inside its project; the closest one names it.
    let project_of = |folder: &str| {
        projects
            .iter()
            .filter(|(_, path)| !path.is_empty() && Path::new(folder).starts_with(path))
            .max_by_key(|(_, path)| path.len())
            .map(|(name, _)| name.clone())
    };
    let mut statement = conn.prepare(
        "SELECT folder, path, media_type, size_bytes, width, height, creator, cli_session,
                times, exported_at
         FROM asset_exports WHERE asset_id = ?1 ORDER BY exported_at DESC, folder, path",
    )?;
    let found = statement
        .query_map([asset_id], |row| {
            let folder: String = row.get(0)?;
            Ok(AssetExport {
                project_name: project_of(&folder),
                folder,
                path: row.get(1)?,
                media_type: row.get(2)?,
                size: row.get::<_, i64>(3)?.max(0) as u64,
                width: row.get(4)?,
                height: row.get(5)?,
                creator: row.get(6)?,
                cli_session: row.get(7)?,
                times: row.get(8)?,
                exported_at: row.get(9)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// A generated file that is only in its discussion.
pub struct OlderFile {
    pub file_id: String,
    pub project_id: Option<String>,
    pub disk_path: String,
    /// The generation has a file in the library that does not say which one it is: this
    /// one may be it, and only its content tells.
    pub maybe_of: Option<String>,
}

/// Whether the library holds this file of `job` without saying so. It says it from now on.
pub fn settle(conn: &Connection, job: &str, file: &str, sha256: &str) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE asset_sources SET file_id = ?2
         WHERE kind = 'media_job' AND source_id = ?1 AND file_id IS NULL
           AND asset_id IN (SELECT id FROM assets WHERE sha256 = ?3)",
        [job, file, sha256],
    )? > 0)
}

/// Oldest first. `space`: `None` for all, `Some(None)` for General. A generation someone
/// removed from the library is not offered again.
pub fn older(conn: &Connection, space: Option<Option<&str>>) -> Result<Vec<OlderFile>> {
    let mut statement = conn.prepare(
        "SELECT f.id, d.project_id, f.disk_path,
                (SELECT s.source_id FROM asset_sources s
                 WHERE s.kind = 'media_job' AND s.source_id = j.id AND s.file_id IS NULL LIMIT 1)
         FROM (SELECT id AS job, context_file_id AS file FROM media_jobs
               UNION SELECT job_id, context_file_id FROM media_job_outputs) made
         JOIN media_jobs j ON j.id = made.job
         JOIN context_files f ON f.id = made.file
         JOIN discussions d ON d.id = f.discussion_id
         WHERE j.status = 'completed' AND f.disk_path IS NOT NULL
           AND (?1 OR d.project_id IS ?2)
           AND f.library_removed = 0
           AND (j.library_error IS NOT NULL OR julianday(j.completed_at) < julianday(
               (SELECT applied_at FROM _migrations WHERE name = '354_assets')))
           AND NOT EXISTS (SELECT 1 FROM asset_sources s
               WHERE s.kind = 'media_job' AND s.source_id = j.id
                 AND s.file_id = f.id)
         GROUP BY f.id ORDER BY MIN(j.completed_at), f.id",
    )?;
    let files = statement
        .query_map(params![space.is_none(), space.flatten()], |row| {
            Ok(OlderFile {
                file_id: row.get(0)?,
                project_id: row.get(1)?,
                disk_path: row.get(2)?,
                maybe_of: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(files)
}

/// Keep of each origin what this reader may know.
pub fn redact(asset: &mut Asset, viewer: &Viewer) {
    let Viewer::Agent {
        projects,
        discussions,
    } = viewer
    else {
        return;
    };
    if asset
        .project_id
        .as_ref()
        .is_some_and(|project| projects.contains(project))
    {
        return;
    }
    for source in &mut asset.sources {
        let own = source
            .discussion_id
            .as_ref()
            .is_some_and(|discussion| discussions.contains(discussion));
        if !own {
            source.source_id = None;
            source.discussion_id = None;
            source.prompt = None;
            source.recipe_json = None;
            source.cli_session = None;
            source.file_id = None;
        }
    }
}

fn like(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// `(?, ?)`, or a list no value is in.
fn marks(count: usize) -> String {
    if count == 0 {
        "(NULL)".into()
    } else {
        format!("({})", vec!["?"; count].join(","))
    }
}

/// Newest first unless asked otherwise. A prompt the reader may not see is not searched either.
pub fn list(conn: &Connection, filter: &AssetFilter, viewer: &Viewer) -> Result<AssetPage> {
    let mut sql = String::from(" FROM assets a WHERE 1 = 1");
    let mut values: Vec<Value> = Vec::new();
    let text = |value: &str| Value::Text(value.to_string());
    if let Some(spaces) = &filter.spaces {
        let named: Vec<&String> = spaces.iter().flatten().collect();
        let general = spaces.iter().any(Option::is_none);
        sql.push_str(&format!(
            " AND (a.project_id IN {}{})",
            marks(named.len()),
            if general {
                " OR a.project_id IS NULL"
            } else {
                ""
            }
        ));
        values.extend(named.into_iter().map(|id| text(id)));
    }
    if let Some(kind) = filter.media_type.as_deref().filter(|kind| !kind.is_empty()) {
        if kind.contains('/') {
            sql.push_str(" AND a.media_type = ?");
            values.push(text(kind));
        } else {
            sql.push_str(" AND a.media_type LIKE ? ESCAPE '\\'");
            values.push(text(&like(&format!("{kind}/"))[1..]));
        }
    }
    if let Some(source) = filter.source {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM asset_sources s WHERE s.asset_id = a.id AND s.kind = ?)",
        );
        values.push(text(source.as_str()));
    }
    if let Some(tag) = filter.tag.as_deref().filter(|tag| !tag.trim().is_empty()) {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM asset_tags t WHERE t.asset_id = a.id AND t.tag = ?)",
        );
        values.push(text(&tag.trim().to_lowercase()));
    }
    if let Some(min) = filter.min_size {
        sql.push_str(" AND a.size >= ?");
        values.push(Value::Integer(i64::try_from(min).unwrap_or(i64::MAX)));
    }
    if let Some(max) = filter.max_size {
        sql.push_str(" AND a.size <= ?");
        values.push(Value::Integer(i64::try_from(max).unwrap_or(i64::MAX)));
    }
    for word in filter
        .query
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
    {
        let word = like(word);
        sql.push_str(
            " AND (a.name LIKE ? ESCAPE '\\' OR a.description LIKE ? ESCAPE '\\'
              OR EXISTS (SELECT 1 FROM asset_tags t
                  WHERE t.asset_id = a.id AND t.tag LIKE ? ESCAPE '\\')
              OR EXISTS (SELECT 1 FROM asset_sources s
                  WHERE s.asset_id = a.id AND s.prompt LIKE ? ESCAPE '\\'",
        );
        values.extend([text(&word), text(&word), text(&word), text(&word)]);
        if let Viewer::Agent {
            projects,
            discussions,
        } = viewer
        {
            sql.push_str(&format!(
                " AND (a.project_id IN {} OR s.discussion_id IN {})",
                marks(projects.len()),
                marks(discussions.len())
            ));
            values.extend(projects.iter().chain(discussions).map(|id| text(id)));
        }
        sql.push_str("))");
    }
    if let Some(days) = filter.since_days {
        sql.push_str(" AND julianday(a.created_at) >= julianday('now', ?)");
        values.push(Value::Text(format!("-{days} days")));
    }
    match filter.used {
        None => {}
        Some(AssetUse::Discussion) => sql.push_str(&format!(" AND {IN_DISCUSSION}")),
        Some(AssetUse::Exported) => sql.push_str(&format!(" AND {EXPORTED}")),
        Some(AssetUse::None) => {
            sql.push_str(&format!(" AND NOT {IN_DISCUSSION} AND NOT {EXPORTED}"));
        }
    }
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*){sql}"),
        params_from_iter(values.iter()),
        |row| row.get(0),
    )?;
    let total = total as usize;
    let limit = filter.limit.clamp(1, MAX_PAGE);
    let page = filter
        .page
        .map(|page| page.clamp(1, total.div_ceil(limit).max(1)));
    let by_cursor = page.is_none() && filter.sort == AssetSort::Newest;
    if by_cursor && let Some((at, id)) = filter.cursor.as_deref().and_then(|c| c.split_once('|')) {
        sql.push_str(" AND (a.created_at < ? OR (a.created_at = ? AND a.id > ?))");
        values.extend([text(at), text(at), text(id)]);
    }
    sql.push_str(match filter.sort {
        AssetSort::Newest => " ORDER BY a.created_at DESC, a.id",
        AssetSort::Oldest => " ORDER BY a.created_at, a.id",
        AssetSort::Name => " ORDER BY a.name COLLATE NOCASE, a.id",
        AssetSort::Largest => " ORDER BY a.size DESC, a.id",
        AssetSort::Smallest => " ORDER BY a.size, a.id",
    });
    sql.push_str(" LIMIT ? OFFSET ?");
    values.push(Value::Integer(limit as i64 + 1));
    values.push(Value::Integer(
        (page.unwrap_or(1).saturating_sub(1) * limit) as i64,
    ));
    let mut assets = conn
        .prepare(&format!("SELECT a.*{sql}"))?
        .query_map(params_from_iter(values), row_to_asset)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = assets.len() > limit;
    assets.truncate(limit);
    for asset in &mut assets {
        complete(conn, asset)?;
        redact(asset, viewer);
    }
    let next_cursor = assets
        .last()
        .filter(|_| more && by_cursor)
        .map(|last| format!("{}|{}", last.created_at, last.id));
    Ok(AssetPage {
        assets,
        next_cursor,
        total: total as u64,
        page: page.unwrap_or(1),
    })
}

/// The tags of a space, or of every one, the most used first.
pub fn tags(conn: &Connection, space: Option<Option<&str>>) -> Result<Vec<AssetTagCount>> {
    let mut statement = conn.prepare(
        "SELECT t.tag, COUNT(*) FROM asset_tags t JOIN assets a ON a.id = t.asset_id
         WHERE ?1 OR a.project_id IS ?2 GROUP BY t.tag ORDER BY COUNT(*) DESC, t.tag",
    )?;
    let found = statement
        .query_map(params![space.is_none(), space.flatten()], |row| {
            Ok(AssetTagCount {
                tag: row.get(0)?,
                files: row.get::<_, i64>(1)? as u64,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// What a person is told before deleting these files.
pub fn selection_facts(conn: &Connection, ids: &[String]) -> Result<AssetSelectionFacts> {
    let mut facts = conn.query_row(
        &format!(
            "SELECT COALESCE(SUM(a.size), 0), COALESCE(SUM({IN_DISCUSSION}), 0),
                 COALESCE(SUM({EXPORTED}), 0),
                 COALESCE(SUM(EXISTS (SELECT 1 FROM assets o
                     WHERE o.sha256 = a.sha256 AND o.id NOT IN {marks})), 0)
             FROM assets a WHERE a.id IN {marks}",
            marks = marks(ids.len())
        ),
        params_from_iter(ids.iter().chain(ids)),
        |row| {
            let number = |index| row.get::<_, i64>(index).map(|value| value as u64);
            Ok(AssetSelectionFacts {
                ids: Vec::new(),
                bytes: number(0)?,
                in_discussions: number(1)?,
                exported: number(2)?,
                other_spaces: number(3)?,
            })
        },
    )?;
    let mut held = conn.prepare("SELECT 1 FROM assets WHERE id = ?1")?;
    for id in ids {
        if held.exists([id])? {
            facts.ids.push(id.clone());
        }
    }
    Ok(facts)
}

/// Each file apart: one that cannot be deleted does not keep the others.
pub fn delete_all(conn: &Connection, root: &Path, ids: &[String]) -> AssetsDeleted {
    let mut done = AssetsDeleted::default();
    for id in ids {
        match delete(conn, root, id) {
            Ok(true) => done.deleted.push(id.clone()),
            Ok(false) => done.gone.push(id.clone()),
            Err(error) => {
                let name = get(conn, id).ok().flatten().map(|asset| asset.name);
                done.failed.push(AssetNotDeleted {
                    id: id.clone(),
                    name: name.unwrap_or_else(|| id.clone()),
                    reason: error.to_string(),
                });
            }
        }
    }
    done
}

/// Change what is given: the name, the description, the whole list of tags.
pub fn update(
    conn: &Connection,
    id: &str,
    name: Option<&str>,
    description: Option<&str>,
    tags: Option<&[String]>,
    now: DateTime<Utc>,
) -> Result<Option<Asset>> {
    let tx = conn.unchecked_transaction()?;
    let changed = tx.execute(
        "UPDATE assets SET name = COALESCE(?2, name),
             description = COALESCE(?4, description), updated_at = ?3 WHERE id = ?1",
        params![
            id,
            name.map(clean_name),
            now.to_rfc3339(),
            description.map(clean_description)
        ],
    )?;
    if changed > 0 {
        if let Some(tags) = tags {
            tx.execute("DELETE FROM asset_tags WHERE asset_id = ?1", [id])?;
            add_tags(&tx, id, tags)?;
        }
    }
    tx.commit()?;
    get(conn, id)
}

fn is_named(conn: &Connection, sha256: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM assets WHERE sha256 = ?1
             UNION ALL SELECT 1 FROM live_page_revision_files WHERE sha256 = ?1 LIMIT 1",
            [sha256],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Remove the bytes neither a space nor an Artifact names any more.
pub(crate) fn drop_unnamed(conn: &Connection, root: &Path, sha256: &str) -> Result<bool> {
    if is_named(conn, sha256)? {
        return Ok(false);
    }
    Ok(std::fs::remove_file(asset_store::path_of(root, sha256)?).is_ok())
}

pub fn delete(conn: &Connection, root: &Path, id: &str) -> Result<bool> {
    let sha256: Option<String> = conn
        .query_row("SELECT sha256 FROM assets WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    let Some(sha256) = sha256 else {
        return Ok(false);
    };
    conn.execute(
        "UPDATE context_files SET library_removed = 1 WHERE id IN
             (SELECT file_id FROM asset_sources WHERE asset_id = ?1)",
        [id],
    )?;
    conn.execute("DELETE FROM assets WHERE id = ?1", [id])?;
    drop_unnamed(conn, root, &sha256)?;
    Ok(true)
}

/// Remove, among old files, those no row names (a crash between a file and its row).
pub fn sweep(conn: &Connection, root: &Path, old: &[String]) -> Result<usize> {
    let mut removed = 0;
    for sha256 in old {
        removed += usize::from(drop_unnamed(conn, root, sha256)?);
    }
    Ok(removed)
}

/// Where the result of a generation is, `None` while nothing was tried.
pub fn place_of_job(conn: &Connection, job_id: &str) -> Result<Option<LibraryPlace>> {
    let id: Option<String> = conn
        .query_row(
            "SELECT asset_id FROM asset_sources WHERE kind = 'media_job' AND source_id = ?1
             ORDER BY id LIMIT 1",
            [job_id],
            |row| row.get(0),
        )
        .optional()?;
    if id.is_some() {
        return Ok(Some(LibraryPlace { id, error: None }));
    }
    let error: Option<String> = conn
        .query_row(
            "SELECT library_error FROM media_jobs WHERE id = ?1",
            [job_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(error.map(|error| LibraryPlace {
        id: None,
        error: Some(error),
    }))
}

pub fn note_job_error(conn: &Connection, job_id: &str, error: &str) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET library_error = ?2 WHERE id = ?1",
        params![job_id, error],
    )?;
    Ok(())
}

pub fn project_of_discussion(conn: &Connection, discussion_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT project_id FROM discussions WHERE id = ?1",
            [discussion_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub fn project_of_file(conn: &Connection, file_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT d.project_id FROM context_files f JOIN discussions d ON d.id = f.discussion_id
             WHERE f.id = ?1",
            [file_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// A discussion's file, ready to be copied into the library.
pub struct DiscussionFile {
    pub name: String,
    pub disk_path: String,
    pub origin: Origin,
}

/// `None` when there is no such file, or none with bytes on disk. A generated one says
/// what it was asked with, a frame which clip it was taken from.
pub fn discussion_file(conn: &Connection, file_id: &str) -> Result<Option<DiscussionFile>> {
    let found = conn
        .query_row(
            "SELECT f.filename, f.disk_path, f.discussion_id, f.extracted_from_asset_id,
                    j.id, j.prompt, j.recipe_json, j.launch_cli_session_id,
                    COALESCE(j.completed_at, f.created_at)
             FROM context_files f LEFT JOIN media_jobs j ON j.id = COALESCE(
                 (SELECT id FROM media_jobs WHERE context_file_id = f.id LIMIT 1),
                 (SELECT job_id FROM media_job_outputs WHERE context_file_id = f.id LIMIT 1))
             WHERE f.id = ?1 AND f.disk_path IS NOT NULL",
            [file_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .optional()?;
    Ok(found.map(
        |(name, disk_path, discussion_id, clip, job, prompt, recipe_json, cli_session, made_at)| {
            let (kind, source_id) = match (job, clip) {
                (Some(job), _) => (AssetSourceKind::MediaJob, job),
                (None, Some(clip)) => (AssetSourceKind::Extraction, clip),
                (None, None) => (AssetSourceKind::DiscussionFile, file_id.to_string()),
            };
            DiscussionFile {
                name,
                disk_path,
                origin: Origin {
                    kind,
                    source_id,
                    discussion_id,
                    prompt,
                    recipe_json,
                    cli_session,
                    made_at,
                    file_id: Some(file_id.to_string()),
                },
            }
        },
    ))
}

pub fn usage(conn: &Connection, project: Option<&str>, limits: AssetLimits) -> Result<AssetUsage> {
    let (files, bytes) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM assets WHERE project_id IS ?1",
        params![project],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    )?;
    Ok(AssetUsage {
        project_id: project.map(str::to_string),
        files: files.max(0) as u64,
        bytes: bytes.max(0) as u64,
        limits,
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "assets_test.rs"]
mod assets_test;
