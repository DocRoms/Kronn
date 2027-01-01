//! KT-1820 (#1068) — the values an export carries, beside those the Artifact already has: kept,
//! merged or replaced, as the person chose for each dataset.
use crate::models::{
    ArtifactBundlePoint, DataImportAction, DataImportChoice, DataMerge, EmptyImportedData,
    ImportedData, LivePageDatasetKind,
};
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The values of one dataset. No `current` is not a JSON null: nothing was ever written.
#[derive(Debug, Clone, Default)]
pub struct Values {
    pub current: Option<Value>,
    pub points: Vec<ArtifactBundlePoint>,
}

impl Values {
    pub fn is_empty(&self) -> bool {
        self.current.is_none() && self.points.is_empty()
    }

    /// Names these values, for a choice to be about the ones the person was shown.
    fn seen(&self, dataset_id: &str) -> Result<String> {
        let held = serde_json::to_string(&(dataset_id, &self.current, &self.points))?;
        Ok(crate::core::repository_resources::sha256(held.as_bytes()))
    }

    /// Those of a dataset as an export holds it.
    fn carried(dataset: &Value) -> Result<Self> {
        let points = match &dataset["points"] {
            Value::Null => Vec::new(),
            points => serde_json::from_value(points.clone())?,
        };
        let current = (dataset["has_current"] == true).then(|| dataset["current"].clone());
        Ok(Self { current, points })
    }
}

/// A dataset as either file carries it.
pub struct Carried<'a> {
    name: &'a String,
    kind: LivePageDatasetKind,
    max_points: u32,
    max_age_days: Option<u32>,
    has_current: bool,
    current: &'a Value,
    points: &'a [ArtifactBundlePoint],
}

macro_rules! carried {
    ($dataset:ty) => {
        impl<'a> From<&'a $dataset> for Carried<'a> {
            fn from(dataset: &'a $dataset) -> Self {
                Self {
                    name: &dataset.name,
                    kind: dataset.kind,
                    max_points: dataset.max_points,
                    max_age_days: dataset.max_age_days,
                    has_current: dataset.has_current,
                    current: &dataset.current,
                    points: &dataset.points,
                }
            }
        }
    };
}
carried!(crate::models::ArtifactBundleDataset);
carried!(crate::models::WorkflowExportPageDataset);

/// The datasets of a page as a file carries them hold what their kind can.
pub fn check<'a, D>(datasets: &'a [D]) -> Result<()>
where
    Carried<'a>: From<&'a D>,
{
    let mut names = BTreeSet::new();
    for dataset in datasets.iter().map(Carried::from) {
        if dataset.name.is_empty()
            || dataset.name.len() > 80
            || !dataset
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            || !names.insert(dataset.name)
        {
            bail!("Invalid or duplicate dataset name: {}", dataset.name);
        }
        if dataset.max_points == 0 || dataset.max_age_days == Some(0) {
            bail!("Invalid dataset retention: {}", dataset.name);
        }
        if dataset.kind == LivePageDatasetKind::TimeSeries && dataset.has_current {
            bail!("Time-series datasets store points, not a snapshot");
        }
        if !dataset.has_current && !dataset.current.is_null() {
            bail!("A dataset without a snapshot must use a null current value");
        }
        if dataset.kind != LivePageDatasetKind::TimeSeries && !dataset.points.is_empty() {
            bail!("Only time-series datasets can contain points");
        }
        let mut keys = BTreeSet::new();
        for point in dataset.points {
            // Each point is one write, held to the limit an appended point meets.
            super::live_pages::ensure_dataset_write_fits(dataset.name, &point.payload)?;
            if let Some(key) = &point.dedupe_key {
                if !keys.insert(key) {
                    bail!("Duplicate dataset point key");
                }
            }
        }
    }
    Ok(())
}

fn here(conn: &Connection, page_id: &str, name: &str) -> Result<Option<(String, String, Values)>> {
    use rusqlite::OptionalExtension;
    let row = conn
        .query_row(
            "SELECT id, kind, current_json FROM live_page_datasets
              WHERE page_id = ?1 AND name = ?2",
            [page_id, name],
            |row| {
                let current: Option<String> = row.get(2)?;
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, current))
            },
        )
        .optional()?;
    let Some((id, kind, current)) = row else {
        return Ok(None);
    };
    let values = Values {
        current: current
            .map(|text| serde_json::from_str(&text))
            .transpose()?,
        points: super::data_export::points(conn, &id)?,
    };
    Ok(Some((id, kind, values)))
}

fn pages_of(bundle: &Value) -> impl Iterator<Item = &Value> {
    let beside = [&bundle["referenced_artifacts"], &bundle["referenced_pages"]];
    let beside = beside.into_iter().filter_map(Value::as_array).flatten();
    std::iter::once(&bundle["artifact"]).chain(beside)
}

/// The datasets `bundle` carries no value of, with what fills them once it is here.
pub fn without_values(bundle: &Value) -> Result<Vec<EmptyImportedData>> {
    let mut found = Vec::new();
    for page in pages_of(bundle) {
        for dataset in page["datasets"].as_array().into_iter().flatten() {
            let name = dataset["name"].as_str().unwrap_or_default();
            if Values::carried(dataset)?.is_empty() {
                found.push(EmptyImportedData {
                    page_id: page["id"].as_str().unwrap_or_default().to_owned(),
                    page_title: page["title"].as_str().unwrap_or_default().to_owned(),
                    dataset: name.to_owned(),
                    filled_by: crate::core::bundle_readme::filled_by(bundle, page, name),
                });
            }
        }
    }
    Ok(found)
}

/// Those of `found` that stay empty: the copy an update keeps may have values.
pub fn still_empty(
    conn: &Connection,
    mut found: Vec<EmptyImportedData>,
    targets: &BTreeMap<String, String>,
) -> Result<Vec<EmptyImportedData>> {
    for index in (0..found.len()).rev() {
        let Some(target) = targets.get(&found[index].page_id) else {
            continue;
        };
        let local = here(conn, target, &found[index].dataset)?;
        if local.is_some_and(|(_, _, values)| !values.is_empty()) {
            found.remove(index);
        }
    }
    Ok(found)
}

/// What the person decides before the values of `bundle` meet those of the copies it updates
/// (`targets`: a page of the file, then the Artifact here). A dataset without values on either
/// side asks nothing.
pub fn offered(
    conn: &Connection,
    bundle: &Value,
    targets: &BTreeMap<String, String>,
) -> Result<Vec<ImportedData>> {
    let mut found = Vec::new();
    for page in pages_of(bundle) {
        let page_id = page["id"].as_str().unwrap_or_default();
        let Some(target) = targets.get(page_id) else {
            continue;
        };
        for dataset in page["datasets"].as_array().into_iter().flatten() {
            let name = dataset["name"].as_str().unwrap_or_default();
            let file = Values::carried(dataset)?;
            let Some((id, kind, local)) = here(conn, target, name)? else {
                continue;
            };
            if file.is_empty() || local.is_empty() || dataset["kind"] != kind.as_str() {
                continue;
            }
            let kind: LivePageDatasetKind = serde_json::from_value(dataset["kind"].clone())?;
            found.push(ImportedData {
                page_id: page_id.to_owned(),
                page_title: page["title"].as_str().unwrap_or_default().to_owned(),
                dataset: name.to_owned(),
                kind,
                merges: merges(kind, &local, &file, &Limits::after(conn, &id, dataset)?),
                seen: local.seen(&id)?,
            });
        }
    }
    Ok(found)
}

/// How much of a series its dataset keeps, once updated.
#[derive(Default)]
struct Limits {
    points: Option<usize>,
    days: Option<i64>,
}

impl Limits {
    /// The update gives the dataset the limits of the file before its values.
    fn after(conn: &Connection, dataset_id: &str, file: &Value) -> Result<Self> {
        let points = match file["max_points"].as_i64() {
            Some(points) => points,
            None => conn.query_row(
                "SELECT max_points FROM live_page_datasets WHERE id = ?1",
                [dataset_id],
                |row| row.get(0),
            )?,
        };
        Ok(Self {
            points: usize::try_from(points).ok(),
            days: file["max_age_days"].as_i64(),
        })
    }

    /// How many of these points go as soon as they are all there.
    fn past<'a>(&self, points: impl Iterator<Item = &'a ArtifactBundlePoint>) -> usize {
        let oldest = self
            .days
            .and_then(chrono::Duration::try_days)
            .and_then(|days| chrono::Utc::now().checked_sub_signed(days));
        let (mut all, mut fresh) = (0_usize, 0);
        for point in points {
            all += 1;
            fresh += usize::from(oldest.is_none_or(|oldest| point.observed_at >= oldest));
        }
        all - fresh.min(self.points.unwrap_or(usize::MAX))
    }
}

/// The ways to put the two together without guessing. None: kept or replaced.
fn merges(
    kind: LivePageDatasetKind,
    local: &Values,
    file: &Values,
    limits: &Limits,
) -> Vec<DataMerge> {
    let count = |number: usize| u32::try_from(number).unwrap_or(u32::MAX);
    let keys = match kind {
        LivePageDatasetKind::Collection => shared_keys(local, file).into_iter().map(Some).collect(),
        _ => vec![None],
    };
    keys.into_iter()
        .filter_map(|key| {
            let (both, added, replaced) = merged(kind, local, file, key.as_deref())?;
            Some(DataMerge {
                key,
                added: count(added),
                replaced: count(replaced),
                dropped: count(limits.past(local.points.iter().chain(&both.points))),
            })
        })
        .collect()
}

fn records(values: &Values) -> Option<Vec<&Map<String, Value>>> {
    let items = values.current.as_ref()?.as_array()?;
    items.iter().map(Value::as_object).collect()
}

/// The fields that name every record of both sides, each record once.
fn shared_keys(local: &Values, file: &Values) -> BTreeSet<String> {
    let (Some(local), Some(file)) = (records(local), records(file)) else {
        return BTreeSet::new();
    };
    let Some(first) = file.first().or(local.first()) else {
        return BTreeSet::new();
    };
    let names = |records: &[&Map<String, Value>], field: &String| {
        let mut seen = BTreeSet::new();
        records.iter().all(|record| {
            record
                .get(field)
                .filter(|value| value.is_string() || value.is_number())
                .is_some_and(|value| seen.insert(value.to_string()))
        })
    };
    first
        .keys()
        .filter(|field| !field.is_empty() && names(&local, field) && names(&file, field))
        .cloned()
        .collect()
}

/// Both together, with what the file adds and what it replaces. The file wins where both speak.
fn merged(
    kind: LivePageDatasetKind,
    local: &Values,
    file: &Values,
    key: Option<&str>,
) -> Option<(Values, usize, usize)> {
    let (mut added, mut replaced) = (0, 0);
    let current = |value| Values {
        current: Some(value),
        points: Vec::new(),
    };
    match kind {
        LivePageDatasetKind::Snapshot => {
            let mut all = local.current.as_ref()?.as_object()?.clone();
            for (name, value) in file.current.as_ref()?.as_object()? {
                match all.insert(name.clone(), value.clone()) {
                    None => added += 1,
                    Some(before) if before != *value => replaced += 1,
                    Some(_) => {}
                }
            }
            Some((current(Value::Object(all)), added, replaced))
        }
        LivePageDatasetKind::Collection => {
            let key = key?;
            if !shared_keys(local, file).contains(key) {
                return None;
            }
            let own = |record: &Map<String, Value>| record[key].to_string();
            let mut all: Vec<_> = records(local)?.into_iter().cloned().collect();
            let places: HashMap<String, usize> = all
                .iter()
                .enumerate()
                .map(|(place, record)| (own(record), place))
                .collect();
            for record in records(file)? {
                match places.get(&own(record)) {
                    None => {
                        added += 1;
                        all.push(record.clone());
                    }
                    Some(place) if all[*place] != *record => {
                        replaced += 1;
                        all[*place] = record.clone();
                    }
                    Some(_) => {}
                }
            }
            let all = all.into_iter().map(Value::Object).collect();
            Some((current(Value::Array(all)), added, replaced))
        }
        LivePageDatasetKind::TimeSeries => {
            let points = new_points(&local.points, &file.points);
            added = points.len();
            let points = Values {
                current: None,
                points,
            };
            Some((points, added, 0))
        }
    }
}

/// The points of the file that are not here: one of a key already here is that point, and a
/// point without one is found by its date and its value, as many times as it is there.
fn new_points(
    local: &[ArtifactBundlePoint],
    file: &[ArtifactBundlePoint],
) -> Vec<ArtifactBundlePoint> {
    let keys = |points: &[ArtifactBundlePoint]| -> BTreeSet<String> {
        points
            .iter()
            .filter_map(|point| point.dedupe_key.clone())
            .collect()
    };
    let (known, arriving) = (keys(local), keys(file));
    let of = |point: &ArtifactBundlePoint| (point.observed_at, point.payload.to_string());
    // With a key, without one: each stands for one point of the file.
    let mut left: HashMap<_, [usize; 2]> = HashMap::new();
    for point in local {
        let keyed = point.dedupe_key.as_ref();
        if keyed.is_none_or(|key| !arriving.contains(key)) {
            left.entry(of(point)).or_default()[usize::from(keyed.is_none())] += 1;
        }
    }
    let mut taken = BTreeSet::new();
    let mut is_new = |point: &ArtifactBundlePoint| {
        if let Some(key) = &point.dedupe_key {
            if known.contains(key) || !taken.insert(key.clone()) {
                return false;
            }
        }
        let Some([keyed, bare]) = left.get_mut(&of(point)) else {
            return true;
        };
        let same = match bare {
            0 if point.dedupe_key.is_none() => keyed,
            bare => bare,
        };
        if *same == 0 {
            return true;
        }
        *same -= 1;
        false
    };
    // Those with a key first: they meet fewer points, whatever the order of the file.
    let (keyed, bare): (Vec<_>, Vec<_>) =
        (0..file.len()).partition(|index| file[*index].dedupe_key.is_some());
    let mut new: Vec<_> = keyed
        .into_iter()
        .chain(bare)
        .filter(|index| is_new(&file[*index]))
        .collect();
    new.sort_unstable();
    new.into_iter().map(|index| file[index].clone()).collect()
}

/// The values of the file reach the dataset `name` of an Artifact: always when it was never
/// filled, else as chosen, and without a choice those already here stay.
pub fn write(
    conn: &Connection,
    page_id: &str,
    name: &str,
    file: &Values,
    choice: Option<&DataImportChoice>,
) -> Result<()> {
    let (id, kind, local) =
        here(conn, page_id, name)?.context("The dataset to fill is not there")?;
    let kind: LivePageDatasetKind = serde_json::from_value(Value::from(kind))?;
    let action = match local.is_empty() {
        true => DataImportAction::Replace,
        false => choice.map_or(DataImportAction::Keep, |choice| choice.action),
    };
    if file.is_empty() || action == DataImportAction::Keep {
        return Ok(());
    }
    // Asked for what was shown: values gone since count as much as new ones.
    if choice.is_some_and(|choice| choice.action != DataImportAction::Keep) {
        let seen = choice.and_then(|choice| choice.seen.as_deref());
        anyhow::ensure!(
            seen == Some(local.seen(&id)?.as_str()),
            "The data of « {name} » changed since the review: read the import again, then choose"
        );
    }
    let values = match action {
        DataImportAction::Merge => {
            let key = choice.and_then(|choice| choice.key.as_deref());
            let Some((values, _, _)) = merged(kind, &local, file, key) else {
                bail!("The data of « {name} » can no longer be merged: choose again");
            };
            values
        }
        _ => file.clone(),
    };
    let now = chrono::Utc::now().to_rfc3339();
    if kind == LivePageDatasetKind::TimeSeries {
        if action == DataImportAction::Replace {
            conn.execute(
                "DELETE FROM live_page_dataset_points WHERE dataset_id = ?1",
                [&id],
            )?;
        }
        for point in &values.points {
            super::live_pages::ensure_dataset_write_fits(name, &point.payload)?;
            conn.execute(
                "INSERT OR IGNORE INTO live_page_dataset_points
                     (id, dataset_id, observed_at, payload_json, dedupe_key, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    uuid::Uuid::new_v4().to_string(),
                    id,
                    point.observed_at.to_rfc3339(),
                    serde_json::to_string(&point.payload)?,
                    point.dedupe_key,
                    now
                ],
            )?;
        }
    } else if let Some(current) = &values.current {
        super::live_pages::ensure_dataset_write_fits(name, current)?;
        conn.execute(
            "UPDATE live_page_datasets SET current_json = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(current)?],
        )?;
    }
    conn.execute(
        "UPDATE live_page_datasets SET updated_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;
    super::live_pages::keep_within_limits(conn, page_id, name)?;
    super::live_pages::datasets::bump_data_revision(conn, page_id)?;
    Ok(())
}

#[cfg(test)]
#[path = "data_import_test.rs"]
mod tests;
