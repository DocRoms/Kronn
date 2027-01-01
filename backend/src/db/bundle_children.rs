//! KT-2313 (#953) — the copies an import made beside its Artifact or its workflow. An update
//! from the same export replaces them in place, and says which ones the export dropped.
use super::resource_identities::{copy_is_live, CopyKind};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The lists of an export, of an Artifact or of a workflow, and what they hold.
const LISTS: [(&str, CopyKind); 6] = [
    ("referenced_artifacts", CopyKind::Page),
    ("referenced_pages", CopyKind::Page),
    ("referenced_workflows", CopyKind::Workflow),
    ("referenced_quick_prompts", CopyKind::QuickPrompt),
    ("referenced_quick_apis", CopyKind::QuickApi),
    ("referenced_quick_execs", CopyKind::QuickExec),
];

/// What an export carries beside its root.
pub fn carried(bundle: &Value) -> impl Iterator<Item = (CopyKind, &Value)> {
    LISTS.iter().flat_map(move |(list, kind)| {
        let items = bundle[*list].as_array().into_iter().flatten();
        items.map(move |item| (*kind, item))
    })
}

/// The copy an update rewrites for a resource of the export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub name: String,
    /// An import made it, for this root.
    pub created: bool,
    /// Changed in Kronn since.
    pub changed_here: bool,
    /// What it is made of now.
    pub now: String,
}

pub type Targets = BTreeMap<(CopyKind, String), Target>;

struct Row {
    kind: CopyKind,
    source: String,
    target: String,
    created: bool,
    fingerprint: String,
}

fn rows(conn: &Connection, root_id: &str) -> Result<Vec<Row>> {
    let mut statement = conn.prepare(
        "SELECT kind, source_id, target_id, created = 1, fingerprint FROM bundle_children
          WHERE root_id = ?1 ORDER BY kind, source_id",
    )?;
    let rows = statement.query_map([root_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        ))
    })?;
    let mut known = Vec::new();
    for row in rows {
        let (kind, source, target, created, fingerprint) = row?;
        if let Some(kind) = CopyKind::ALL.into_iter().find(|k| key(*k) == kind) {
            known.push(Row {
                kind,
                source,
                target,
                created,
                fingerprint,
            });
        }
    }
    Ok(known)
}

fn key(kind: CopyKind) -> &'static str {
    match kind {
        CopyKind::Page => "artifact",
        CopyKind::Workflow => "workflow",
        CopyKind::QuickPrompt => "quick_prompt",
        CopyKind::QuickApi => "quick_api",
        CopyKind::QuickExec => "quick_exec",
    }
}

/// The name of a copy and what it is made of now, `None` once it is gone.
fn state(conn: &Connection, kind: CopyKind, id: &str) -> Result<Option<(String, String)>> {
    use super::repository_bundles::{resource_hash, target_fingerprint};
    use crate::models::ProjectRepositoryResourceKind as Resource;
    let quick = |value: Option<Value>| -> Result<Option<(String, String)>> {
        value
            .map(|value| {
                let name = value["name"].as_str().unwrap_or_default().to_owned();
                Ok((name, resource_hash(&value)?))
            })
            .transpose()
    };
    let named = |table: &str, column: &str, kind| -> Result<Option<(String, String)>> {
        let name = conn
            .query_row(
                &format!("SELECT {column} FROM {table} WHERE id = ?1"),
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        Ok(name.zip(target_fingerprint(conn, kind, id)?))
    };
    match kind {
        CopyKind::Page => named("live_pages", "title", Resource::Artifact),
        CopyKind::Workflow => named("workflows", "name", Resource::Workflow),
        CopyKind::QuickPrompt => {
            let found = super::quick_prompts::get_quick_prompt(conn, id)?;
            quick(found.map(serde_json::to_value).transpose()?)
        }
        CopyKind::QuickApi => {
            let found = super::quick_apis::get_quick_api(conn, id)?;
            quick(found.map(serde_json::to_value).transpose()?)
        }
        CopyKind::QuickExec => {
            let found = super::quick_execs::get_quick_exec(conn, id)?;
            quick(found.map(serde_json::to_value).transpose()?)
        }
    }
}

/// For each resource of `bundle` that has one, the copy an update of `root_id` rewrites: the one
/// its import made, or its own that its export carried. One it only shares has no row, and is
/// never rewritten through it.
pub fn targets(
    conn: &Connection,
    root_id: &str,
    bundle: &Value,
    project_id: Option<&str>,
) -> Result<Targets> {
    let known = rows(conn, root_id)?;
    let mut targets = Targets::new();
    for (kind, item) in carried(bundle) {
        let Some(source) = item["id"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(row) = known.iter().find(|r| r.kind == kind && r.source == source) else {
            continue;
        };
        let id = row.target.as_str();
        if !copy_is_live(conn, kind, id, project_id)? {
            continue;
        }
        if let Some((name, now)) = state(conn, kind, id)? {
            let target = Target {
                id: id.to_owned(),
                name,
                created: row.created,
                changed_here: row.fingerprint != now,
                now,
            };
            targets.insert((kind, source.to_owned()), target);
        }
    }
    Ok(targets)
}

/// The copies an import made for `root_id` that `bundle` no longer holds.
pub fn dropped(
    conn: &Connection,
    root_id: &str,
    bundle: &Value,
    project_id: Option<&str>,
) -> Result<Vec<(CopyKind, Target)>> {
    let left_out = left_out(bundle);
    let mut gone = Vec::new();
    for row in rows(conn, root_id)?.into_iter().filter(|row| row.created) {
        let held = carried(bundle)
            .any(|(kind, item)| kind == row.kind && item["id"].as_str() == Some(&row.source));
        // Left out of this file by a choice, and still used by the root.
        let held = held || left_out.contains(&row.source) || left_out.contains(&row.target);
        if held || !copy_is_live(conn, row.kind, &row.target, project_id)? {
            continue;
        }
        if let Some((name, now)) = state(conn, row.kind, &row.target)? {
            let target = Target {
                changed_here: row.fingerprint != now,
                id: row.target,
                name,
                created: true,
                now,
            };
            gone.push((row.kind, target));
        }
    }
    Ok(gone)
}

/// What each of `held` is made of, in the snapshot its export is read from.
pub type AsRead = Vec<(CopyKind, String, String)>;

pub fn as_read(conn: &Connection, held: &[(CopyKind, String)]) -> Result<AsRead> {
    let mut read = AsRead::new();
    for (kind, id) in held {
        if let Some((_, now)) = state(conn, *kind, id)? {
            read.push((*kind, id.clone(), now));
        }
    }
    Ok(read)
}

/// What the person left out of this file, which the root still uses.
fn left_out(bundle: &Value) -> BTreeSet<String> {
    let cited = bundle["cited"].as_array().into_iter().flatten();
    cited
        .filter(|object| object["included"] == false)
        .filter_map(|object| object["id"].as_str().map(str::to_owned))
        .collect()
}

/// What an export made here carries beside its root.
pub struct Exported {
    /// The id it leaves with, the local one, and what it was when it was read.
    held: Vec<(CopyKind, String, String, String)>,
    /// What the person left out of this file, which the root still uses.
    left_out: BTreeSet<String>,
}

pub fn exported(bundle: &Value, first: &BTreeMap<String, String>, read: &AsRead) -> Exported {
    let held = carried(bundle).filter_map(|(kind, item)| {
        let id = item["id"].as_str()?;
        let (_, _, was) = read.iter().find(|(k, i, _)| *k == kind && i == id)?;
        let source = first.get(id).map_or(id, String::as_str);
        Some((kind, source.to_owned(), id.to_owned(), was.clone()))
    });
    Exported {
        held: held.collect(),
        left_out: left_out(bundle),
    }
}

/// Records an export of `root_id`: an update from it tells which of its copies changed since,
/// and those a person took out of it here are no longer its own.
pub fn record_export(conn: &Connection, root_id: &str, exported: &Exported) -> Result<()> {
    for row in rows(conn, root_id)? {
        let held = |(kind, source, ..): &(CopyKind, String, String, String)| {
            *kind == row.kind && *source == row.source
        };
        if !exported.held.iter().any(held) && !exported.left_out.contains(&row.target) {
            set_aside(conn, root_id, row.kind, &row.target)?;
        }
    }
    for (kind, source, target, was) in &exported.held {
        // Deleted since it was read: there is nothing to recognise.
        if state(conn, *kind, target)?.is_some() {
            write(conn, root_id, (*kind, source, target), false, was)?;
        }
    }
    Ok(())
}

/// The export of `root_id` no longer holds this copy, and a person was told.
pub fn set_aside(conn: &Connection, root_id: &str, kind: CopyKind, target: &str) -> Result<()> {
    conn.execute(
        "UPDATE bundle_children SET created = 2
          WHERE root_id = ?1 AND kind = ?2 AND target_id = ?3 AND created = 1",
        params![root_id, key(kind), target],
    )?;
    Ok(())
}

/// Records what is now the copy of `source` for `root_id`. One an import once made stays so.
pub fn record(
    conn: &Connection,
    root_id: &str,
    kind: CopyKind,
    source: &str,
    target: &str,
    created: bool,
) -> Result<()> {
    let Some((_, fingerprint)) = state(conn, kind, target)? else {
        anyhow::bail!("an imported copy is missing");
    };
    write(conn, root_id, (kind, source, target), created, &fingerprint)
}

fn write(
    conn: &Connection,
    root_id: &str,
    (kind, source, target): (CopyKind, &str, &str),
    created: bool,
    fingerprint: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO bundle_children (root_id, kind, source_id, target_id, created, fingerprint)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (root_id, kind, source_id) DO UPDATE SET
             created = excluded.created OR (created > 0 AND target_id = excluded.target_id),
             target_id = excluded.target_id, fingerprint = excluded.fingerprint",
        params![root_id, key(kind), source, target, created, fingerprint],
    )?;
    Ok(())
}
