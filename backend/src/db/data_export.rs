//! KT-1820 (#1068) — the data of an Artifact in an export: what each dataset expects, always, and
//! its values when the person who exports it asks for them.
use crate::core::data_format;
use crate::core::repository_resources::sha256;
use crate::models::{ArtifactBundlePoint, ExportDataChoice, ExportedData, ExportedDataField};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use std::collections::BTreeSet;

/// What an export says of one dataset beside its name, its kind and its limits.
#[derive(Debug, Default)]
pub struct DatasetExport {
    pub schema: Option<Value>,
    /// The values, when they were asked for.
    pub current: Option<Value>,
    pub points: Vec<ArtifactBundlePoint>,
    /// When they were written.
    pub updated_at: Option<chrono::DateTime<chrono::Utc>>,
}

struct Row {
    updated_at: String,
    id: String,
    declared: Option<Value>,
    current: Option<String>,
}

fn row(conn: &Connection, page_id: &str, name: &str) -> Result<Option<Row>> {
    let found = conn
        .query_row(
            "SELECT id, schema_json, current_json, updated_at FROM live_page_datasets
              WHERE page_id = ?1 AND name = ?2",
            [page_id, name],
            |row| {
                let schema = row.get::<_, Option<String>>(1)?;
                Ok((row.get(0)?, schema, row.get(2)?, row.get(3)?))
            },
        )
        .optional()?;
    let Some((id, schema, current, updated_at)) = found else {
        return Ok(None);
    };
    let declared = schema.map(|text| serde_json::from_str(&text)).transpose()?;
    Ok(Some(Row {
        id,
        declared,
        current,
        updated_at,
    }))
}

/// The points of a series, by date, as an export carries them.
pub fn points(conn: &Connection, dataset_id: &str) -> Result<Vec<ArtifactBundlePoint>> {
    let mut statement = conn.prepare(
        "SELECT observed_at, payload_json, dedupe_key FROM live_page_dataset_points
          WHERE dataset_id = ?1 ORDER BY observed_at, rowid",
    )?;
    let rows = statement
        .query_map([dataset_id], |row| {
            let payload: String = row.get(1)?;
            Ok((row.get::<_, String>(0)?, payload, row.get(2)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(observed_at, payload, dedupe_key)| {
            Ok(ArtifactBundlePoint {
                observed_at: chrono::DateTime::parse_from_rfc3339(&observed_at)?.into(),
                payload: serde_json::from_str(&payload)?,
                dedupe_key,
            })
        })
        .collect()
}

/// The dataset `name` of a page for an export. Without `choices`, nobody reads the file before it
/// leaves: it carries the declared format only, and no value.
pub fn read(
    conn: &Connection,
    page_id: &str,
    name: &str,
    choices: Option<&[ExportDataChoice]>,
) -> Result<DatasetExport> {
    let row = row(conn, page_id, name)?.context("The dataset is no longer there")?;
    let mut export = DatasetExport {
        schema: row.declared.as_ref().map(data_format::bare),
        ..Default::default()
    };
    let Some(choices) = choices else {
        return Ok(export);
    };
    let choice = choices
        .iter()
        .find(|choice| choice.page_id == page_id && choice.dataset == name);
    let values = choice.is_some_and(|choice| choice.values);
    if export.schema.is_some() && !values {
        return Ok(export);
    }
    let current = row.current.map(|text| serde_json::from_str::<Value>(&text));
    let (current, points) = (current.transpose()?, points(conn, &row.id)?);
    if export.schema.is_none() {
        let maps = choice.map(|choice| choice.maps.iter().cloned().collect());
        export.schema = inferred(current.as_ref(), &points, &maps.unwrap_or_default());
    }
    if values {
        (export.current, export.points) = (current, points);
        let written = chrono::DateTime::parse_from_rfc3339(&row.updated_at)?;
        export.updated_at = Some(written.into());
    }
    Ok(export)
}

/// The format of the values a dataset holds, `None` when it was never filled.
fn inferred(
    current: Option<&Value>,
    points: &[ArtifactBundlePoint],
    maps: &BTreeSet<String>,
) -> Option<Value> {
    let values = current
        .into_iter()
        .chain(points.iter().map(|point| &point.payload));
    let format = data_format::infer(values, maps);
    format
        .as_object()
        .is_some_and(|format| !format.is_empty())
        .then_some(format)
}

/// The values of a dataset, and when they were written.
pub fn values(
    conn: &Connection,
    page_id: &str,
    name: &str,
) -> Result<(super::data_import::Values, chrono::DateTime<chrono::Utc>)> {
    let row = row(conn, page_id, name)?.context("The dataset is no longer there")?;
    let current = row.current.map(|text| serde_json::from_str(&text));
    let values = super::data_import::Values {
        current: current.transpose()?,
        points: points(conn, &row.id)?,
    };
    let written = chrono::DateTime::parse_from_rfc3339(&row.updated_at)?;
    Ok((values, written.into()))
}

/// The most the values one page publishes may weigh, before any is read.
const MOST_BYTES: i64 = 64 * 1024 * 1024;

pub fn ensure_fits<'a>(
    conn: &Connection,
    page_id: &str,
    names: impl Iterator<Item = &'a String>,
) -> Result<()> {
    let mut weight = 0;
    for name in names {
        weight += conn.query_row(
            "SELECT COALESCE(length(CAST(d.current_json AS BLOB)), 0) + COALESCE((
                SELECT SUM(length(CAST(p.payload_json AS BLOB)) + 80)
                  FROM live_page_dataset_points p WHERE p.dataset_id = d.id), 0)
               FROM live_page_datasets d WHERE d.page_id = ?1 AND d.name = ?2",
            [page_id, name],
            |row| row.get::<_, i64>(0),
        )?;
    }
    anyhow::ensure!(
        weight <= MOST_BYTES,
        "The data of the Artifact exceeds 64 MiB"
    );
    Ok(())
}

/// What names a format, for the person's choice to be of the one they were shown.
fn mark(format: &Value) -> String {
    sha256(format.to_string().as_bytes())
}

/// The datasets of `bundle`, for the person to choose what the file carries: the formats are those
/// of the file itself.
pub fn offered(conn: &Connection, bundle: &Value) -> Result<Vec<ExportedData>> {
    let mut found = Vec::new();
    let pages = [&bundle["referenced_artifacts"], &bundle["referenced_pages"]];
    let pages = pages.into_iter().filter_map(Value::as_array).flatten();
    for page in std::iter::once(&bundle["artifact"]).chain(pages) {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let page_id = text(&page["id"]);
        for dataset in page["datasets"].as_array().into_iter().flatten() {
            let name = text(&dataset["name"]);
            // Left out of the list, its format would leave without a word.
            let row = row(conn, &page_id, &name)?.with_context(|| {
                format!("The dataset « {name} » was just removed: export again")
            })?;
            let (points, weight): (u32, i64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(length(CAST(payload_json AS BLOB))), 0)
                   FROM live_page_dataset_points WHERE dataset_id = ?1",
                [&row.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let format = &dataset["schema"];
            let fields = match format.is_null() {
                true => Vec::new(),
                false => data_format::fields(format),
            };
            found.push(ExportedData {
                page_title: text(&page["title"]),
                kind: serde_json::from_value(dataset["kind"].clone())?,
                declared: row.declared.is_some(),
                seen: mark(format),
                fields: fields
                    .into_iter()
                    .map(|field| ExportedDataField {
                        path: field.path,
                        types: field.types,
                        map: field.map,
                    })
                    .collect(),
                filled: row.current.is_some() || points > 0,
                points,
                bytes: weight.unsigned_abs() + row.current.map_or(0, |text| text.len() as u64),
                values: dataset["has_current"] == true
                    || dataset["points"]
                        .as_array()
                        .is_some_and(|points| !points.is_empty()),
                page_id: page_id.clone(),
                dataset: name,
            });
        }
    }
    Ok(found)
}

/// The file left: the format shown for a dataset that declared none becomes its own, unless the
/// dataset no longer gives that one. `false` when it was left alone.
pub fn accept(conn: &Connection, choice: &ExportDataChoice, seen: &str) -> Result<bool> {
    let (page_id, name) = (choice.page_id.as_str(), choice.dataset.as_str());
    let Some(row) = row(conn, page_id, name)?.filter(|row| row.declared.is_none()) else {
        return Ok(false);
    };
    let current = row.current.map(|text| serde_json::from_str::<Value>(&text));
    let maps = choice.maps.iter().cloned().collect();
    let format = inferred(
        current.transpose()?.as_ref(),
        &points(conn, &row.id)?,
        &maps,
    );
    let Some(format) = format.filter(|format| mark(format) == seen) else {
        return Ok(false);
    };
    let sql =
        "UPDATE live_page_datasets SET schema_json = ?2 WHERE id = ?1 AND schema_json IS NULL";
    Ok(conn.execute(sql, [&row.id, &format.to_string()])? == 1)
}

#[cfg(test)]
#[path = "data_export_test.rs"]
mod tests;
