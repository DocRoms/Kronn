//! Artifacts as a whole-Kronn archive carries them (KT-2202, #1495): every revision, its
//! files, the datasets with their points, the shared save. What only one Kronn knows stays
//! there: the log of publications, and the actions a person approved.

use std::collections::HashSet;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::live_pages;
use crate::core::db_time::parse_dt;
use crate::models::{AssetLimits, LivePage, LivePageDatasetKind, LivePageRevision};

#[derive(Serialize, Deserialize)]
pub struct ArchivedPage {
    pub page: LivePage,
    #[serde(default)]
    pub embed_origins: Vec<String>,
    /// Its own limit of revisions (KT-2772).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revisions_kept: Option<u32>,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Oldest first.
    pub revisions: Vec<ArchivedRevision>,
    #[serde(default)]
    pub datasets: Vec<ArchivedDataset>,
    #[serde(default)]
    pub state: Option<ArchivedState>,
    #[serde(default)]
    pub discussions: Vec<ArchivedLink>,
}

#[derive(Serialize, Deserialize)]
pub struct ArchivedRevision {
    /// Without its HTML, which is an entry of its own.
    #[serde(flatten)]
    pub revision: LivePageRevision,
    pub html_sha256: String,
    pub html_bytes: u64,
    /// Files left out: their bytes were missing or damaged on the disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_files: Vec<String>,
}

/// JSON values are kept as their stored text.
#[derive(Serialize, Deserialize)]
pub struct ArchivedDataset {
    pub id: String,
    pub name: String,
    pub kind: LivePageDatasetKind,
    pub current_json: Option<String>,
    pub schema_json: Option<String>,
    pub max_points: u32,
    pub max_age_days: Option<u32>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub points: Vec<ArchivedPoint>,
}

#[derive(Serialize, Deserialize)]
pub struct ArchivedPoint {
    pub id: String,
    pub observed_at: DateTime<Utc>,
    pub payload_json: String,
    pub dedupe_key: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
pub struct ArchivedState {
    pub value_json: String,
    pub saved_at: DateTime<Utc>,
}

#[derive(Serialize, Deserialize)]
pub struct ArchivedLink {
    pub discussion_id: String,
    pub relation: String,
    pub created_at: DateTime<Utc>,
    pub source_message_id: Option<String>,
}

pub fn ids(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare("SELECT id FROM live_pages ORDER BY created_at, id")?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// What the HTML of every revision weighs.
pub fn html_bytes(conn: &Connection) -> Result<u64> {
    let sum = "SELECT COALESCE(SUM(octet_length(html)), 0) FROM live_page_revisions";
    let bytes: i64 = conn.query_row(sum, [], |row| row.get(0))?;
    Ok(bytes.max(0) as u64)
}

pub fn html(conn: &Connection, revision_id: &str) -> Result<String> {
    Ok(conn.query_row(
        "SELECT html FROM live_page_revisions WHERE id = ?1",
        [revision_id],
        |row| row.get(0),
    )?)
}

/// One page, the HTML of its revisions left to [`html`].
pub fn read(conn: &Connection, page_id: &str) -> Result<ArchivedPage> {
    let page = live_pages::get_live_page_summary(conn, page_id)?.context("Artifact not found")?;
    let mut revisions = conn
        .prepare(
            "SELECT id, revision, created_by_agent, created_at, media, octet_length(html)
               FROM live_page_revisions WHERE page_id = ?1 ORDER BY revision",
        )?
        .query_map([page_id], |row| {
            Ok(ArchivedRevision {
                revision: LivePageRevision {
                    id: row.get(0)?,
                    page_id: page_id.to_string(),
                    revision: row.get::<_, i64>(1)?.max(0) as u64,
                    html: String::new(),
                    created_by_agent: row.get(2)?,
                    created_at: parse_dt(row.get(3)?),
                    files: Vec::new(),
                    media: row.get(4)?,
                },
                html_sha256: String::new(),
                html_bytes: row.get::<_, i64>(5)?.max(0) as u64,
                missing_files: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for revision in &mut revisions {
        revision.revision.files = super::page_files::list(conn, &revision.revision.id)?;
    }
    let mut datasets = conn
        .prepare(
            "SELECT id, name, kind, current_json, schema_json, max_points, max_age_days, updated_at
               FROM live_page_datasets WHERE page_id = ?1 ORDER BY name",
        )?
        .query_map([page_id], |row| {
            let kind: String = row.get(2)?;
            let kind = serde_json::from_value(serde_json::Value::String(kind)).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            Ok(ArchivedDataset {
                id: row.get(0)?,
                name: row.get(1)?,
                kind,
                current_json: row.get(3)?,
                schema_json: row.get(4)?,
                max_points: row.get(5)?,
                max_age_days: row.get(6)?,
                updated_at: parse_dt(row.get(7)?),
                points: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut points = conn.prepare(
        "SELECT id, observed_at, payload_json, dedupe_key, created_at
           FROM live_page_dataset_points WHERE dataset_id = ?1 ORDER BY observed_at, id",
    )?;
    for dataset in &mut datasets {
        dataset.points = points
            .query_map([&dataset.id], |row| {
                Ok(ArchivedPoint {
                    id: row.get(0)?,
                    observed_at: parse_dt(row.get(1)?),
                    payload_json: row.get(2)?,
                    dedupe_key: row.get(3)?,
                    created_at: parse_dt(row.get(4)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    let state = conn
        .query_row(
            "SELECT value_json, saved_at FROM live_page_state WHERE page_id = ?1",
            [page_id],
            |row| {
                Ok(ArchivedState {
                    value_json: row.get(0)?,
                    saved_at: parse_dt(row.get(1)?),
                })
            },
        )
        .optional()?;
    let discussions = conn
        .prepare(
            "SELECT discussion_id, relation, created_at, source_message_id
               FROM live_page_discussion_links WHERE page_id = ?1 ORDER BY created_at",
        )?
        .query_map([page_id], |row| {
            Ok(ArchivedLink {
                discussion_id: row.get(0)?,
                relation: row.get(1)?,
                created_at: parse_dt(row.get(2)?),
                source_message_id: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let (origins, revisions_kept): (String, Option<u32>) = conn.query_row(
        "SELECT declared_embed_origins, revisions_kept FROM live_pages WHERE id = ?1",
        [page_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(ArchivedPage {
        revisions_kept,
        aliases: live_pages::list_live_page_slug_aliases(conn, page_id)?,
        embed_origins: serde_json::from_str(&origins).unwrap_or_default(),
        page,
        revisions,
        datasets,
        state,
        discussions,
    })
}

/// The ids of a whole archive: each is given once, whatever page it is in.
#[derive(Default)]
pub struct Ids {
    revisions: HashSet<String>,
    datasets: HashSet<String>,
    points: HashSet<String>,
}

/// Why this page cannot be one, before anything is written.
pub fn check(page: &ArchivedPage, all: &mut Ids) -> Result<()> {
    use anyhow::ensure;
    ensure!(
        uuid::Uuid::parse_str(&page.page.id).is_ok(),
        "its id is not one"
    );
    let (mut ids, mut numbers) = (HashSet::new(), HashSet::new());
    for archived in &page.revisions {
        let revision = &archived.revision;
        ensure!(
            revision.page_id == page.page.id
                && revision.revision > 0
                && i64::try_from(revision.revision).is_ok()
                && ids.insert(&revision.id)
                && all.revisions.insert(revision.id.clone())
                && numbers.insert(revision.revision),
            "its revision {} is given twice or is not its own",
            revision.revision
        );
        super::page_files::check_names(&revision.files)?;
    }
    ensure!(
        ids.contains(&page.page.current_revision_id),
        "its current revision is missing"
    );
    let json = |text: &str| serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok();
    let mut names = HashSet::new();
    for dataset in &page.datasets {
        live_pages::validate_dataset_name(&dataset.name)?;
        let mut keys = HashSet::new();
        ensure!(
            dataset.max_points > 0
                && dataset.max_age_days != Some(0)
                && names.insert(&dataset.name)
                && all.datasets.insert(dataset.id.clone())
                && dataset.current_json.as_deref().is_none_or(json)
                && dataset.schema_json.as_deref().is_none_or(json)
                && dataset.points.iter().all(|point| {
                    json(&point.payload_json)
                        && all.points.insert(point.id.clone())
                        && point.dedupe_key.as_ref().is_none_or(|key| keys.insert(key))
                }),
            "its dataset {} is not valid",
            dataset.name
        );
    }
    let mut rooms = HashSet::new();
    ensure!(
        page.discussions
            .iter()
            .all(|link| rooms.insert(&link.discussion_id)),
        "it is linked twice to one discussion"
    );
    if let Some(state) = &page.state {
        ensure!(
            state.value_json.len() as u64
                <= u64::from(AssetLimits::MAX_PAGE_STATE_MB) * AssetLimits::MB
                && json(&state.value_json),
            "its shared save is not valid"
        );
    }
    Ok(())
}

pub enum Added {
    /// Under this slug: another page may hold its own.
    As(String),
    /// A page of this id is here: it stays as it is.
    AlreadyHere,
}

fn exists(conn: &Connection, sql: &str, id: &str) -> Result<bool> {
    Ok(conn.prepare_cached(sql)?.exists([id])?)
}

pub fn is_here(conn: &Connection, id: &str) -> Result<bool> {
    exists(conn, "SELECT 1 FROM live_pages WHERE id = ?1", id)
}

fn free_slug(conn: &Connection, wanted: &str) -> Result<String> {
    let mut slug = wanted.to_string();
    for number in 2.. {
        if !live_pages::slug_is_taken(conn, &slug)? {
            break;
        }
        slug = format!("{wanted}-{number}");
    }
    Ok(slug)
}

/// Adds a page [`check`] accepted, whose files are in the store. `html` gives the text of a
/// revision. Without its project, it belongs to none.
pub fn add(
    tx: &Connection,
    archived: &ArchivedPage,
    slug: &str,
    html: &mut dyn FnMut(&ArchivedRevision) -> Result<String>,
) -> Result<Added> {
    let page = &archived.page;
    if is_here(tx, &page.id)? {
        return Ok(Added::AlreadyHere);
    }
    let project = match &page.project_id {
        Some(id) if exists(tx, "SELECT 1 FROM projects WHERE id = ?1", id)? => Some(id),
        _ => None,
    };
    let slug = free_slug(tx, slug)?;
    tx.execute(
        "INSERT INTO live_pages (id, project_id, title, slug, current_revision_id, data_revision,
             created_at, updated_at, last_published_at, pinned, archived, declared_embed_origins,
             revisions_kept)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            page.id,
            project,
            page.title,
            slug,
            page.current_revision_id,
            i64::try_from(page.data_revision)?,
            page.created_at.to_rfc3339(),
            page.updated_at.to_rfc3339(),
            page.last_published_at.map(|at| at.to_rfc3339()),
            page.pinned,
            page.archived,
            serde_json::to_string(&crate::core::embed_origins::normalize_declared(
                &archived.embed_origins
            ))?,
            archived.revisions_kept,
        ],
    )?;
    let mut current = String::new();
    for archived in &archived.revisions {
        let (revision, text) = (&archived.revision, html(archived)?);
        tx.execute(
            "INSERT INTO live_page_revisions
                 (id, page_id, revision, html, created_by_agent, created_at, media)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                revision.id,
                page.id,
                revision.revision as i64,
                text,
                revision.created_by_agent,
                revision.created_at.to_rfc3339(),
                revision.media
            ],
        )?;
        super::page_files::name_all(tx, &revision.id, &revision.files)?;
        if revision.id == page.current_revision_id {
            current = text;
        }
    }
    for dataset in &archived.datasets {
        tx.execute(
            "INSERT INTO live_page_datasets (id, page_id, name, kind, current_json, schema_json,
                 max_points, max_age_days, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                dataset.id,
                page.id,
                dataset.name,
                dataset.kind.as_str(),
                dataset.current_json,
                dataset.schema_json,
                dataset.max_points,
                dataset.max_age_days,
                dataset.updated_at.to_rfc3339()
            ],
        )?;
        let mut insert = tx.prepare_cached(
            "INSERT INTO live_page_dataset_points
                 (id, dataset_id, observed_at, payload_json, dedupe_key, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for point in &dataset.points {
            insert.execute(params![
                point.id,
                dataset.id,
                point.observed_at.to_rfc3339(),
                point.payload_json,
                point.dedupe_key,
                point.created_at.to_rfc3339()
            ])?;
        }
    }
    if let Some(state) = &archived.state {
        tx.execute(
            "INSERT INTO live_page_state (page_id, value_json, saved_at) VALUES (?1, ?2, ?3)",
            params![page.id, state.value_json, state.saved_at.to_rfc3339()],
        )?;
    }
    // A tab left open on the Artifact before it was deleted does not write over this one.
    tx.execute(
        "UPDATE live_pages SET state_version = ?2 WHERE id = ?1",
        params![page.id, uuid::Uuid::new_v4().to_string()],
    )?;
    for alias in &archived.aliases {
        if !live_pages::slug_is_taken(tx, alias)? {
            tx.execute(
                "INSERT INTO live_page_slug_aliases (slug, page_id, created_at)
                 VALUES (?1, ?2, ?3)",
                params![alias, page.id, page.created_at.to_rfc3339()],
            )?;
        }
    }
    for link in &archived.discussions {
        tx.execute(
            "INSERT INTO live_page_discussion_links
                 (page_id, discussion_id, relation, created_at, source_message_id)
             SELECT ?1, id, ?3, ?4, (SELECT id FROM messages WHERE id = ?5)
               FROM discussions WHERE id = ?2",
            params![
                page.id,
                link.discussion_id,
                if link.relation == "created_from" {
                    "created_from"
                } else {
                    "attached"
                },
                link.created_at.to_rfc3339(),
                link.source_message_id
            ],
        )?;
    }
    tx.execute(
        "INSERT OR IGNORE INTO live_pages_capability (singleton, activated_at) VALUES (1, ?1)",
        [Utc::now().to_rfc3339()],
    )?;
    live_pages::ingest_page_actions(tx, &page.id, &page.current_revision_id, &current)?;
    Ok(Added::As(slug))
}

/// What the pages here are tied to, before an import deletes projects, discussions and
/// workflows and inserts them again: [`tie_again`] gives back what came back.
pub fn remember_ties(tx: &Connection) -> Result<()> {
    Ok(tx.execute_batch(
        "CREATE TEMP TABLE page_projects AS
             SELECT id, project_id FROM live_pages WHERE project_id IS NOT NULL;
         CREATE TEMP TABLE action_projects AS
             SELECT id, project_id FROM live_page_actions WHERE project_id IS NOT NULL;
         CREATE TEMP TABLE launch_ties AS
             SELECT id, project_id, result_discussion_id FROM live_page_action_launches
              WHERE project_id IS NOT NULL OR result_discussion_id IS NOT NULL;
         CREATE TEMP TABLE page_links AS SELECT * FROM live_page_discussion_links;
         CREATE TEMP TABLE page_sources AS
             SELECT id, workflow_id FROM live_page_publications WHERE workflow_id IS NOT NULL;
         CREATE INDEX temp.page_sources_id ON page_sources(id);",
    )?)
}

pub fn tie_again(tx: &Connection) -> Result<()> {
    Ok(tx.execute_batch(
        "UPDATE live_pages SET project_id = kept.project_id FROM temp.page_projects kept
          WHERE kept.id = live_pages.id AND live_pages.project_id IS NULL
            AND kept.project_id IN (SELECT id FROM projects);
         UPDATE live_page_actions SET project_id = kept.project_id FROM temp.action_projects kept
          WHERE kept.id = live_page_actions.id AND live_page_actions.project_id IS NULL
            AND kept.project_id IN (SELECT id FROM projects);
         UPDATE live_page_action_launches SET
                project_id = (SELECT id FROM projects WHERE id = kept.project_id),
                result_discussion_id =
                    (SELECT id FROM discussions WHERE id = kept.result_discussion_id)
           FROM temp.launch_ties kept WHERE kept.id = live_page_action_launches.id;
         INSERT OR IGNORE INTO live_page_discussion_links
                (page_id, discussion_id, relation, created_at, source_message_id)
             SELECT page_id, discussion_id, relation, created_at,
                    (SELECT id FROM messages WHERE id = source_message_id)
               FROM temp.page_links WHERE discussion_id IN (SELECT id FROM discussions);
         UPDATE live_page_publications SET workflow_id = kept.workflow_id
           FROM temp.page_sources kept
          WHERE kept.id = live_page_publications.id AND live_page_publications.workflow_id IS NULL
            AND kept.workflow_id IN (SELECT id FROM workflows);
         DROP TABLE temp.page_projects;
         DROP TABLE temp.action_projects;
         DROP TABLE temp.launch_ties;
         DROP TABLE temp.page_links;
         DROP TABLE temp.page_sources;",
    )?)
}
