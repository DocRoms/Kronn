//! Moves the heavy parts of an existing Artifact into files, and those of its data into the
//! library (KT-2076).

use std::path::Path;

use anyhow::Result;
use chrono::Utc;
use rusqlite::{params, Connection};
use serde_json::Value;

use super::live_pages::RevisionEdit;
use super::page_files::{PageFileRefusal, Store};
use crate::core::asset_store::Received;
use crate::core::page_split::{bare, decode, split, written_base64, MIN_BYTES};
use crate::models::{
    AssetLimits, AssetSourceKind, LivePageDatasetSplit, LivePageRevision, LivePageSplit,
    LivePageSplitFile,
};

/// `data` without `apply` changes nothing: what would move is always said.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mode {
    pub apply: bool,
    pub data: bool,
}

/// One stored value: the current one of a dataset, or a point of it.
struct Stored {
    dataset: String,
    name: String,
    point: Option<String>,
    text: String,
}

fn stored(conn: &Connection, page_id: &str) -> rusqlite::Result<Vec<Stored>> {
    conn.prepare(
        "SELECT id, name, NULL, current_json FROM live_page_datasets
          WHERE page_id = ?1 AND length(current_json) >= ?2
         UNION ALL
         SELECT d.id, d.name, p.id, p.payload_json FROM live_page_dataset_points p
           JOIN live_page_datasets d ON d.id = p.dataset_id
          WHERE d.page_id = ?1 AND length(p.payload_json) >= ?2
         ORDER BY 2",
    )?
    .query_map(params![page_id, MIN_BYTES as i64], |row| {
        Ok(Stored {
            dataset: row.get(0)?,
            name: row.get(1)?,
            point: row.get(2)?,
            text: row.get(3)?,
        })
    })?
    .collect()
}

/// Calls `each` on every text of `value` that may hold a file.
fn texts(value: &mut Value, each: &mut dyn FnMut(&mut String) -> Result<()>) -> Result<()> {
    match value {
        Value::String(text) if text.len() >= MIN_BYTES => each(text),
        Value::Array(items) => items.iter_mut().try_for_each(|item| texts(item, each)),
        Value::Object(fields) => fields.values_mut().try_for_each(|item| texts(item, each)),
        _ => Ok(()),
    }
}

/// What a split does to a page, and does it when `apply`. Its HTML and its data change
/// together; the revision before stays whole.
pub fn split_page(
    conn: &Connection,
    root: &Path,
    limits: AssetLimits,
    page_ref: &str,
    seen: Option<&str>,
    agent: Option<&str>,
    mode: Mode,
) -> Result<LivePageSplit> {
    let apply = mode.apply;
    // One transaction: what is refused half-way leaves neither a page nor a file behind.
    let tx = conn.unchecked_transaction()?;
    let conn: &Connection = &tx;
    let Some(page) = super::live_pages::get_live_page_summary(conn, page_ref)? else {
        anyhow::bail!("Artifact not found");
    };
    let now_seen = format!("{}:{}", page.current_revision_id, page.data_revision);
    if apply {
        let Some((revision, data)) = seen.and_then(|seen| seen.split_once(':')) else {
            return Err(PageFileRefusal(
                "look first: a split without `apply` answers the `seen` to give here".into(),
            )
            .into());
        };
        if revision != page.current_revision_id {
            let current = Some(page.current_revision_id);
            return Err(super::live_pages::HtmlRevisionConflict(current).into());
        }
        if mode.data && data != page.data_revision.to_string() {
            return Err(PageFileRefusal(
                "the data of this Artifact changed since: look again before moving it".into(),
            )
            .into());
        }
    }
    let revision =
        super::live_pages::get_live_page_revision(conn, &page.id, &page.current_revision_id)?
            .ok_or_else(|| anyhow::anyhow!("Artifact not found"))?;
    let known = revision
        .files
        .iter()
        .map(|file| (file.path.as_str(), file.sha256.as_str()))
        .collect();
    let (html, parts) = split(&revision.html, &known);
    let mut answer = LivePageSplit {
        seen: now_seen,
        html_before: revision.html.len() as u64,
        html_after: html.len() as u64,
        files: parts
            .iter()
            .map(|part| LivePageSplitFile {
                path: part.path.clone(),
                size_bytes: part.bytes.len() as u64,
                raw_base64_bytes: if part.path.ends_with(".js") {
                    written_base64(&part.bytes) as u64
                } else {
                    0
                },
            })
            .collect(),
        datasets: Vec::new(),
        revision: None,
    };
    let mut rewritten = Vec::new();
    let data = if apply && !mode.data {
        Vec::new()
    } else {
        stored(conn, &page.id)?
    };
    for mut kept in data {
        let before = kept.text.len() as u64;
        let mut value: Value = serde_json::from_str(&kept.text)?;
        let (mut moved, mut raw) = (0u32, 0u64);
        texts(&mut value, &mut |text| {
            let Some((bytes, extension)) = decode(text) else {
                if bare(text) {
                    raw += text.len() as u64;
                }
                return Ok(());
            };
            moved += 1;
            *text = if apply {
                let received = Received::from_reader(root, limits, &mut &bytes[..])?;
                let new = super::assets::NewAsset {
                    project_id: page.project_id.clone(),
                    name: format!("{}-{}.{extension}", kept.name, &received.sha256[..8]),
                    declared_type: (extension == "svg").then(|| "image/svg+xml".to_string()),
                    tags: Vec::new(),
                    creator: agent.unwrap_or("me").to_string(),
                    origin: super::assets::Origin::new(AssetSourceKind::Extraction, &page.id),
                };
                let added = super::assets::add_in(conn, &received, &new, Utc::now())?;
                format!("{}{}", super::page_files::LIBRARY, added.asset.id)
            } else {
                // As long as the name it will have.
                format!("{}{}", super::page_files::LIBRARY, uuid::Uuid::nil())
            };
            Ok(())
        })?;
        if moved == 0 && raw == 0 {
            continue;
        }
        if moved > 0 {
            kept.text = serde_json::to_string(&value)?;
        }
        let after = kept.text.len() as u64;
        match answer
            .datasets
            .iter_mut()
            .find(|known| known.name == kept.name)
        {
            Some(known) => {
                known.files += moved;
                known.bytes_before += before;
                known.bytes_after += after;
                known.raw_base64_bytes += raw;
            }
            None => answer.datasets.push(LivePageDatasetSplit {
                name: kept.name.clone(),
                files: moved,
                bytes_before: before,
                bytes_after: after,
                raw_base64_bytes: raw,
            }),
        }
        if moved > 0 {
            rewritten.push(kept);
        }
    }
    if apply && !(parts.is_empty() && rewritten.is_empty()) {
        answer.revision = Some(save(
            conn,
            &page.id,
            &RevisionEdit {
                html: Some(&html),
                made: &parts,
                agent,
                ..Default::default()
            },
            Store { root, limits },
            &rewritten,
        )?);
    }
    tx.commit()?;
    Ok(answer)
}

fn save(
    tx: &Connection,
    page_id: &str,
    edit: &RevisionEdit<'_>,
    store: Store<'_>,
    data: &[Stored],
) -> Result<LivePageRevision> {
    let revision = super::live_pages::save_revision_in(tx, page_id, edit, Some(store))?;
    let now = Utc::now().to_rfc3339();
    for value in data {
        match &value.point {
            Some(point) => tx.execute(
                "UPDATE live_page_dataset_points SET payload_json = ?2 WHERE id = ?1",
                params![point, value.text],
            )?,
            None => tx.execute(
                "UPDATE live_page_datasets SET current_json = ?2 WHERE id = ?1",
                params![value.dataset, value.text],
            )?,
        };
        tx.execute(
            "UPDATE live_page_datasets SET updated_at = ?2 WHERE id = ?1",
            params![value.dataset, now],
        )?;
    }
    if !data.is_empty() {
        super::live_pages::bump_data_revision(tx, page_id)?;
    }
    Ok(revision)
}

#[cfg(test)]
#[path = "page_split_test.rs"]
mod tests;
