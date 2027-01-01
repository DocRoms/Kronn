//! KT-2202 — which repository bundle each imported Artifact or workflow came
//! from (`repository_bundle_imports`).

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{ProjectRepositoryResourceKind, ProjectRepositoryResourceStatus};

/// What an import recorded of a bundle, and the copy as it is now.
pub struct ImportedCopy {
    pub target_id: String,
    /// The git object id of the committed bundle the import read.
    pub bundle_oid: String,
    pub target_fingerprint: String,
    pub imported_at: chrono::DateTime<chrono::Utc>,
    /// `None` once the copy is gone.
    pub current_fingerprint: Option<String>,
    pub published: Option<Published>,
}

/// What publishing a bundle where it sits left in the working copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub oid: String,
    pub target_fingerprint: String,
    /// The files that make `oid`.
    pub paths: Vec<String>,
    /// Those this Kronn wrote: the others were there.
    pub written: Vec<String>,
}

/// A control, bidirectional or zero-width character: text holding one shows
/// differently from what it is.
pub(crate) fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// A repository path longer than this is no bundle.
const MAX_PATH_BYTES: usize = 1024;
const ARTIFACT_SUFFIX: &str = ".kronn-artifact.json";
const WORKFLOW_SUFFIX: &str = ".kronn-workflow.json";
/// The kind and slug of a bundle path, `None` for any other file. The file sits
/// in a folder named like it, as skills do: `reviews/reviews.kronn-artifact.json`; an
/// export kept as a folder is known by its manifest: `reviews/kronn-artifact.json`.
pub fn bundle_path_kind(path: &str) -> Option<(ProjectRepositoryResourceKind, &str)> {
    // No drive prefix or stream (`C:`), nothing that shows a different path
    // than the one read.
    let suspicious = |c: char| c == '\\' || c == ':' || is_invisible(c);
    if path.len() > MAX_PATH_BYTES || path.starts_with('/') || path.chars().any(suspicious) {
        return None;
    }
    let (folder, file) = match path.rsplit_once('/') {
        Some((parent, file)) => (parent.rsplit('/').next()?, file),
        None => return None,
    };
    if path
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    match crate::core::bundle_folder::manifest_field(file) {
        Some("artifact") => return Some((ProjectRepositoryResourceKind::Artifact, folder)),
        Some("workflow") => return Some((ProjectRepositoryResourceKind::Workflow, folder)),
        _ => {}
    }
    let (kind, slug) = match file.strip_suffix(ARTIFACT_SUFFIX) {
        Some(slug) => (ProjectRepositoryResourceKind::Artifact, slug),
        None => (
            ProjectRepositoryResourceKind::Workflow,
            file.strip_suffix(WORKFLOW_SUFFIX)?,
        ),
    };
    (!slug.is_empty() && slug == folder).then_some((kind, slug))
}

fn kind_key(kind: ProjectRepositoryResourceKind) -> Result<&'static str> {
    match kind {
        ProjectRepositoryResourceKind::Artifact => Ok("artifact"),
        ProjectRepositoryResourceKind::Workflow => Ok("workflow"),
        other => anyhow::bail!("{other:?} has no repository bundle"),
    }
}

/// Recursively sorted keys: the same definition hashes the same, whatever
/// order its maps were serialized in.
fn canonical(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let sorted: std::collections::BTreeMap<_, _> =
                map.into_iter().map(|(k, v)| (k, canonical(v))).collect();
            serde_json::Value::Object(sorted.into_iter().collect())
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(canonical).collect())
        }
        other => other,
    }
}

/// Drops what each Kronn decides of its copy: its id, its project, its dates, its switches.
fn without_local(value: &mut serde_json::Value) {
    if let Some(map) = value.as_object_mut() {
        for local in [
            "id",
            "project_id",
            "enabled",
            "pinned",
            "retention",
            "created_at",
            "updated_at",
        ] {
            map.remove(local);
        }
    }
}

/// KT-1820 — the values an export carries, and their date, are not what the Artifact is.
fn without_values(page: &mut serde_json::Value) {
    let datasets = page
        .get_mut("datasets")
        .and_then(serde_json::Value::as_array_mut);
    for dataset in datasets.into_iter().flatten() {
        if let Some(fields) = dataset.as_object_mut() {
            for value in ["has_current", "current", "points", "updated_at"] {
                fields.remove(value);
            }
        }
    }
}

/// `work` declares what the data of an Artifact already was: no copy counts as changed by it.
pub fn restating<T>(
    conn: &Connection,
    page_id: &str,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let page = ProjectRepositoryResourceKind::Artifact;
    let before = target_fingerprint(conn, page, page_id)?;
    let done = work()?;
    let after = target_fingerprint(conn, page, page_id)?;
    let (Some(before), Some(after)) = (before, after) else {
        return Ok(done);
    };
    for sql in [
        "UPDATE repository_bundle_imports SET target_fingerprint = ?3
          WHERE target_id = ?1 AND target_fingerprint = ?2",
        "UPDATE repository_bundle_imports SET published_fingerprint = ?3
          WHERE target_id = ?1 AND published_fingerprint = ?2",
        "UPDATE exchanged_copies SET target_fingerprint = ?3
          WHERE target_id = ?1 AND target_fingerprint = ?2",
        "UPDATE bundle_children SET fingerprint = ?3
          WHERE target_id = ?1 AND fingerprint = ?2",
    ] {
        conn.execute(sql, [page_id, &before, &after])?;
    }
    let mut exported = EXPORTED.lock().unwrap_or_else(|error| error.into_inner());
    for made in exported.iter_mut() {
        if made.of == page_id && made.state == before {
            made.state.clone_from(&after);
        }
        for (_, id, was) in &mut made.beside {
            if id == page_id && *was == before {
                was.clone_from(&after);
            }
        }
    }
    Ok(done)
}

fn copy_kind(
    kind: ProjectRepositoryResourceKind,
) -> Option<crate::db::resource_identities::CopyKind> {
    use crate::db::resource_identities::CopyKind;
    match kind {
        ProjectRepositoryResourceKind::Artifact => Some(CopyKind::Page),
        ProjectRepositoryResourceKind::Workflow => Some(CopyKind::Workflow),
        ProjectRepositoryResourceKind::Skill
        | ProjectRepositoryResourceKind::QuickPrompt
        | ProjectRepositoryResourceKind::QuickApi
        | ProjectRepositoryResourceKind::QuickExec => None,
    }
}

/// What an Artifact is beside its HTML: what its data is declared to be, never a value, and the
/// sites it shows.
fn page_definition(conn: &Connection, page_id: &str) -> Result<String> {
    let mut statement = conn.prepare(
        "SELECT json_array(name, kind, schema_json, max_points, max_age_days)
           FROM live_page_datasets WHERE page_id = ?1 ORDER BY name",
    )?;
    let datasets = statement
        .query_map([page_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let origins: String = conn.query_row(
        "SELECT declared_embed_origins FROM live_pages WHERE id = ?1",
        [page_id],
        |row| row.get(0),
    )?;
    let all = format!("{origins}\n{}", datasets.join("\n"));
    Ok(crate::core::repository_resources::sha256(all.as_bytes()))
}

/// Whether a copy that was `then` is something else `now`. A record made before the definition
/// of the data counted says nothing of it.
pub fn moved(then: &str, now: &str) -> bool {
    then != now && now.split_once('+').is_none_or(|(html, _)| html != then)
}

/// What the copy is made of now, `None` once it is gone. An Artifact is its HTML revision, its
/// title and what its data is declared to be: publishing its data does not count as a change. A
/// workflow is its definition, without what this Kronn alone decides
/// (enabled, pinned, retention, its project, its dates).
pub fn target_fingerprint(
    conn: &Connection,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
) -> Result<Option<String>> {
    match kind {
        ProjectRepositoryResourceKind::Artifact => Ok(conn
            .query_row(
                "SELECT current_revision_id, title FROM live_pages WHERE id = ?1",
                [target_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(revision, title)| {
                let html = format!("{revision}\n{title}");
                let html = crate::core::repository_resources::sha256(html.as_bytes());
                anyhow::Ok(format!("{html}+{}", page_definition(conn, target_id)?))
            })
            .transpose()?),
        ProjectRepositoryResourceKind::Workflow => {
            let Some(workflow) = crate::db::workflows::get_workflow(conn, target_id)? else {
                return Ok(None);
            };
            // Approving a script is reviewing the copy, not changing it.
            let mut value = serde_json::to_value(&workflow)?;
            without_local(&mut value);
            without_step_approvals(&mut value);
            let bytes = serde_json::to_vec(&canonical(value))?;
            Ok(Some(crate::core::repository_resources::sha256(&bytes)))
        }
        other => anyhow::bail!("{other:?} has no repository bundle"),
    }
}

/// Records that `target_id` was imported from the committed bundle at
/// `bundle_path`, object `bundle_oid`; a later import of it replaces the record.
pub fn record(
    conn: &Connection,
    project_id: &str,
    bundle_path: &str,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
    bundle_oid: &str,
) -> Result<()> {
    let fingerprint = target_fingerprint(conn, kind, target_id)?
        .ok_or_else(|| anyhow::anyhow!("the imported copy is missing"))?;
    conn.execute(
        "INSERT INTO repository_bundle_imports
             (project_id, bundle_path, kind, target_id, bundle_oid, target_fingerprint, imported_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (project_id, bundle_path) DO UPDATE SET
             kind = excluded.kind, target_id = excluded.target_id,
             bundle_oid = excluded.bundle_oid,
             target_fingerprint = excluded.target_fingerprint,
             imported_at = excluded.imported_at, published_oid = NULL,
             published_fingerprint = NULL, published_paths = NULL",
        params![
            project_id,
            bundle_path,
            kind_key(kind)?,
            target_id,
            bundle_oid,
            fingerprint,
            chrono::Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Records that the bundle of `target_id` was written again in the working copy, from
/// `bundle_path` to `placed_path` (the same but for a single file that became a folder).
pub fn record_published(
    conn: &Connection,
    project_id: &str,
    bundle_path: &str,
    placed_path: &str,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
    published: &Published,
) -> Result<()> {
    conn.execute(
        "UPDATE repository_bundle_imports
            SET published_oid = ?3, published_fingerprint = ?4, published_paths = ?5
          WHERE project_id = ?1 AND bundle_path = ?2",
        params![
            project_id,
            bundle_path,
            published.oid,
            published.target_fingerprint,
            serde_json::to_string(&(&published.paths, &published.written))?
        ],
    )?;
    if placed_path != bundle_path {
        record(
            conn,
            project_id,
            placed_path,
            kind,
            target_id,
            &published.oid,
        )?;
        conn.execute(
            "UPDATE repository_bundle_imports SET target_fingerprint = ?3
              WHERE project_id = ?1 AND bundle_path = ?2",
            params![project_id, placed_path, published.target_fingerprint],
        )?;
    }
    Ok(())
}

/// The bundles of the project published since HEAD held them, by path.
pub fn published(
    conn: &Connection,
    project_id: &str,
) -> Result<std::collections::HashMap<String, Published>> {
    let mut statement = conn.prepare(
        "SELECT bundle_path, published_oid, published_fingerprint, published_paths
           FROM repository_bundle_imports WHERE project_id = ?1 AND published_oid IS NOT NULL",
    )?;
    let rows = statement.query_map([project_id], |row| {
        let paths: String = row.get(3)?;
        let (paths, written) = serde_json::from_str(&paths).unwrap_or_default();
        Ok((
            row.get(0)?,
            Published {
                oid: row.get(1)?,
                target_fingerprint: row.get(2)?,
                paths,
                written,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The import of one bundle of the project, with its copy as it is now.
pub fn imported_copy(
    conn: &Connection,
    project_id: &str,
    bundle_path: &str,
    kind: ProjectRepositoryResourceKind,
) -> Result<Option<ImportedCopy>> {
    let row = conn
        .query_row(
            "SELECT target_id, bundle_oid, target_fingerprint, imported_at
               FROM repository_bundle_imports
              WHERE project_id = ?1 AND bundle_path = ?2 AND kind = ?3",
            params![project_id, bundle_path, kind_key(kind)?],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((target_id, bundle_oid, target_fingerprint, imported_at)) = row else {
        return Ok(None);
    };
    // A copy moved to another project, or made global, left this bundle: it
    // is gone from here, as an import's copies are (KT-2206).
    let Some(copy_kind) = copy_kind(kind) else {
        return Ok(None);
    };
    let live = crate::db::resource_identities::copy_is_live(
        conn,
        copy_kind,
        &target_id,
        Some(project_id),
    )?;
    Ok(Some(ImportedCopy {
        current_fingerprint: if live {
            target_fingerprint_or_none(conn, kind, &target_id)
        } else {
            None
        },
        imported_at: chrono::DateTime::parse_from_rfc3339(&imported_at)
            .map(|at| at.with_timezone(&chrono::Utc))
            .unwrap_or_else(|_| chrono::Utc::now()),
        published: published(conn, project_id)?.remove(bundle_path),
        target_id,
        bundle_oid,
        target_fingerprint,
    }))
}

/// A copy that cannot be read is not gone: it counts as changed here, so the
/// row keeps opening it and never offers a second import over it.
fn target_fingerprint_or_none(
    conn: &Connection,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
) -> Option<String> {
    target_fingerprint(conn, kind, target_id).unwrap_or_else(|error| {
        tracing::warn!("Bundle copy {target_id} unreadable: {error}");
        Some(UNREADABLE.to_string())
    })
}

/// Never a fingerprint: sha256 hex has no such value.
const UNREADABLE: &str = "unreadable";

/// The path must name a bundle of that kind, of the project the copy is
/// imported into, and the project must exist: an import checks it before it
/// writes anything, then again as it records.
pub fn check_origin(
    conn: &Connection,
    origin: &crate::models::RepositoryBundleOrigin,
    kind: ProjectRepositoryResourceKind,
    import_project_id: Option<&str>,
) -> Result<()> {
    if import_project_id != Some(origin.project_id.as_str()) {
        anyhow::bail!("A repository bundle is imported into its own project");
    }
    match bundle_path_kind(&origin.path) {
        Some((found, _)) if found == kind => {}
        _ => anyhow::bail!(
            "« {} » is not a repository bundle of this kind",
            origin.path
        ),
    }
    if crate::db::projects::get_project(conn, &origin.project_id)?.is_none() {
        anyhow::bail!("The bundle's project no longer exists");
    }
    Ok(())
}

/// An import as it arrives: the export, and where it was read.
pub struct Arrival<'a> {
    pub kind: ProjectRepositoryResourceKind,
    /// The project it goes into.
    pub project_id: Option<&'a str>,
    /// The path of the committed bundle, `None` for a file.
    pub path: Option<&'a str>,
    pub bundle: &'a serde_json::Value,
}

/// The copy of this Kronn an export is of, and what changed since their last exchange. An
/// update checks it again in its transaction and requires the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownCopy {
    pub target_id: String,
    /// Changed in Kronn since, or nobody knows: it, or a copy made beside it.
    pub changed_here: bool,
    /// The names of the copies beside it that changed here.
    pub changed_children: Vec<String>,
    /// The copies an update rewrites or leaves beside it, and what each is made of.
    children: Vec<(String, String)>,
    pub file_changed: bool,
    /// Where the copy was exchanged, when it is not where this export comes from: the path of
    /// a bundle, empty for a file.
    pub other_origin: Option<String>,
    /// The copy this path was imported as is of another object than the export.
    pub other_identity: bool,
    now: String,
    exchanged: String,
}

impl KnownCopy {
    /// Replacing it loses or takes over something: a person confirms.
    pub fn to_confirm(&self) -> bool {
        self.changed_here || self.other_origin.is_some() || self.other_identity
    }

    /// What a person was shown of it, which an update brings back: one confirmed for another
    /// copy, or before a change, is void. It tells nothing of what the copy holds.
    pub fn seen(&self) -> String {
        use std::hash::{BuildHasher, Hasher};
        // Random for each run of Kronn.
        static SALT: std::sync::LazyLock<[u64; 2]> = std::sync::LazyLock::new(|| {
            [(); 2].map(|()| std::hash::RandomState::new().build_hasher().finish())
        });
        let text = format!("{:?}\n{self:?}", *SALT);
        crate::core::repository_resources::sha256(text.as_bytes())
    }

    pub fn status(&self) -> ProjectRepositoryResourceStatus {
        match (self.file_changed, self.changed_here) {
            (false, false) => ProjectRepositoryResourceStatus::UpToDate,
            (true, false) => ProjectRepositoryResourceStatus::RepositoryNewer,
            (false, true) => ProjectRepositoryResourceStatus::KronnNewer,
            (true, true) => ProjectRepositoryResourceStatus::Conflict,
        }
    }
}

struct Exchange {
    origin: String,
    content: String,
    fingerprint: String,
    at: String,
}

fn exchange_of(conn: &Connection, kind: &str, target_id: &str) -> Result<Option<Exchange>> {
    Ok(conn
        .query_row(
            "SELECT origin, content_sha256, target_fingerprint, exchanged_at
               FROM exchanged_copies WHERE kind = ?1 AND target_id = ?2",
            [kind, target_id],
            |row| {
                Ok(Exchange {
                    origin: row.get(0)?,
                    content: row.get(1)?,
                    fingerprint: row.get(2)?,
                    at: row.get(3)?,
                })
            },
        )
        .optional()?)
}

fn each_step(
    workflow: &mut serde_json::Value,
    edit: impl Fn(&mut serde_json::Map<String, serde_json::Value>),
) {
    for list in ["steps", "on_failure"] {
        let steps = workflow
            .get_mut(list)
            .and_then(|steps| steps.as_array_mut());
        let steps = steps.into_iter().flatten();
        steps
            .filter_map(|step| step.as_object_mut())
            .for_each(&edit);
    }
}

fn without_step_approvals(workflow: &mut serde_json::Value) {
    each_step(workflow, |step| {
        for local in [
            "exec_unmodelled_args_approved",
            "exec_approved_by_trust",
            "exec_agent_written",
            "exec_agent_lines",
        ] {
            step.remove(local);
        }
    });
}

/// Drops from the steps of an export what this Kronn approved or noted of them: a file never
/// carries it.
pub fn without_approvals(bundle: &mut serde_json::Value) {
    if let Some(workflow) = bundle.get_mut("workflow") {
        without_step_approvals(workflow);
    }
    let others = bundle.get_mut("referenced_workflows");
    let others = others.and_then(|list| list.as_array_mut());
    others
        .into_iter()
        .flatten()
        .for_each(without_step_approvals);
}

/// What the copies were as their exports read them, for the file made of one later: the last
/// ones, by id and date of the export.
struct Exported {
    of: String,
    at: chrono::DateTime<chrono::Utc>,
    state: String,
    beside: crate::db::bundle_children::AsRead,
    /// The definition the file holds, once it is made.
    content: Option<String>,
}
type ExportedStates = std::collections::VecDeque<Exported>;
static EXPORTED: std::sync::Mutex<ExportedStates> =
    std::sync::Mutex::new(std::collections::VecDeque::new());
const MAX_EXPORTED: usize = 256;

/// Keeps what `target_id`, and the `held` beside it, are in the snapshot its export of `exported_at` is read from. It may
/// change before the file is made, and is then not what the file holds.
pub fn remember_exported(
    conn: &Connection,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
    held: &[(crate::db::resource_identities::CopyKind, String)],
    exported_at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let beside = crate::db::bundle_children::as_read(conn, held)?;
    if let Some(state) = target_fingerprint_or_none(conn, kind, target_id) {
        let mut exported = EXPORTED.lock().unwrap_or_else(|error| error.into_inner());
        if exported.len() == MAX_EXPORTED {
            exported.pop_front();
        }
        exported.push_back(Exported {
            of: target_id.to_string(),
            at: exported_at,
            state,
            beside,
            content: None,
        });
    }
    Ok(())
}

/// The export `bundle` is made: only what it holds now is what was remembered.
pub fn exported_as(bundle: &serde_json::Value, field: &str) {
    let content = definition_hash(bundle, field).ok();
    with_exported(bundle, field, |exported| exported.content = content);
}

fn with_exported<T>(
    bundle: &serde_json::Value,
    field: &str,
    work: impl FnOnce(&mut Exported) -> T,
) -> Option<T> {
    let id = bundle[field]["id"].as_str()?;
    let at: chrono::DateTime<chrono::Utc> = bundle["exported_at"].as_str()?.parse().ok()?;
    let mut exported = EXPORTED.lock().unwrap_or_else(|error| error.into_inner());
    let found = exported.iter_mut().rev();
    let mut found = found.filter(|exported| exported.of == id && exported.at == at);
    found.next().map(work)
}

/// What the object of the export `bundle` was when it was read; `None` for one this Kronn did
/// not just make, or that was changed since.
pub fn exported_state(
    bundle: &serde_json::Value,
    field: &str,
) -> Option<(String, crate::db::bundle_children::AsRead)> {
    let content = definition_hash(bundle, field).ok()?;
    let same = |exported: &mut Exported| {
        let same = exported.content.as_ref() == Some(&content);
        same.then(|| (exported.state.clone(), exported.beside.clone()))
    };
    with_exported(bundle, field, same)?
}

/// The definition an export holds in `field`, without what each Kronn decides.
pub fn definition_hash(bundle: &serde_json::Value, field: &str) -> Result<String> {
    // Each Kronn numbers the files of its library: what they hold is the same everywhere.
    let by_content = crate::core::page_outside::by_content(bundle);
    let bundle = by_content.as_ref().unwrap_or(bundle);
    let root = resource_hash(&bundle[field])?;
    let mut beside = crate::db::bundle_children::carried(bundle)
        .map(|(_, item)| {
            let id = item["id"].as_str().unwrap_or_default();
            Ok(format!("{id} {}", resource_hash(item)?))
        })
        .collect::<Result<Vec<_>>>()?;
    if beside.is_empty() {
        return Ok(root);
    }
    beside.sort();
    let all = format!("{root}\n{}", beside.join("\n"));
    Ok(crate::core::repository_resources::sha256(all.as_bytes()))
}

/// What one resource of an export, or of this Kronn, is made of.
pub fn resource_hash(resource: &serde_json::Value) -> Result<String> {
    let mut value = resource.clone();
    without_local(&mut value);
    without_step_approvals(&mut value);
    without_values(&mut value);
    // Each Kronn gives its own.
    each_step(&mut value, |step| {
        step.remove("id");
    });
    if let Some(quick) = value.as_object_mut() {
        for local in [
            "unmodelled_args_approved",
            "approved_by_trust",
            "agent_written",
        ] {
            quick.remove(local);
        }
    }
    // The values of its data are not what an Artifact is.
    let datasets = value.get_mut("datasets").and_then(|d| d.as_array_mut());
    for dataset in datasets.into_iter().flatten() {
        if let Some(dataset) = dataset.as_object_mut() {
            for data in ["current", "has_current", "points", "updated_at"] {
                dataset.remove(data);
            }
        }
    }
    let bytes = serde_json::to_vec(&canonical(value))?;
    Ok(crate::core::repository_resources::sha256(&bytes))
}

/// Records that `target_id`, as it was in `state`, and the definition of hash `content` are the
/// same. An export (`origin` `None`) leaves the copy where it comes from.
pub fn record_exchange(
    conn: &Connection,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
    origin: Option<&str>,
    content: &str,
    state: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO exchanged_copies
             (kind, target_id, origin, content_sha256, target_fingerprint, exchanged_at)
         VALUES (?1, ?2, coalesce(?3, ''), ?4, ?5, ?6)
         ON CONFLICT (kind, target_id) DO UPDATE SET
             origin = coalesce(?3, origin), content_sha256 = excluded.content_sha256,
             target_fingerprint = excluded.target_fingerprint,
             exchanged_at = excluded.exchanged_at",
        params![
            kind_key(kind)?,
            target_id,
            origin,
            content,
            state,
            chrono::Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Records the import of `bundle`, whose object in `field` is now `target_id`, in its
/// transaction.
pub fn record_import(
    conn: &Connection,
    kind: ProjectRepositoryResourceKind,
    target_id: &str,
    origin: Option<&str>,
    bundle: &serde_json::Value,
) -> Result<()> {
    let state = target_fingerprint(conn, kind, target_id)?
        .ok_or_else(|| anyhow::anyhow!("the imported copy is missing"))?;
    let content = definition_hash(bundle, kind_key(kind)?)?;
    let origin = Some(origin.unwrap_or_default());
    record_exchange(conn, kind, target_id, origin, &content, &state)
}

/// The copy `arrival` is of: by the identity its export carries, whatever its path and its
/// name, and by its path for a bundle already imported.
pub fn known_copy(conn: &Connection, arrival: &Arrival) -> Result<Option<KnownCopy>> {
    use crate::db::resource_identities as identities;
    let (field, kind) = (kind_key(arrival.kind)?, arrival.kind);
    let Some(copy_kind) = copy_kind(kind) else {
        return Ok(None);
    };
    let identity = arrival.bundle[field]["id"].as_str().unwrap_or_default();
    let key = identities::project_key(conn, arrival.project_id)?;
    let mut same = Vec::new();
    if !identity.is_empty() {
        // Back where it was first exported, the object is itself.
        if identities::copy_is_live(conn, copy_kind, identity, arrival.project_id)? {
            same.push(identity.to_string());
        }
        same.extend(identities::copies_of(
            conn,
            &key,
            arrival.project_id,
            copy_kind,
            identity,
        )?);
    }
    let tracked = match (arrival.project_id, arrival.path) {
        (Some(project), Some(path)) => imported_copy(conn, project, path, kind)?
            .filter(|copy| copy.current_fingerprint.is_some()),
        _ => None,
    };
    let mut target = tracked.as_ref().map(|copy| copy.target_id.clone());
    if target.is_none() {
        // Of several copies, the one exchanged last.
        let mut latest: Option<String> = None;
        for id in &same {
            let at = exchange_of(conn, field, id)?.map(|exchange| exchange.at);
            if target.is_none() || at > latest {
                (target, latest) = (Some(id.clone()), at);
            }
        }
    }
    let Some(target_id) = target else {
        return Ok(None);
    };
    let Some(now) = target_fingerprint_or_none(conn, kind, &target_id) else {
        return Ok(None);
    };
    let exchange = exchange_of(conn, field, &target_id)?;
    let then = match &tracked {
        Some(copy) => Some(copy.target_fingerprint.clone()),
        None => exchange.as_ref().map(|e| e.fingerprint.clone()),
    };
    let beside =
        crate::db::bundle_children::targets(conn, &target_id, arrival.bundle, arrival.project_id)?;
    let changed_children: Vec<String> = beside
        .values()
        .filter(|child| child.changed_here)
        .map(|child| child.name.clone())
        .collect();
    let mut children: Vec<_> = beside
        .into_values()
        .map(|child| (child.id, child.now))
        .collect();
    let gone =
        crate::db::bundle_children::dropped(conn, &target_id, arrival.bundle, arrival.project_id)?;
    children.extend(gone.into_iter().map(|(_, child)| (child.id, child.now)));
    let here = arrival.path.unwrap_or_default();
    let content = definition_hash(arrival.bundle, field)?;
    Ok(Some(KnownCopy {
        changed_here: then.is_none_or(|then| moved(&then, &now)) || !changed_children.is_empty(),
        changed_children,
        children,
        file_changed: exchange.as_ref().is_none_or(|e| e.content != content),
        other_origin: exchange
            .as_ref()
            .filter(|e| tracked.is_none() && e.origin != here)
            .map(|e| e.origin.clone()),
        other_identity: !same.contains(&target_id),
        exchanged: exchange.map(|e| e.at).unwrap_or_default(),
        now,
        target_id,
    }))
}

/// The copy an update from `arrival` rewrites, unless it has to be confirmed and was not.
/// `seen`: [`KnownCopy::seen`] as the preview gave it.
pub fn copy_to_update(
    conn: &Connection,
    arrival: &Arrival,
    confirmed: bool,
    seen: Option<&str>,
) -> Result<KnownCopy> {
    let Some(copy) = known_copy(conn, arrival)? else {
        anyhow::bail!(
            "No copy of this export is left in this project: import it as a new one first"
        );
    };
    if seen != Some(copy.seen().as_str()) {
        anyhow::bail!("The copy changed since it was shown: read the import again");
    }
    if !confirmed && copy.to_confirm() {
        let why = if copy.other_identity {
            "This path now holds another object than the one the copy was imported from"
        } else if copy.changed_here {
            "The copy was changed in Kronn since its last import or export"
        } else {
            "The copy comes from another place than this export"
        };
        anyhow::bail!("{why}: confirm to replace it");
    }
    Ok(copy)
}

/// Inside the update's transaction, before it writes anything: the copy to rewrite is still
/// `checked`. One that takes over another object is that one from then on.
pub fn recheck(conn: &Connection, arrival: &Arrival, checked: &KnownCopy) -> Result<()> {
    if known_copy(conn, arrival)?.as_ref() != Some(checked) {
        anyhow::bail!("The copy changed while it was being updated: try again");
    }
    if let Some(kind) = copy_kind(arrival.kind).filter(|_| checked.other_identity) {
        crate::db::resource_identities::forget_copy(conn, kind, &checked.target_id)?;
    }
    Ok(())
}

/// Records the committed bundle (object `bundle_oid`) an import read, inside
/// the import's transaction.
pub fn record_origin(
    conn: &Connection,
    origin: &crate::models::RepositoryBundleOrigin,
    kind: ProjectRepositoryResourceKind,
    import_project_id: Option<&str>,
    target_id: &str,
    bundle_oid: &str,
) -> Result<()> {
    check_origin(conn, origin, kind, import_project_id)?;
    record(
        conn,
        &origin.project_id,
        &origin.path,
        kind,
        target_id,
        bundle_oid,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_sits_in_a_folder_named_like_it() {
        assert_eq!(
            bundle_path_kind("artifacts/reviews/reviews.kronn-artifact.json"),
            Some((ProjectRepositoryResourceKind::Artifact, "reviews"))
        );
        assert_eq!(
            bundle_path_kind("nightly/nightly.kronn-workflow.json"),
            Some((ProjectRepositoryResourceKind::Workflow, "nightly"))
        );
        assert_eq!(
            bundle_path_kind("artifacts/reviews/kronn-artifact.json"),
            Some((ProjectRepositoryResourceKind::Artifact, "reviews"))
        );
        assert_eq!(
            bundle_path_kind("nightly/kronn-workflow.json"),
            Some((ProjectRepositoryResourceKind::Workflow, "nightly"))
        );
        for other in [
            "kronn-artifact.json",
            "reviews/export.json",
            "reviews/kronn-quick-prompt.json",
            "reviews.kronn-artifact.json",
            "artifacts/other/reviews.kronn-artifact.json",
            "artifacts/reviews/reviews.json",
            "/abs/reviews/reviews.kronn-artifact.json",
            "../reviews/reviews.kronn-artifact.json",
            "a//reviews/reviews.kronn-artifact.json",
            "x/.kronn-artifact.json",
            "C:/c/c.kronn-artifact.json",
            "a\\b/b.kronn-artifact.json",
            "r\u{202E}/r\u{202E}.kronn-artifact.json",
            "n\n/n\n.kronn-artifact.json",
            "z\u{200B}/z\u{200B}.kronn-artifact.json",
        ] {
            assert_eq!(bundle_path_kind(other), None, "{other}");
        }
    }
}
