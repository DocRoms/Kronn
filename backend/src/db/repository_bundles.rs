//! KT-2202 — which repository bundle each imported Artifact or workflow came
//! from (`repository_bundle_imports`).

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::ProjectRepositoryResourceKind;

/// What an import recorded of a bundle, and the copy as it is now.
pub struct ImportedCopy {
    pub target_id: String,
    /// The git object id of the committed bundle the import read.
    pub bundle_oid: String,
    pub target_fingerprint: String,
    pub imported_at: chrono::DateTime<chrono::Utc>,
    /// `None` once the copy is gone.
    pub current_fingerprint: Option<String>,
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
/// in a folder named like it, as skills do: `reviews/reviews.kronn-artifact.json`.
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

/// What the copy is made of now, `None` once it is gone. An Artifact is its
/// HTML revision and its title, so publishing its data does not count as a change; a
/// workflow is its definition, without what this Kronn alone decides
/// (enabled, pinned, retention, its project, its dates).
pub(crate) fn target_fingerprint(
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
                crate::core::repository_resources::sha256(format!("{revision}\n{title}").as_bytes())
            })),
        ProjectRepositoryResourceKind::Workflow => {
            let Some(mut workflow) = crate::db::workflows::get_workflow(conn, target_id)? else {
                return Ok(None);
            };
            // Approving a script is reviewing the copy, not changing it; an
            // update clears the approvals anyway (`clear_human_approvals`).
            for step in &mut workflow.steps {
                step.exec_unmodelled_args_approved = None;
                step.exec_approved_by_trust = None;
            }
            let mut value = serde_json::to_value(&workflow)?;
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
             imported_at = excluded.imported_at",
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
    let copy_kind = match kind {
        ProjectRepositoryResourceKind::Artifact => crate::db::resource_identities::CopyKind::Page,
        ProjectRepositoryResourceKind::Workflow => {
            crate::db::resource_identities::CopyKind::Workflow
        }
        ProjectRepositoryResourceKind::Skill
        | ProjectRepositoryResourceKind::QuickPrompt
        | ProjectRepositoryResourceKind::QuickApi
        | ProjectRepositoryResourceKind::QuickExec => return Ok(None),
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

/// The copy an update rewrites, as it was checked. The update's transaction
/// checks again and requires the same state: another update of that copy in
/// between changes its record and its fingerprint, not its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyToUpdate {
    pub target_id: String,
    pub bundle_oid: String,
    pub target_fingerprint: String,
    pub current_fingerprint: String,
}

/// The copy an update from `origin` rewrites: the one its import made, still
/// there, and unchanged in Kronn unless `overwrite` (the person confirmed).
pub fn copy_to_update(
    conn: &Connection,
    origin: &crate::models::RepositoryBundleOrigin,
    kind: ProjectRepositoryResourceKind,
    overwrite: bool,
) -> Result<CopyToUpdate> {
    let Some(copy) = imported_copy(conn, &origin.project_id, &origin.path, kind)? else {
        anyhow::bail!("This bundle was never imported into its project: import it first");
    };
    let Some(current) = copy.current_fingerprint else {
        anyhow::bail!("The copy this bundle was imported as no longer exists: import it again");
    };
    if !overwrite && current != copy.target_fingerprint {
        anyhow::bail!(
            "The copy was changed in Kronn since its import: confirm to replace those changes"
        );
    }
    Ok(CopyToUpdate {
        target_id: copy.target_id,
        bundle_oid: copy.bundle_oid,
        target_fingerprint: copy.target_fingerprint,
        current_fingerprint: current,
    })
}

/// Inside the update's transaction: the copy to rewrite is still `checked`.
pub fn recheck(
    conn: &Connection,
    origin: &crate::models::RepositoryBundleOrigin,
    kind: ProjectRepositoryResourceKind,
    overwrite: bool,
    checked: &CopyToUpdate,
) -> Result<()> {
    if &copy_to_update(conn, origin, kind, overwrite)? != checked {
        anyhow::bail!("The copy changed while it was being updated: try again");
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
        for other in [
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
