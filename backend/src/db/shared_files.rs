//! KT-2523 — the files of the library an exported page shows: found where it is exported, and
//! where it arrives.
use std::collections::BTreeSet;

use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use super::assets::{self, NewAsset, Origin};
use crate::core::asset_store::{self, Received};
use crate::core::page_outside::{names_files, pages, shown, with_local_ids, SHARED};
use crate::models::{ArtifactBundleFile, AssetLimits, AssetSourceKind};

pub struct SharedFile {
    id: String,
    name: String,
    sha256: String,
    size: u64,
    /// The pages that show it and may read it, by their place in the export.
    pages: Vec<usize>,
}

/// What a page of this Kronn names of the library, as it is kept here.
fn named_here(conn: &Connection, page_id: &str) -> Result<BTreeSet<String>> {
    let Some((_, revision, _)) = super::live_pages::get_live_page_definition(conn, page_id)? else {
        return Ok(BTreeSet::new());
    };
    let mut files = revision.files;
    files.retain(|file| names_files(&file.path));
    let mut page = serde_json::Map::new();
    page.insert("html".into(), json!(revision.html));
    page.insert("files".into(), json!(super::page_files::exported(&files)?));
    Ok(shown(&page))
}

/// What the pages of `bundle`, under their ids of this Kronn, show of the library. A page
/// reads the files of its project and of General, its export too; what the caller wrote in
/// the export gives access to nothing the page kept here does not name.
pub fn wanted(conn: &Connection, bundle: &mut Value) -> Result<Vec<SharedFile>> {
    let mut found: Vec<SharedFile> = Vec::new();
    for (place, page) in pages(bundle).enumerate() {
        let asked = shown(page);
        if asked.is_empty() {
            continue;
        }
        let page_id = page.get("id").and_then(Value::as_str).unwrap_or_default();
        for id in asked.intersection(&named_here(conn, page_id)?) {
            if let Some(known) = found.iter_mut().find(|known| known.id == *id) {
                // Another page of the export, maybe of another project.
                let may_read: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM assets a JOIN live_pages p ON p.id = ?1
                      WHERE a.id = ?2 AND (a.project_id IS NULL OR a.project_id = p.project_id))",
                    [page_id, id.as_str()],
                    |row| row.get(0),
                )?;
                if may_read {
                    known.pages.push(place);
                }
                continue;
            }
            let file = conn
                .query_row(
                    "SELECT a.name, a.sha256, a.size FROM assets a JOIN live_pages p ON p.id = ?1
                      WHERE a.id = ?2 AND (a.project_id IS NULL OR a.project_id = p.project_id)",
                    [page_id, id.as_str()],
                    |row| {
                        Ok(SharedFile {
                            id: id.clone(),
                            name: row.get(0)?,
                            sha256: row.get(1)?,
                            size: row.get::<_, i64>(2)?.max(0) as u64,
                            pages: vec![place],
                        })
                    },
                )
                .optional()?;
            found.extend(file);
        }
    }
    Ok(found)
}

/// Puts the files in `bundle`, as long as they fit in `room`. One that is not there, or does
/// not fit, stays named: the README says it.
pub fn bring(bundle: &mut Value, files: &[SharedFile], room: usize) -> Result<()> {
    let Some(all) = bundle.as_object_mut() else {
        return Ok(());
    };
    // Never what the caller sent.
    all.remove(SHARED);
    if files.is_empty() {
        return Ok(());
    }
    let root = asset_store::root()?;
    let mut left = room as u64;
    let mut brought = Vec::new();
    for file in files.iter().filter(|file| file.size > 0) {
        if file.size > left {
            continue;
        }
        let Ok(bytes) = std::fs::read(asset_store::path_of(&root, &file.sha256)?) else {
            continue;
        };
        left -= file.size;
        brought.push(json!({
            "id": file.id, "name": file.name, "base64": BASE64.encode(bytes), "pages": file.pages,
        }));
    }
    all.insert(SHARED.into(), Value::Array(brought));
    Ok(())
}

/// The files `bundle` brings, in the library `project` reads: the same bytes already there are
/// that file, any other joins the project under the limits of this Kronn. An id of the export
/// gives access to nothing. Gives the ids of there, then of here.
pub fn arrive(
    tx: &Connection,
    bundle: &Value,
    project: Option<&str>,
    limits: AssetLimits,
) -> Result<Vec<(String, String)>> {
    // All are read before one is added.
    let files = brought(bundle)?;
    let mut ids = Vec::new();
    for Brought { id, name, bytes } in files {
        let sha256 = crate::core::repository_resources::sha256(&bytes);
        let known: Option<String> = tx
            .query_row(
                "SELECT id FROM assets
                  WHERE sha256 = ?1 AND (project_id IS NULL OR project_id = ?2)
                  ORDER BY id = ?3 DESC, project_id IS NULL LIMIT 1",
                params![sha256, project, id],
                |row| row.get(0),
            )
            .optional()?;
        let local = match known {
            Some(local) => local,
            None => {
                let received =
                    Received::from_reader(&asset_store::root()?, limits, &mut &bytes[..])?;
                let new = NewAsset {
                    project_id: project.map(str::to_owned),
                    name: name.clone(),
                    declared_type: None,
                    tags: Vec::new(),
                    creator: "import".into(),
                    origin: Origin::new(AssetSourceKind::Upload, ""),
                };
                assets::add_in(tx, &received, &new, chrono::Utc::now())?
                    .asset
                    .id
            }
        };
        ids.push((id, local));
    }
    Ok(ids)
}

struct Brought {
    id: String,
    name: String,
    bytes: Vec<u8>,
}

/// The files `bundle` brings that its pages show, each under one id.
fn brought(bundle: &Value) -> Result<Vec<Brought>> {
    let Some(files) = bundle[SHARED].as_array().filter(|files| !files.is_empty()) else {
        return Ok(Vec::new());
    };
    let named: BTreeSet<String> = pages(&mut bundle.clone())
        .flat_map(|page| shown(page))
        .collect();
    let mut seen = BTreeSet::new();
    let mut read = Vec::new();
    for file in files {
        let (Some(id), Some(name)) = (file["id"].as_str(), file["name"].as_str()) else {
            anyhow::bail!("A shared file of this export has no name");
        };
        anyhow::ensure!(
            seen.insert(id),
            "This export brings two shared files under the id '{id}'"
        );
        let bytes = BASE64
            .decode(file["base64"].as_str().unwrap_or_default())
            .with_context(|| format!("The shared file '{name}' is not valid base64"))?;
        anyhow::ensure!(!bytes.is_empty(), "The shared file '{name}' is empty");
        if named.contains(id) {
            read.push(Brought {
                id: id.to_owned(),
                name: name.to_owned(),
                bytes,
            });
        }
    }
    Ok(read)
}

/// What each file `bundle` brings holds, by its id of there.
pub fn contents(bundle: &Value) -> Result<Vec<(String, String)>> {
    let hash = |file: Brought| {
        let content = crate::core::repository_resources::sha256(&file.bytes);
        (file.id, content)
    };
    Ok(brought(bundle)?.into_iter().map(hash).collect())
}

/// `page` with what the files of the library hold in place of their ids: `brought` says it for
/// those of an export, this Kronn for the others. Only to compare two pages.
pub fn by_content(conn: &Connection, page: &mut Value, brought: &[(String, String)]) -> Result<()> {
    let Some(page) = page.as_object_mut() else {
        return Ok(());
    };
    let mut ids = Vec::new();
    for id in shown(page) {
        let content = match brought.iter().find(|(known, _)| *known == id) {
            Some((_, content)) => Some(content.clone()),
            None => conn
                .query_row("SELECT sha256 FROM assets WHERE id = ?1", [&id], |row| {
                    row.get(0)
                })
                .optional()?,
        };
        ids.extend(content.map(|content| (id, format!("sha256-{content}"))));
    }
    with_local_ids(page, &ids);
    Ok(())
}

/// [`with_local_ids`] on a page already read.
pub fn settle(
    html: &mut String,
    files: &mut Vec<ArtifactBundleFile>,
    ids: &[(String, String)],
) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut page = serde_json::Map::new();
    page.insert("html".into(), json!(std::mem::take(html)));
    page.insert("files".into(), json!(std::mem::take(files)));
    with_local_ids(&mut page, ids);
    *html = serde_json::from_value(page["html"].take())?;
    *files = serde_json::from_value(page["files"].take())?;
    Ok(())
}
