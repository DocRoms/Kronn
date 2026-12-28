use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecksumsFile {
    pub audited_at: String,
    pub mappings: Vec<ChecksumMapping>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChecksumMapping {
    pub ai_file: String,
    pub audit_step: usize,
    pub sources: Vec<String>,
    pub checksums: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DriftResult {
    pub audit_date: Option<String>,
    pub stale_sections: Vec<StaleSection>,
    pub fresh_sections: Vec<String>,
    pub total_sections: usize,
    pub sources_state: crate::core::citation_drift::SourcesState,
    pub broken_citations: usize,
    /// Paths a doc's prose names that are gone, no citation fingerprint
    /// covers them (KT-1168). Kept apart from `broken_citations`.
    pub missing_paths: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct StaleSection {
    pub ai_file: String,
    pub audit_step: usize,
    pub changed_sources: Vec<String>,
    /// The gone paths the doc's prose names that no acknowledgement accepted
    /// (KT-1168): shown with the stale block, and the only ones the
    /// acknowledgement from the card accepts.
    pub missing_paths: Vec<crate::core::doc_relevance::VanishedPaths>,
}

/// Compute the SHA-256 hex digest of a file. Returns None if the file cannot be read.
pub fn compute_sha256(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    Some(sha256_of_bytes(&data))
}

/// The SHA-256 of the first `limit` bytes of a regular file, read in chunks
/// (memory stays bounded, whatever the file's size). `None` when it cannot be
/// opened or read.
fn sha256_of_file(path: &Path, limit: u64) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?.take(limit);
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => hasher.update(&chunk[..read]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect(),
    )
}

/// The largest file the fingerprint reads whole. A larger one (a sparse file an
/// agent left, a media file) is recorded by its size and the hash of its first
/// bytes: reading it all could take hours, and its time differs per clone.
pub const FINGERPRINT_CONTENT_MAX: u64 = 64 * 1024 * 1024;

/// The largest root agent context file read as text.
const ROOT_AGENT_FILE_MAX: u64 = 4 * 1024 * 1024;

/// The text of `path` when it is (or links to) a regular file of at most
/// [`ROOT_AGENT_FILE_MAX`] bytes: a link to a FIFO or a device is never opened.
fn read_small_text(path: &Path) -> Option<String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > ROOT_AGENT_FILE_MAX {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(ROOT_AGENT_FILE_MAX)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

pub use crate::core::content_hash::sha256_of_bytes;

/// Expand a glob-like pattern within a directory, returning matching (relative, absolute) pairs.
fn expand_glob(project_path: &Path, pattern: &str) -> Vec<(String, PathBuf)> {
    // Split pattern into directory prefix and file glob part
    let pattern_path = Path::new(pattern);
    let parent = pattern_path.parent().unwrap_or(Path::new(""));
    let file_pattern = pattern_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();

    let search_dir = project_path.join(parent);
    let entries = match std::fs::read_dir(&search_dir) {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };

    let mut results = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if matches_simple_glob(&file_pattern, &name) {
            let rel = if parent.as_os_str().is_empty() {
                name.clone()
            } else {
                format!("{}/{}", parent.display(), name)
            };
            results.push((rel, entry.path()));
        }
    }
    results.sort_by(|a, b| a.0.cmp(&b.0));
    results
}

/// Simple glob matching: only supports `*` as a wildcard that matches any sequence of characters.
pub fn matches_simple_glob(pattern: &str, name: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    if !pattern.contains('*') {
        return pattern == name;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 2 {
        let prefix = parts[0];
        let suffix = parts[1];
        return name.starts_with(prefix)
            && name.ends_with(suffix)
            && name.len() >= prefix.len() + suffix.len();
    }
    // Fallback: exact match
    pattern == name
}

/// Root agent-context files the audit writes into. The four
/// [`crate::core::root_agent_files::KRONN_ROOT_AGENT_FILES`] carry the
/// managed-block contract (user content around the block preserved
/// byte-identical); the other three are template-rendered at install and
/// carry a regenerated `KRONN:FACTS` region. NONE of them is excluded from
/// the fingerprint — they are hashed with the Kronn-managed regions
/// stripped, so user-authored rules in them DO count as source while Kronn's
/// own (re)generation does not.
const ROOT_AGENT_CONTEXT_FILES: &[&str] = &[
    "CLAUDE.md",
    ".cursorrules",
    ".windsurfrules",
    ".clinerules",
    "AGENTS.md",
    "GEMINI.md",
    ".github/copilot-instructions.md",
];

/// Paths Kronn itself generates wholesale — excluded from the source-tree
/// fingerprint (`__GIT_SOURCE_TREE__`) so committing an audit's own output
/// does NOT count as a source change and self-inflict drift (F27). Tight on
/// purpose: only the DETECTED docs dir (a project whose `ai/` is real source
/// keeps it counted when its docs live in `docs/`) and the `.kronn` state
/// files. Root agent files are NOT here — they get normalized hashing.
pub fn is_kronn_generated_path(path: &str, docs_dir_rel: &str) -> bool {
    (!docs_dir_rel.is_empty()
        && (path == docs_dir_rel || path.starts_with(&format!("{docs_dir_rel}/"))))
        || path == ".kronn.json"
        || path == ".kronn.lock"
        || path.starts_with(".kronn/")
        || is_kronn_write_temp(path)
}

/// The temp sibling of a Kronn atomic write, present only until its rename:
/// `mcp_scanner::write_atomic_temp` and `root_agent_files::atomic_write` names.
pub fn is_kronn_write_temp(path: &str) -> bool {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    // `.{file_name}.kronn.tmp` sits beside a root agent file only.
    let root_agent_temp = name
        .strip_prefix('.')
        .and_then(|n| n.strip_suffix(".kronn.tmp"))
        .is_some_and(|target| {
            let target = if dir.is_empty() {
                target.to_string()
            } else {
                format!("{dir}/{target}")
            };
            ROOT_AGENT_CONTEXT_FILES.contains(&target.as_str())
        });
    root_agent_temp
        || name
            .strip_suffix(".tmp")
            .and_then(|stem| stem.rsplit_once(".kronn-"))
            .is_some_and(|(_, id)| uuid::Uuid::parse_str(id).is_ok())
}

/// Strip the Kronn-managed regions from a root agent file: the
/// `KRONN-MANAGED-BLOCK` (prepended by `root_agent_files::inject_or_update`)
/// and the `KRONN:FACTS` region (regenerated by each audit). What remains is
/// user-owned content — the part that must count as source.
pub fn strip_kronn_regions(content: &str) -> String {
    let mut out = content.to_string();
    for (start, end) in [
        (
            crate::core::root_agent_files::KRONN_BLOCK_START,
            crate::core::root_agent_files::KRONN_BLOCK_END,
        ),
        ("<!-- KRONN:FACTS", "<!-- END KRONN:FACTS -->"),
    ] {
        while let Some(s) = out.find(start) {
            let Some(e) = out[s..].find(end).map(|rel| s + rel + end.len()) else {
                break;
            };
            out.replace_range(s..e, "");
        }
    }
    out
}

/// Turn raw path bytes into an OS path component. Unix filenames are
/// arbitrary bytes; a lossy round-trip would point at a DIFFERENT file.
#[cfg(unix)]
fn os_path_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(bytes).to_os_string()
}
#[cfg(not(unix))]
fn os_path_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// Fingerprint the SOURCE as the audit actually saw it — the WORKTREE, not
/// HEAD: an uncommitted edit to a tracked file must flag drift (the audit
/// read the worktree), and committing unchanged content must NOT (records
/// are content-derived, so add/commit is a no-op on the print). A SHA-256
/// over, per non-excluded path (tracked ∪ untracked-non-ignored):
///   - regular file → `<f|x> <sha256(content)> <path>` (exec bit counts),
///   - symlink → `l <sha256(target)> <path>`,
///   - directory entry (submodule) → `gitlink <path>`.
///
/// Plus a normalized entry for each root agent file (Kronn regions
/// stripped; empty remainder contributes nothing — the audit CREATING a
/// pure-redirector file doesn't move the print, user rules added to it do).
///
/// Subsumes the old `__GIT_HEAD__` (drifted on EVERY commit, incl.
/// docs-only) and `__GIT_LS_FILES__` (drifted when a generated doc became
/// tracked) — the two F27 culprits. All path handling is raw bytes
/// (newlines/non-UTF-8 legal on Unix); records are NUL-joined into the
/// hasher (NUL cannot appear in a path). Returns None when git is
/// unavailable (no repo): the section simply isn't tracked.
fn manifest_record_path(record: &[u8]) -> &[u8] {
    if let Some(path) = record.strip_prefix(b"deleted ") {
        return path;
    }
    if let Some(path) = record.strip_prefix(b"gitlink ") {
        return path;
    }
    if record.starts_with(b"normalized:") {
        return record
            .splitn(2, |byte| *byte == b' ')
            .nth(1)
            .unwrap_or_default();
    }
    record
        .splitn(3, |byte| *byte == b' ')
        .nth(2)
        .unwrap_or_default()
}

fn trace_source_tree_manifest(observation: &str, records: &[Vec<u8>], fingerprint: &str) {
    if crate::core::child_env::var("KRONN_F27_MANIFEST")
        .ok()
        .as_deref()
        != Some("1")
    {
        return;
    }
    // Opaque, per-process salt: a logged per-file digest must not become an
    // offline oracle for low-entropy secrets accidentally left unignored.
    // The salt is deliberately never logged; tags remain comparable only
    // inside this backend process, which is all the diagnostic needs.
    static SALT: OnceLock<[u8; 16]> = OnceLock::new();
    let salt = SALT.get_or_init(|| *uuid::Uuid::new_v4().as_bytes());
    tracing::info!(
        target: "kronn::f27_manifest",
        observation,
        record_count = records.len(),
        fingerprint,
        "F27 source-tree manifest"
    );
    for record in records {
        let mut hasher = Sha256::new();
        hasher.update(salt);
        hasher.update(record);
        let opaque_tag: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        tracing::info!(
            target: "kronn::f27_manifest",
            observation,
            path = %String::from_utf8_lossy(manifest_record_path(record)),
            opaque_tag,
            "F27 source-tree record"
        );
    }
}

fn git_source_tree_fingerprint_observed(
    project_path: &Path,
    observation: Option<&str>,
) -> Option<String> {
    git_source_tree_fingerprint_with(project_path, observation, || {})
}

/// `after_listing` runs between the git listing and the reads of the files it
/// named; production passes a no-op, the interleaving tests a concurrent write.
pub fn git_source_tree_fingerprint_with(
    project_path: &Path,
    observation: Option<&str>,
    after_listing: impl FnOnce(),
) -> Option<String> {
    // Relative to the project, not the folder's last name: a nested folder
    // (`docs/kronn`) must exclude its own `checksums.json`, and a root
    // `kronn/` folder of the project stays source.
    let docs_dir_rel = crate::core::docs_location::resolution(project_path)
        .relative(project_path)
        .unwrap_or_default();
    let tracked = run_git_bytes(project_path, &["ls-files", "-z"])?;
    let untracked = run_git_bytes(
        project_path,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )
    .unwrap_or_default();

    let tracked_paths: std::collections::HashSet<&[u8]> = tracked
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .collect();
    let mut paths: std::collections::BTreeSet<Vec<u8>> = std::collections::BTreeSet::new();
    for listing in [&tracked, &untracked] {
        for p in listing.split(|&b| b == 0).filter(|p| !p.is_empty()) {
            paths.insert(p.to_vec());
        }
    }
    after_listing();

    let mut kept: Vec<Vec<u8>> = Vec::new();
    for path_bytes in &paths {
        // Exclusions are defined on ASCII names — a non-UTF-8 path can never
        // match one, so it is always source and stays counted verbatim.
        if let Ok(path) = std::str::from_utf8(path_bytes) {
            if is_kronn_generated_path(path, &docs_dir_rel)
                || ROOT_AGENT_CONTEXT_FILES.contains(&path)
            {
                continue;
            }
        }
        let full = project_path.join(os_path_from_bytes(path_bytes));
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            // A tracked file deleted from the worktree is a source change; an
            // untracked one gone since the listing never was part of the tree.
            if !tracked_paths.contains(path_bytes.as_slice()) {
                continue;
            }
            let mut record = b"deleted ".to_vec();
            record.extend_from_slice(path_bytes);
            kept.push(record);
            continue;
        };
        let record_head: String = if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&full)
                .map(|t| t.into_os_string())
                .unwrap_or_default();
            #[cfg(unix)]
            let target_bytes = {
                use std::os::unix::ffi::OsStrExt;
                target.as_os_str().as_bytes().to_vec()
            };
            #[cfg(not(unix))]
            let target_bytes = target.to_string_lossy().into_owned().into_bytes();
            format!("l {}", sha256_of_bytes(&target_bytes))
        } else if meta.is_dir() {
            // A directory in ls-files output is a gitlink (submodule) —
            // presence tracked, inner content out of scope.
            "gitlink".to_string()
        } else if !meta.is_file() {
            // A FIFO, socket or device an agent left at a tracked path: never
            // opened (a FIFO blocks the open, a device never ends).
            "special".to_string()
        } else if meta.len() > FINGERPRINT_CONTENT_MAX {
            let Some(head_hash) = sha256_of_file(&full, FINGERPRINT_CONTENT_MAX) else {
                continue;
            };
            format!("large {} {head_hash}", meta.len())
        } else {
            let Some(content_hash) = sha256_of_file(&full, u64::MAX) else {
                continue;
            };
            #[cfg(unix)]
            let exec = {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let exec = false;
            format!("{} {}", if exec { "x" } else { "f" }, content_hash)
        };
        let mut record = record_head.into_bytes();
        record.push(b' ');
        record.extend_from_slice(path_bytes);
        kept.push(record);
    }
    for &agent_file in ROOT_AGENT_CONTEXT_FILES {
        let Some(content) = read_small_text(&project_path.join(agent_file)) else {
            continue;
        };
        let user_part = strip_kronn_regions(&content);
        if user_part.trim().is_empty() {
            continue;
        }
        kept.push(
            format!(
                "normalized:{} {agent_file}",
                sha256_of_bytes(user_part.as_bytes())
            )
            .into_bytes(),
        );
    }
    kept.sort();
    let mut hasher = Sha256::new();
    for (i, record) in kept.iter().enumerate() {
        if i > 0 {
            hasher.update([0u8]);
        }
        hasher.update(record);
    }
    let fingerprint: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect();
    if let Some(label) = observation {
        trace_source_tree_manifest(label, &kept, &fingerprint);
    }
    Some(fingerprint)
}

pub fn git_source_tree_fingerprint(project_path: &Path) -> Option<String> {
    // The env gate inside the tracer keeps production silent. When enabled
    // for an investigative run, ordinary drift checks must emit a comparable
    // manifest too — baseline-only instrumentation cannot identify the later
    // divergent record.
    git_source_tree_fingerprint_observed(project_path, Some("runtime-check"))
}

/// Run a git command returning RAW stdout bytes. Needed where output can
/// carry arbitrary path bytes (`ls-tree -z`): a lossy UTF-8 pass would
/// silently alter non-UTF-8 names. Returns None on failure.
///
/// KT-1595: the baseline is taken right after an agent ran in the project: no
/// program its configuration names (fsmonitor, filters) runs, and a blocking
/// configuration fails the call in bounded time.
fn run_git_bytes(project_path: &Path, args: &[&str]) -> Option<Vec<u8>> {
    crate::core::lane_git::git_output_without_drivers(project_path, args, &[])
}

/// Run a git command in the given directory, returning stdout trimmed. Returns None on failure.
fn run_git(project_path: &Path, args: &[&str]) -> Option<String> {
    run_git_bytes(project_path, args).map(|out| String::from_utf8_lossy(&out).trim().to_string())
}

const SOURCE_TREE_QUIET_PERIOD: Duration = Duration::from_millis(250);

fn stable_source_tree_fingerprint_with_between<F>(
    project_path: &Path,
    between_reads: F,
) -> Result<Option<String>, String>
where
    F: FnOnce(),
{
    let first = git_source_tree_fingerprint_observed(project_path, Some("quiescence-first"));
    between_reads();
    let second = git_source_tree_fingerprint_observed(project_path, Some("quiescence-second"));
    match (first, second) {
        (Some(a), Some(b)) if a == b => Ok(Some(a)),
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(
            "source-tree fingerprint changed during quiescence window; baseline not frozen"
                .to_string(),
        ),
        _ => {
            Err("source-tree fingerprint availability changed during quiescence window".to_string())
        }
    }
}

/// The checked-out commit and branch, each `None` outside git (or detached
/// for the branch).
pub fn git_head_and_branch(project_path: &Path) -> (Option<String>, Option<String>) {
    let head = run_git(project_path, &["rev-parse", "HEAD"]).filter(|s| !s.is_empty());
    let branch = run_git(project_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .filter(|s| !s.is_empty() && s != "HEAD");
    (head, branch)
}

/// Freeze a source-tree fingerprint only after a bounded quiet period. This
/// is a fail-closed guard, not a claim about the root cause of any particular
/// drift incident.
pub fn stable_source_tree_fingerprint(project_path: &Path) -> Result<Option<String>, String> {
    stable_source_tree_fingerprint_with_between(project_path, || {
        std::thread::sleep(SOURCE_TREE_QUIET_PERIOD);
    })
}

#[cfg(any(test, feature = "test-support"))]
pub fn stable_source_tree_fingerprint_test_hook<F>(
    project_path: &Path,
    between_reads: F,
) -> Result<Option<String>, String>
where
    F: FnOnce(),
{
    stable_source_tree_fingerprint_with_between(project_path, between_reads)
}

/// Compute checksums for a set of source patterns relative to the project root.
///
/// Special patterns:
/// - `__GIT_SOURCE_TREE__`: F27 fingerprint of the current source worktree
///   (content + structure), excluding Kronn outputs — the preferred whole-
///   repo signal.
/// - `__GIT_HEAD__` / `__GIT_LS_FILES__`: legacy whole-repo sentinels, kept
///   for back-compat with pre-F27 baselines (they self-drift on Kronn's own
///   commits — new steps should use `__GIT_SOURCE_TREE__`).
/// - Patterns containing `*`: expanded as simple directory globs.
/// - Everything else: treated as a plain file path.
pub fn compute_step_checksums(project_path: &Path, patterns: &[&str]) -> BTreeMap<String, String> {
    compute_step_checksums_impl(project_path, patterns, None)
}

/// Compute a mapping while reusing the already-quiesced whole-tree snapshot.
/// `None` means the project is not a Git repository and the sentinel is
/// intentionally omitted; it never triggers another repository scan.
pub fn compute_step_checksums_from_snapshot(
    project_path: &Path,
    patterns: &[&str],
    source_tree_fingerprint: Option<&str>,
) -> BTreeMap<String, String> {
    compute_step_checksums_impl(project_path, patterns, Some(source_tree_fingerprint))
}

fn compute_step_checksums_impl(
    project_path: &Path,
    patterns: &[&str],
    source_tree_override: Option<Option<&str>>,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();

    for &pattern in patterns {
        match pattern {
            "__GIT_SOURCE_TREE__" => {
                // F27 — content+structure fingerprint of the source tree,
                // excluding Kronn outputs. Preferred over the two sentinels
                // below (kept only for back-compat with pre-F27 baselines).
                let fingerprint = match source_tree_override {
                    Some(fixed) => fixed.map(str::to_string),
                    None => git_source_tree_fingerprint(project_path),
                };
                if let Some(fp) = fingerprint {
                    map.insert("__GIT_SOURCE_TREE__".to_string(), fp);
                }
            }
            "__GIT_HEAD__" => {
                if let Some(hash) = run_git(project_path, &["rev-parse", "HEAD"]) {
                    map.insert("__GIT_HEAD__".to_string(), hash);
                }
            }
            "__GIT_LS_FILES__" => {
                if let Some(files_output) = run_git(project_path, &["ls-files"]) {
                    let mut lines: Vec<&str> = files_output.lines().collect();
                    lines.sort();
                    let sorted = lines.join("\n");
                    let mut hasher = Sha256::new();
                    hasher.update(sorted.as_bytes());
                    // sha2 0.11 — see compute_sha256 above for context.
                    let digest: String = hasher
                        .finalize()
                        .iter()
                        .map(|b| format!("{:02x}", b))
                        .collect();
                    map.insert("__GIT_LS_FILES__".to_string(), digest);
                }
            }
            p if p.contains('*') => {
                for (rel, abs) in expand_glob(project_path, p) {
                    if let Some(hash) = compute_sha256(&abs) {
                        map.insert(rel, hash);
                    }
                }
            }
            _ => {
                let full = project_path.join(pattern);
                if let Some(hash) = compute_sha256(&full) {
                    map.insert(pattern.to_string(), hash);
                }
            }
        }
    }

    map
}

/// One digest over everything an audit step reads: changes when any of its
/// sources changes, appears or disappears (KT-1292).
pub fn step_sources_fingerprint(project_path: &Path, patterns: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for (key, hash) in compute_step_checksums(project_path, patterns) {
        hasher.update(key.as_bytes());
        hasher.update([0]);
        hasher.update(hash.as_bytes());
        hasher.update(b"\n");
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Write a `checksums.json` to the project's docs folder (post-pivot
/// `docs/`, legacy `ai/`). Path-agnostic via `detect_docs_dir`.
/// `rewritten_docs`: the docs a step of the run proved it rewrote.
pub fn write_checksums_file(
    project_path: &Path,
    mappings: &[ChecksumMapping],
    rewritten_docs: &[String],
) -> Result<(), String> {
    publish_checksums_file(project_path, mappings)?;
    record_citations_after_audit(project_path, rewritten_docs);
    Ok(())
}

/// A new baseline also re-fingerprints the citations of the docs the run
/// rewrote. Best effort: a stale `citations.json` reads as "to re-verify",
/// never as clean.
fn record_citations_after_audit(project_path: &Path, rewritten_docs: &[String]) {
    if let Err(e) = crate::core::citation_drift::record_after_audit(project_path, rewritten_docs) {
        tracing::warn!("Citation fingerprints not refreshed after the audit: {e}");
    }
}

pub fn publish_checksums_file(
    project_path: &Path,
    mappings: &[ChecksumMapping],
) -> Result<(PathBuf, Vec<u8>), String> {
    let docs_dir = crate::core::scanner::detect_docs_dir(project_path);
    // Every write of the baseline goes through the rooted primitive (KT-1595):
    // it is published right after an agent ran, which may have left a link
    // where the docs folder was.
    crate::core::fs_guard::guarded_create_dir_all(project_path, &docs_dir)
        .map_err(|e| format!("Failed to create {} dir: {e}", docs_dir.display()))?;

    let file = ChecksumsFile {
        audited_at: chrono::Utc::now().to_rfc3339(),
        mappings: mappings.to_vec(),
    };

    let json =
        serde_json::to_vec_pretty(&file).map_err(|e| format!("JSON serialize error: {e}"))?;

    // Atomic sibling-temp + rename (Codex lot-2 #4): a direct fs::write
    // that fails mid-stream truncates the manifest — read_checksums_file
    // then returns None and the whole drift scope silently DISAPPEARS
    // instead of staying stale. On any failure here the previous valid
    // manifest stays byte-intact.
    let path = docs_dir.join("checksums.json");
    crate::core::fs_guard::guarded_replace(project_path, &path, &json)?;

    Ok((path, json))
}

fn restore_checksums_bytes(
    root: &Path,
    path: &Path,
    previous: Option<&[u8]>,
    published: &[u8],
) -> Result<(), String> {
    let current = crate::core::fs_guard::guarded_read(root, path)
        .map_err(|e| e.to_string())
        .and_then(|read| read.ok_or_else(|| "no such file".to_string()))
        .map_err(|e| {
            format!(
                "Failed to verify published checksum baseline {}: {e}",
                path.display()
            )
        })?;
    if current != published {
        return Err(format!(
            "checksum baseline {} changed concurrently after publication; refusing to overwrite or delete it",
            path.display()
        ));
    }
    match previous {
        Some(bytes) => crate::core::fs_guard::guarded_replace(root, path, bytes).map_err(|e| {
            format!(
                "Failed to restore previous checksum baseline {}: {e}",
                path.display()
            )
        }),
        None => match crate::core::fs_guard::guarded_remove_file(root, path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "Failed to remove newly-published checksum baseline {}: {e}",
                path.display()
            )),
        },
    }
}

fn write_checksums_file_fail_closed_with_after<F>(
    project_path: &Path,
    mappings: &[ChecksumMapping],
    expected_source_tree: Option<&str>,
    rewritten_docs: &[String],
    after_publish: F,
) -> Result<(), String>
where
    F: FnOnce(),
{
    let before_publish = git_source_tree_fingerprint_observed(project_path, Some("pre-publish"));
    if before_publish.as_deref() != expected_source_tree {
        return Err("source tree changed before checksum baseline publication".to_string());
    }

    let path = crate::core::scanner::detect_docs_dir(project_path).join("checksums.json");
    let previous = match crate::core::fs_guard::guarded_read(project_path, &path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return Err(format!(
                "Could not preserve previous checksum baseline {}: {e}",
                path.display()
            ))
        }
    };

    let (published_path, published) = publish_checksums_file(project_path, mappings)?;
    debug_assert_eq!(published_path, path);
    after_publish();
    let after = git_source_tree_fingerprint_observed(project_path, Some("post-publish"));
    if after.as_deref() != expected_source_tree {
        let rollback =
            restore_checksums_bytes(project_path, &path, previous.as_deref(), &published);
        return match rollback {
            Ok(()) => Err("source tree changed during checksum baseline publication; previous baseline restored".to_string()),
            Err(rollback_error) => Err(format!(
                "source tree changed during checksum baseline publication AND rollback failed: {rollback_error}"
            )),
        };
    }
    record_citations_after_audit(project_path, rewritten_docs);
    Ok(())
}

/// Publish a baseline only while the source tree still matches the stable
/// snapshot, then wait through one more quiet window and roll back on drift.
pub fn write_checksums_file_fail_closed(
    project_path: &Path,
    mappings: &[ChecksumMapping],
    expected_source_tree: Option<&str>,
    rewritten_docs: &[String],
) -> Result<(), String> {
    write_checksums_file_fail_closed_with_after(
        project_path,
        mappings,
        expected_source_tree,
        rewritten_docs,
        || std::thread::sleep(SOURCE_TREE_QUIET_PERIOD),
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn write_checksums_file_fail_closed_test_hook<F>(
    project_path: &Path,
    mappings: &[ChecksumMapping],
    expected_source_tree: Option<&str>,
    after_publish: F,
) -> Result<(), String>
where
    F: FnOnce(),
{
    write_checksums_file_fail_closed_with_after(
        project_path,
        mappings,
        expected_source_tree,
        &[],
        after_publish,
    )
}

/// Read and parse the checksums file. Returns None if missing or malformed.
/// Path-agnostic via `detect_docs_dir` (handles `docs/`, `doc/`, `ai/`).
pub fn read_checksums_file(project_path: &Path) -> Option<ChecksumsFile> {
    let path = crate::core::scanner::detect_docs_dir(project_path).join("checksums.json");
    let data = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&data).ok()
}

/// Strict read: distinguishes a legitimately-missing manifest (`Ok(None)`)
/// from an unreadable/malformed one (`Err`). The partial pipeline must
/// refuse to run over a manifest it cannot read — treating a corrupt file
/// as "no baseline" would merge into an empty list and silently drop every
/// mapping outside the refreshed scope.
pub fn read_checksums_file_strict(project_path: &Path) -> Result<Option<ChecksumsFile>, String> {
    let path = crate::core::scanner::detect_docs_dir(project_path).join("checksums.json");
    let data = match std::fs::read_to_string(&path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(format!(
                "checksums manifest unreadable ({}): {e}",
                path.display()
            ))
        }
    };
    serde_json::from_str(&data)
        .map(Some)
        .map_err(|e| format!("checksums manifest malformed ({}): {e}", path.display()))
}

/// The `ai_file` of every section of the drift baseline.
pub(crate) fn baseline_ai_files(project_path: &Path) -> BTreeSet<String> {
    read_checksums_file(project_path)
        .map(|f| f.mappings.into_iter().map(|m| m.ai_file).collect())
        .unwrap_or_default()
}

/// « Vérifié, inchangé » on stale sections: their mappings are recomputed from
/// the current sources. The docs and the audit date stay as they are.
pub(crate) fn acknowledge_sections(project_path: &Path, ai_files: &[String]) -> Result<(), String> {
    if ai_files.is_empty() {
        return Err("no section to acknowledge".into());
    }
    let mut file = read_checksums_file_strict(project_path)?
        .ok_or_else(|| "no drift baseline: run the audit first".to_string())?;
    for ai_file in ai_files {
        let mut found = false;
        for mapping in file.mappings.iter_mut().filter(|m| &m.ai_file == ai_file) {
            let patterns: Vec<&str> = mapping.sources.iter().map(String::as_str).collect();
            mapping.checksums = compute_step_checksums(project_path, &patterns);
            found = true;
        }
        if !found {
            return Err(format!(
                "`{ai_file}` is not a section of the drift baseline"
            ));
        }
    }
    let json =
        serde_json::to_vec_pretty(&file).map_err(|e| format!("JSON serialize error: {e}"))?;
    let path = crate::core::scanner::detect_docs_dir(project_path).join("checksums.json");
    crate::core::fs_guard::guarded_replace(project_path, &path, &json)?;
    // The cache keys on the manifest mtime, which a same-second rewrite may keep.
    DRIFT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(project_path);
    Ok(())
}

/// « Vérifié, inchangé » from the project card. The checks judge every doc,
/// recorded or not: a doc added since the validation is acknowledged by its
/// citations and prose paths alone, or it would stay "to re-verify" with no
/// way to clear it. A section of the drift baseline also has its mappings
/// recomputed. A gone path the prose names is accepted only when `shown` lists
/// it for its section: the human accepts what was displayed, nothing else.
pub fn acknowledge_stale(
    project_path: &Path,
    sections: &[String],
    shown: &crate::core::citation_drift::ShownPaths,
) -> Result<(), String> {
    let baseline = baseline_ai_files(project_path);
    let (known, added): (Vec<String>, Vec<String>) =
        sections.iter().cloned().partition(|s| baseline.contains(s));
    if known.is_empty() && added.is_empty() {
        return Err("no section to acknowledge".into());
    }
    if !known.is_empty() {
        acknowledge_sections(project_path, &known)?;
        crate::core::citation_drift::acknowledge_docs(project_path, &known, shown)?;
    }
    let none = BTreeMap::new();
    for doc in &added {
        crate::core::citation_drift::acknowledge_accepting(
            project_path,
            doc,
            Some(shown.get(doc).unwrap_or(&none)),
        )?;
    }
    DRIFT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(project_path);
    Ok(())
}

/// Check whether any audited sources have drifted since the last checksums were recorded.
pub fn check_drift(project_path: &Path) -> DriftResult {
    let citations = crate::core::citation_drift::check(project_path);
    // KT-1168 — the badge also weighs the relevance of each section: prose
    // naming a path that is gone needs a re-check though no citation broke.
    let relevance = crate::core::doc_relevance::analyze(project_path, &citations);
    drift_from_reports(
        project_path,
        &citations,
        &relevance,
        read_checksums_file(project_path),
    )
}

/// Project the shared citation and relevance checks onto the checksum mappings.
pub fn drift_from_reports(
    project_path: &Path,
    citations: &crate::core::citation_drift::CitationDriftReport,
    relevance: &crate::core::doc_relevance::RelevanceReport,
    baseline: Option<ChecksumsFile>,
) -> DriftResult {
    let sources_state = crate::core::citation_drift::escalate_partial(
        project_path,
        relevance.escalate(citations.sources_state),
    );
    let broken_citations = citations.broken_count;
    let missing_paths = relevance.counts.prose_missing;
    let checksums_file = match baseline {
        Some(f) => f,
        None => {
            return DriftResult {
                audit_date: None,
                stale_sections: Vec::new(),
                fresh_sections: Vec::new(),
                total_sections: 0,
                sources_state,
                broken_citations,
                missing_paths,
            };
        }
    };

    let mut stale_sections = Vec::new();
    let mut fresh_sections = Vec::new();
    let source_tree_snapshot = checksums_file
        .mappings
        .iter()
        .filter(|mapping| citations.section(&mapping.ai_file).is_none())
        .any(|mapping| {
            mapping
                .sources
                .iter()
                .any(|source| source == "__GIT_SOURCE_TREE__")
        })
        .then(|| git_source_tree_fingerprint(project_path));

    for mapping in &checksums_file.mappings {
        // A section with recorded citations is judged by its cited lines only:
        // a commit elsewhere in the tree no longer makes it stale.
        if let Some(section) = citations.section(&mapping.ai_file) {
            if section.stale {
                stale_sections.push(StaleSection {
                    ai_file: mapping.ai_file.clone(),
                    audit_step: mapping.audit_step,
                    changed_sources: crate::core::citation_drift::changed_sources(section),
                    missing_paths: crate::core::doc_relevance::vanished_paths(
                        project_path,
                        &mapping.ai_file,
                    ),
                });
            } else {
                fresh_sections.push(format!("{}#step{}", mapping.ai_file, mapping.audit_step));
            }
            continue;
        }
        let patterns: Vec<&str> = mapping.sources.iter().map(|s| s.as_str()).collect();
        let current = match &source_tree_snapshot {
            Some(snapshot) => {
                compute_step_checksums_from_snapshot(project_path, &patterns, snapshot.as_deref())
            }
            None => compute_step_checksums(project_path, &patterns),
        };

        let mut changed_sources = Vec::new();

        // Check for changed or disappeared files
        for (key, old_hash) in &mapping.checksums {
            match current.get(key) {
                Some(new_hash) if new_hash != old_hash => {
                    changed_sources.push(key.clone());
                }
                None => {
                    changed_sources.push(format!("{} (deleted)", key));
                }
                _ => {}
            }
        }

        // Check for new files
        for key in current.keys() {
            if !mapping.checksums.contains_key(key) {
                changed_sources.push(format!("{} (new)", key));
            }
        }

        if changed_sources.is_empty() {
            fresh_sections.push(format!("{}#step{}", mapping.ai_file, mapping.audit_step));
        } else {
            stale_sections.push(StaleSection {
                ai_file: mapping.ai_file.clone(),
                audit_step: mapping.audit_step,
                missing_paths: crate::core::doc_relevance::vanished_paths(
                    project_path,
                    &mapping.ai_file,
                ),
                changed_sources,
            });
        }
    }

    let total = checksums_file.mappings.len();

    DriftResult {
        audit_date: Some(checksums_file.audited_at),
        stale_sections,
        fresh_sections,
        total_sections: total,
        sources_state,
        broken_citations,
        missing_paths,
    }
}

/// KT-1357 — `doc#stepN` of every section the baseline maps to the whole source
/// tree and whose tree fingerprint is exactly the one recorded, with no cited line
/// gone stale. Unlike [`check_drift`], a section with citations is not judged by
/// its cited lines alone: a refresh may skip the agent only when nothing it
/// reads (the tree) differs from the last run's input.
pub fn unchanged_tree_sections(project_path: &Path) -> BTreeSet<String> {
    let Some(file) = read_checksums_file(project_path) else {
        return BTreeSet::new();
    };
    let tree_mappings: Vec<_> = file
        .mappings
        .iter()
        .filter(|mapping| {
            mapping
                .sources
                .iter()
                .any(|source| source == "__GIT_SOURCE_TREE__")
        })
        .collect();
    if tree_mappings.is_empty() {
        return BTreeSet::new();
    }
    let Some(fingerprint) = git_source_tree_fingerprint(project_path) else {
        return BTreeSet::new();
    };
    let citations = crate::core::citation_drift::check(project_path);
    tree_mappings
        .into_iter()
        .filter(|mapping| {
            mapping.checksums.get("__GIT_SOURCE_TREE__") == Some(&fingerprint)
                && !citations
                    .section(&mapping.ai_file)
                    .is_some_and(|section| section.stale)
        })
        .map(|mapping| format!("{}#step{}", mapping.ai_file, mapping.audit_step))
        .collect()
}

/// Only GETs reuse these views. The final document baseline comes from the
/// database and is applied by the caller on each request.
pub struct AuditViews {
    pub drift: DriftResult,
    pub plan: crate::models::RevalidationPlan,
}

struct CachedDrift {
    stamp: u64,
    computed: Instant,
    used: Instant,
    result: std::sync::Arc<AuditViews>,
}

// Git does not list ignored sources or the files inside submodules. Bound
// staleness even for a project that is opened frequently (KT-2718).
const MAX_VIEW_AGE: Duration = Duration::from_secs(5 * 60);

impl CachedDrift {
    fn reuse(&mut self, stamp: Option<u64>, now: Instant) -> Option<std::sync::Arc<AuditViews>> {
        if stamp != Some(self.stamp) || now.duration_since(self.computed) >= MAX_VIEW_AGE {
            return None;
        }
        self.used = now;
        Some(self.result.clone())
    }
}

type DriftGate = std::sync::Mutex<()>;
static DRIFT_CACHE: std::sync::LazyLock<std::sync::Mutex<BTreeMap<PathBuf, CachedDrift>>> =
    std::sync::LazyLock::new(Default::default);
static DRIFT_GATES: std::sync::LazyLock<
    std::sync::Mutex<BTreeMap<PathBuf, std::sync::Weak<DriftGate>>>,
> = std::sync::LazyLock::new(Default::default);

/// A cheap change detector for display data. HEAD alone misses unstaged edits,
/// the index alone misses untracked files, and Git may ignore the audit docs.
/// Never use this stamp as evidence for validation or a write.
fn repository_stamp(project: &Path) -> Option<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut stamp = DefaultHasher::new();
    let docs = crate::core::scanner::detect_docs_dir(project);
    let git = project.join(".git").exists();
    if git {
        run_git_bytes(project, &["rev-parse", "HEAD"])?.hash(&mut stamp);
        let listing = run_git_bytes(
            project,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )?;
        listing.hash(&mut stamp);
        for name in listing.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let path = project.join(os_path_from_bytes(name));
            if !path.starts_with(&docs) {
                stamp_file(&path, &mut stamp)?;
            }
        }
    }
    let root = if git { &docs } else { project };
    if root.try_exists().ok()? {
        for (i, entry) in walkdir::WalkDir::new(root)
            .follow_root_links(false)
            .sort_by_file_name()
            .into_iter()
            .enumerate()
        {
            if i >= 100_000 {
                return None;
            }
            let entry = entry.ok()?;
            entry.path().hash(&mut stamp);
            stamp_file(entry.path(), &mut stamp)?;
        }
    }
    Some(stamp.finish())
}

fn stamp_file(path: &Path, stamp: &mut impl std::hash::Hasher) -> Option<()> {
    use std::hash::Hash;
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            false.hash(stamp);
            return Some(());
        }
        Err(_) => return None,
    };
    true.hash(stamp);
    metadata.len().hash(stamp);
    metadata.modified().ok()?.hash(stamp);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (metadata.ino(), metadata.ctime(), metadata.ctime_nsec()).hash(stamp);
    }
    Some(())
}

/// Serialize work per project. A concurrent edit or an incomplete inventory
/// makes the result ineligible for reuse. Never retain failed inspections.
pub fn cached_audit_views(
    project_path: &Path,
    inspect: impl FnOnce() -> Result<AuditViews, String>,
) -> Result<std::sync::Arc<AuditViews>, String> {
    use std::sync::{Arc, Weak};
    if !project_path.is_dir() {
        return Err(format!(
            "Cannot inspect repository {}",
            project_path.display()
        ));
    }
    let gate = {
        let mut gates = DRIFT_GATES.lock().unwrap_or_else(|e| e.into_inner());
        gates.retain(|_, gate| gate.strong_count() > 0);
        let slot = gates.entry(project_path.to_path_buf()).or_default();
        let gate = Weak::upgrade(slot).unwrap_or_default();
        *slot = Arc::downgrade(&gate);
        gate
    };
    let _computing = gate.lock().unwrap_or_else(|e| e.into_inner());
    let before = repository_stamp(project_path);
    {
        let mut cache = DRIFT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = cache
            .get_mut(project_path)
            .and_then(|hit| hit.reuse(before, Instant::now()))
        {
            return Ok(hit);
        }
        cache.remove(project_path);
    }
    #[cfg(any(test, feature = "test-support"))]
    record_drift_computation(project_path);
    let result = Arc::new(inspect()?);
    if let Some(stamp) = before.filter(|_| repository_stamp(project_path) == before) {
        let mut cache = DRIFT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        // A plan can contain the evidence of every section of a large project.
        if cache.len() >= 16 {
            if let Some((oldest, _)) = cache.iter().min_by_key(|(_, entry)| entry.used) {
                let key = oldest.clone();
                cache.remove(&key);
            }
        }
        let computed = Instant::now();
        cache.insert(
            project_path.to_path_buf(),
            CachedDrift {
                stamp,
                computed,
                used: computed,
                result: result.clone(),
            },
        );
    }
    Ok(result)
}

// How many times the drift of a project was computed, for the tests of its reuse.
#[cfg(any(test, feature = "test-support"))]
static DRIFT_COMPUTATIONS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, usize>>,
> = std::sync::LazyLock::new(Default::default);

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn record_drift_computation(project_path: &Path) {
    *DRIFT_COMPUTATIONS
        .lock()
        .unwrap()
        .entry(project_path.to_path_buf())
        .or_default() += 1;
}

#[cfg(any(test, feature = "test-support"))]
pub fn drift_computations(project_path: &Path) -> usize {
    DRIFT_COMPUTATIONS
        .lock()
        .unwrap()
        .get(project_path)
        .copied()
        .unwrap_or(0)
}

#[cfg(all(test, feature = "full-tests"))]
mod cache_tests {
    use super::*;

    #[test]
    fn frequent_hits_cannot_extend_the_five_minute_lifetime() {
        let project = tempfile::tempdir().unwrap();
        let computed = Instant::now();
        let mut entry = CachedDrift {
            stamp: 42,
            computed,
            used: computed,
            result: std::sync::Arc::new(AuditViews {
                drift: check_drift(project.path()),
                plan: Default::default(),
            }),
        };
        let later = |seconds| computed + Duration::from_secs(seconds);
        assert!(entry.reuse(Some(42), later(299)).is_some());
        assert_eq!(entry.used, later(299));
        assert!(entry.reuse(Some(42), later(300)).is_none());
    }
}
