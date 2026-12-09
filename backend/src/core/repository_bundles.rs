//! KT-2202 — export bundles a team commits in its repository, wherever it keeps
//! them: `<folder>/<slug>/<slug>.kronn-artifact.json` (or `.kronn-workflow.json`).
//! They are read from the commit `HEAD` names, never from the working tree: an
//! uncommitted edit, an untracked file, a symlink or a special file placed in
//! the checkout is not a bundle of the repository. A bundle is known by its
//! git object id, so telling whether it moved reads no content at all.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use crate::db::repository_bundles::ImportedCopy;
use crate::models::{
    ProjectRepositoryResourceKind, ProjectRepositoryResourceStatus, RepositoryBundle,
};

/// The import's limit: holds a Page at its 24 MiB HTML guard plus its datasets (#252).
pub const MAX_BUNDLE_BYTES: usize = 64 * 1024 * 1024;
/// Past this many, the rest are not listed: a repository is not a bundle store.
const MAX_BUNDLES: usize = 200;
/// A name is read from a bundle up to this size, and from this many bytes in
/// all per listing; past either, the row shows the slug until a later listing.
const NAME_READ_MAX: u64 = 8 * 1024 * 1024;
const NAME_READ_BUDGET: u64 = 64 * 1024 * 1024;
/// Names kept across listings; a blob never changes under its object id.
const MAX_CACHED: usize = 2048;
/// A declared name past this is cut, like an Artifact title.
const MAX_NAME_CHARS: usize = 200;

pub use crate::db::repository_bundles::bundle_path_kind;

/// A bundle file as the commit holds it.
pub struct FoundBundle {
    pub path: String,
    pub kind: ProjectRepositoryResourceKind,
    pub slug: String,
    pub name: String,
    pub oid: String,
}

/// A regular file of the commit: its path below `root`, object id and size.
struct Committed {
    path: String,
    oid: String,
    size: u64,
}

/// The display name a bundle declares, read without building the whole
/// document: every other field is skipped.
fn declared_name(kind: ProjectRepositoryResourceKind, bytes: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Named {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        name: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Envelope {
        #[serde(default)]
        artifact: Option<Named>,
        #[serde(default)]
        workflow: Option<Named>,
    }
    let envelope: Envelope = serde_json::from_slice(bytes).ok()?;
    let name = match kind {
        ProjectRepositoryResourceKind::Artifact => envelope.artifact?.title,
        _ => envelope.workflow?.name,
    }?;
    // Shown in a row and kept across listings: a short, visible text only.
    let name: String = name
        .chars()
        .filter(|c| !crate::db::repository_bundles::is_invisible(*c))
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// The committed bundle files below `root`, from `git ls-tree HEAD`: regular
/// files only (no symlink, no submodule), within the import's size limit.
fn committed_bundles(root: &Path, only: Option<&str>) -> Vec<Committed> {
    // lane-git-allow: reads the registered project checkout's commit, no worktree.
    let mut command = crate::core::cmd::project_git_cmd();
    command.arg("-C").arg(root).args([
        "--literal-pathspecs",
        "ls-tree",
        "-r",
        "-z",
        "--long",
        "HEAD",
    ]);
    // One literal path instead of the whole tree.
    if let Some(path) = only {
        command.arg("--").arg(path);
    }
    let output = command.output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    output
        .stdout
        .split(|b| *b == 0)
        .filter_map(|raw| std::str::from_utf8(raw).ok())
        .filter_map(parse_tree_line)
        .filter(|entry| bundle_path_kind(&entry.path).is_some())
        .filter(|entry| entry.size <= MAX_BUNDLE_BYTES as u64)
        .collect()
}

/// `<mode> <type> <object> <size>\t<path>`; regular files only.
fn parse_tree_line(line: &str) -> Option<Committed> {
    let (meta, path) = line.split_once('\t')?;
    let mut fields = meta.split_whitespace();
    let (mode, kind, oid, size) = (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next()?,
    );
    if kind != "blob" || !matches!(mode, "100644" | "100755") {
        return None;
    }
    Some(Committed {
        path: path.to_string(),
        oid: oid.to_string(),
        size: size.parse().ok()?,
    })
}

/// The bytes of one committed blob, exactly `size` of them.
fn read_blob(root: &Path, blob: &Committed) -> Option<Vec<u8>> {
    // lane-git-allow: reads the registered project checkout's commit, no worktree.
    let output = crate::core::cmd::project_git_cmd()
        .arg("-C")
        .arg(root)
        .args(["cat-file", "blob", &blob.oid])
        .output()
        .ok()?;
    (output.status.success() && output.stdout.len() as u64 == blob.size).then_some(output.stdout)
}

/// The declared name of each blob already read, by object id and whether it
/// was read as an Artifact (the name is read per kind).
type Names = HashMap<(String, bool), Option<String>>;
static NAMES: LazyLock<Mutex<Names>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Every bundle the commit `HEAD` holds below `root`, by path.
pub fn discover(root: &Path) -> Vec<FoundBundle> {
    let mut found = Vec::new();
    let mut budget = NAME_READ_BUDGET;
    for blob in committed_bundles(root, None) {
        let Some((kind, slug)) = bundle_path_kind(&blob.path) else {
            continue;
        };
        if found.len() == MAX_BUNDLES {
            tracing::warn!("Repository bundles past {MAX_BUNDLES} are not listed");
            break;
        }
        let key = (
            blob.oid.clone(),
            kind == ProjectRepositoryResourceKind::Artifact,
        );
        let cached = NAMES.lock().ok().and_then(|names| names.get(&key).cloned());
        let name = match cached {
            Some(name) => name,
            None if blob.size <= NAME_READ_MAX && blob.size <= budget => {
                budget -= blob.size;
                // A blob that could not be read is tried again next time.
                read_blob(root, &blob).and_then(|bytes| {
                    let name = declared_name(kind, &bytes);
                    if let Ok(mut names) = NAMES.lock() {
                        if names.len() >= MAX_CACHED {
                            names.clear();
                        }
                        names.insert(key, name.clone());
                    }
                    name
                })
            }
            None => None,
        };
        found.push(FoundBundle {
            name: name.unwrap_or_else(|| slug.to_string()),
            slug: slug.to_string(),
            kind,
            oid: blob.oid,
            path: blob.path,
        });
    }
    found
}

/// The committed bytes of the bundle at `path` below `root`.
pub fn read_bundle(root: &Path, path: &str) -> Option<Vec<u8>> {
    bundle_path_kind(path)?;
    let blob = committed_bundles(root, Some(path))
        .into_iter()
        .find(|blob| blob.path == path)?;
    read_blob(root, &blob)
}

/// The object id of the committed bundle at `path`, when `content` is exactly
/// its bytes: an import records the bundle it really read, never a claim.
pub fn committed_oid_of(root: &Path, path: &str, content: &[u8]) -> anyhow::Result<String> {
    let blob = bundle_path_kind(path)
        .and_then(|_| {
            committed_bundles(root, Some(path))
                .into_iter()
                .find(|blob| blob.path == path)
        })
        .ok_or_else(|| {
            anyhow::anyhow!("« {path} » is not a bundle committed in this repository")
        })?;
    if read_blob(root, &blob).as_deref() != Some(content) {
        anyhow::bail!(
            "The repository's « {path} » changed since it was read: open it again from the Repository panel"
        );
    }
    Ok(blob.oid)
}

/// The row of one bundle: repository only until an import made a copy that
/// still exists, then which side moved since that import.
pub fn bundle_row(found: FoundBundle, imported: Option<ImportedCopy>) -> RepositoryBundle {
    let live = imported.filter(|copy| copy.current_fingerprint.is_some());
    let status = match &live {
        None => ProjectRepositoryResourceStatus::RepositoryOnly,
        Some(copy) => {
            let repository_moved = copy.bundle_oid != found.oid;
            let kronn_moved =
                copy.current_fingerprint.as_deref() != Some(copy.target_fingerprint.as_str());
            match (repository_moved, kronn_moved) {
                (false, false) => ProjectRepositoryResourceStatus::UpToDate,
                (true, false) => ProjectRepositoryResourceStatus::RepositoryNewer,
                (false, true) => ProjectRepositoryResourceStatus::KronnNewer,
                (true, true) => ProjectRepositoryResourceStatus::Conflict,
            }
        }
    };
    RepositoryBundle {
        repository_fingerprint: crate::core::repository_resources::fingerprint(&found.oid),
        path: found.path,
        kind: found.kind,
        slug: found.slug,
        name: found.name,
        status,
        target_id: live.as_ref().map(|copy| copy.target_id.clone()),
        imported_at: live.map(|copy| copy.imported_at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(sha: &str) -> FoundBundle {
        FoundBundle {
            path: "a/a.kronn-artifact.json".into(),
            kind: ProjectRepositoryResourceKind::Artifact,
            slug: "a".into(),
            name: "A".into(),
            oid: sha.into(),
        }
    }

    fn copy(sha: &str, recorded: &str, current: Option<&str>) -> Option<ImportedCopy> {
        Some(ImportedCopy {
            target_id: "page".into(),
            bundle_oid: sha.into(),
            target_fingerprint: recorded.into(),
            imported_at: chrono::Utc::now(),
            current_fingerprint: current.map(str::to_string),
        })
    }

    #[test]
    fn a_bundle_name_is_a_string_or_the_slug_shows() {
        let artifact = ProjectRepositoryResourceKind::Artifact;
        let workflow = ProjectRepositoryResourceKind::Workflow;
        let read = |kind, text: &str| declared_name(kind, text.as_bytes());
        assert_eq!(
            read(artifact, r#"{"artifact":{"title":" Board ","html":"<p>"}}"#),
            Some("Board".into())
        );
        assert_eq!(
            read(workflow, r#"{"workflow":{"name":"Nightly","steps":[1,2]}}"#),
            Some("Nightly".into())
        );
        assert_eq!(read(workflow, r#"{"workflow":{"name":{"a":1}}}"#), None);
        assert_eq!(read(artifact, r#"{"workflow":{"name":"Nightly"}}"#), None);
        assert_eq!(read(artifact, r#"{"artifact":{"title":"  "}}"#), None);
        assert_eq!(read(artifact, "not json"), None);
        let long = format!(r#"{{"artifact":{{"title":"{}"}}}}"#, "x".repeat(10_000));
        assert_eq!(
            read(artifact, &long).map(|n| n.chars().count()),
            Some(MAX_NAME_CHARS)
        );
        assert_eq!(
            read(
                workflow,
                "{\"workflow\":{\"name\":\"Night\\u202Ely\\u0007\"}}"
            ),
            Some("Nightly".into())
        );
    }

    #[test]
    fn only_a_regular_committed_file_is_read() {
        let line = |mode: &str, kind: &str| {
            format!("{mode} {kind} abc123     42\ta/a.kronn-artifact.json")
        };
        let entry = parse_tree_line(&line("100644", "blob")).unwrap();
        assert_eq!(
            (entry.path.as_str(), entry.oid.as_str(), entry.size),
            ("a/a.kronn-artifact.json", "abc123", 42)
        );
        assert!(parse_tree_line(&line("100755", "blob")).is_some());
        for (mode, kind) in [("120000", "blob"), ("160000", "commit"), ("040000", "tree")] {
            assert!(
                parse_tree_line(&line(mode, kind)).is_none(),
                "{mode} {kind}"
            );
        }
    }

    #[test]
    fn each_side_that_moved_since_the_import_shows() {
        use ProjectRepositoryResourceStatus as S;
        let cases = [
            (None, S::RepositoryOnly),
            (copy("s1", "r1", None), S::RepositoryOnly),
            (copy("s1", "r1", Some("r1")), S::UpToDate),
            (copy("s0", "r1", Some("r1")), S::RepositoryNewer),
            (copy("s1", "r1", Some("r2")), S::KronnNewer),
            (copy("s0", "r1", Some("r2")), S::Conflict),
        ];
        for (imported, expected) in cases {
            let row = bundle_row(found("s1"), imported);
            assert_eq!(row.status, expected);
            assert_eq!(row.target_id.is_some(), expected != S::RepositoryOnly);
        }
    }
}
