//! Paths shared by repository scanning, documentation and Git remotes.
use crate::models::{ProjectWriteAccess, ProjectWriteAccessStatus};
use std::path::{Path, PathBuf};

/// Where the container mounts the host home (`${HOME}:/host-home:ro`).
fn host_home_mount() -> String {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(mount) = test_host_home_mount::get() {
        return mount;
    }
    "/host-home".to_string()
}

/// A test stands a directory in for `/host-home`, which no test host can create.
#[cfg(any(test, feature = "test-support"))]
pub mod test_host_home_mount {
    static MOUNT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    pub fn set(mount: Option<&std::path::Path>) {
        *MOUNT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            mount.map(|mount| mount.display().to_string());
    }

    pub(super) fn get() -> Option<String> {
        MOUNT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    static MOUNT_TABLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    /// The `/proc/self/mountinfo` text the write diagnosis reads instead.
    pub fn set_mount_table(table: Option<String>) {
        *MOUNT_TABLE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = table;
    }

    pub(super) fn mount_table() -> Option<String> {
        MOUNT_TABLE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// The container's mount table, `None` where there is none (macOS, Windows).
fn mount_table() -> Option<String> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(table) = test_host_home_mount::mount_table() {
        return Some(table);
    }
    std::fs::read_to_string("/proc/self/mountinfo").ok()
}

/// `path` below `prefix`, as the rest starting with `/` (or empty): a sibling
/// such as `/home/alice_other` is not below `/home/alice`.
fn below<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let relative = path.strip_prefix(prefix)?;
    (relative.is_empty() || relative.starts_with('/')).then_some(relative)
}

/// The mount holding `path` in a `/proc/self/mountinfo` table, the longest
/// mount point above it, and whether it is read-only. `None` when none is.
fn mount_at(mountinfo: &str, path: &Path) -> Option<(String, bool)> {
    let unescape = |field: &str| {
        field
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\")
    };
    mountinfo
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let mount_point = unescape(fields.get(4)?);
            let options = fields.get(5)?;
            // The mount's options, then the filesystem's, after the `-` separator.
            let super_options = fields
                .iter()
                .position(|field| *field == "-")
                .and_then(|separator| fields.get(separator + 3));
            let read_only = [Some(options), super_options]
                .into_iter()
                .flatten()
                .any(|options| options.split(',').any(|option| option == "ro"));
            path.starts_with(&mount_point)
                .then_some((mount_point, read_only))
        })
        .max_by_key(|(mount_point, _)| mount_point.len())
}

/// In Docker, whether this host path sits outside the read-write repository
/// mounts: Kronn then sees it only through the read-only host home.
pub fn outside_rw_perimeter(path: &str) -> bool {
    diagnose_project_write_access(path).reason.as_deref() == Some("outside_rw_perimeter")
}

/// Convert a container mount path back to the original host path.
/// e.g. /host-home/Repositories/foo -> /home/priol/Repositories/foo
pub fn restore_host_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    if let Some(relative) = below(&s, host_home_mount().as_str()) {
        if let Ok(host_home) = crate::core::child_env::var("KRONN_HOST_HOME") {
            return format!("{}{}", host_home, relative);
        }
    }
    s.to_string()
}

/// Returns true if a path string contains a `..` component anywhere.
/// We reject these defensively before mapping to /host-home so a request
/// cannot escape the mount root via traversal (`/host-home/../etc/passwd`).
/// Works on both Unix and Windows path separators.
pub fn contains_parent_dir(path: &str) -> bool {
    Path::new(path)
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Map a host-absolute path to the Docker mount point if needed.
/// e.g. /home/priol/Repositories -> /host-home/Repositories
///
/// SECURITY: paths containing `..` components are returned as-is without
/// mapping. The caller still gets a `PathBuf`, but downstream filesystem
/// calls will fail to resolve outside the mount root, and we never silently
/// translate a traversal attempt into a `/host-home` access.
pub fn resolve_host_path(path: &str) -> PathBuf {
    if contains_parent_dir(path) {
        tracing::warn!(target: "kronn::scanner",
            "resolve_host_path({}): refused — path contains '..'", path);
        return PathBuf::from(path);
    }

    // In Docker: try every plausible alias of HOST_HOME. On macOS APFS,
    // `/Users/x` is a firmlink to `/System/Volumes/Data/Users/x` and some
    // paths (especially canonicalized ones) arrive in the second form —
    // we need to accept both so the scan doesn't drop them.
    let aliases = host_home_aliases();
    if aliases.is_empty() {
        tracing::debug!(target: "kronn::scanner",
            "resolve_host_path({}): KRONN_HOST_HOME unset — returning path as-is", path);
        return PathBuf::from(path);
    }

    for alias in &aliases {
        if let Some(relative) = below(path, alias) {
            let mapped = PathBuf::from(format!("{}{}", host_home_mount(), relative));
            if mapped.exists() {
                tracing::debug!(target: "kronn::scanner",
                    "resolve_host_path({}): mapped via alias '{}' -> {}",
                    path, alias, mapped.display());
                return mapped;
            } else {
                tracing::debug!(target: "kronn::scanner",
                    "resolve_host_path({}): strip matched alias '{}' but target {} does not exist",
                    path, alias, mapped.display());
            }
        }
    }

    tracing::debug!(target: "kronn::scanner",
        "resolve_host_path({}): no alias matched (tried {:?}) — returning path as-is",
        path, aliases);
    PathBuf::from(path)
}

/// `resolve_host_path` for a path that may not exist yet: its deepest existing
/// ancestor is mapped, and the rest is appended as written.
pub fn resolve_host_path_deep(path: &str) -> PathBuf {
    let mut tail = Vec::new();
    let mut head = Path::new(path);
    loop {
        let mapped = resolve_host_path(&head.to_string_lossy());
        let parent = head
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
        match (mapped.exists(), head.components().next_back(), parent) {
            (false, Some(last), Some(parent)) => {
                tail.push(last);
                head = parent;
            }
            _ => {
                return tail
                    .into_iter()
                    .rev()
                    .fold(mapped, |acc, part| acc.join(part))
            }
        }
    }
}

/// Describe whether Kronn can write project-local runtime files.
///
/// Docker deliberately exposes the full host home read-only and overlays only
/// configured repository roots read-write. Existence therefore does not imply
/// writability: a sibling repo can be scanned successfully but reject every
/// `.mcp.json` update. Keep that security boundary and make it observable.
pub fn diagnose_project_write_access(path: &str) -> ProjectWriteAccess {
    let resolved = resolve_host_path(path);
    if !resolved.exists() {
        return ProjectWriteAccess {
            status: ProjectWriteAccessStatus::Missing,
            reason: Some("path_missing".into()),
            writable_roots: writable_repo_roots(),
        };
    }

    let roots = writable_repo_roots();
    let in_docker = crate::core::child_env::var("KRONN_IN_DOCKER").as_deref() == Ok("1");
    if in_docker && !roots.is_empty() {
        let by_spelling = roots.iter().any(|root| {
            Path::new(path).starts_with(root) || resolved.starts_with(resolve_host_path(root))
        });
        // A symlinked home (`/home/u` → `/data/u`) declares `/data/u/Repositories`
        // for projects stored under `/home/u`: the mount table then says it. Only a
        // read-write bind below the host home counts, never the container's own
        // filesystem, where a write is lost with the container.
        // Only a resolved path is matched: an unresolved one may still hold `..`.
        let real = std::fs::canonicalize(&resolved).ok();
        let home_mount = PathBuf::from(host_home_mount());
        let home_mount = std::fs::canonicalize(&home_mount).unwrap_or(home_mount);
        let by_mount = real
            .zip(mount_table())
            .and_then(|(real, table)| mount_at(&table, &real))
            .is_some_and(|(point, read_only)| {
                let point = Path::new(&point);
                !read_only && point != home_mount && point.starts_with(&home_mount)
            });
        let writable = by_spelling || by_mount;
        return ProjectWriteAccess {
            status: if writable {
                ProjectWriteAccessStatus::Writable
            } else {
                ProjectWriteAccessStatus::ReadOnly
            },
            reason: (!writable).then(|| "outside_rw_perimeter".into()),
            writable_roots: roots,
        };
    }

    // Native mode has no Docker mount boundary. Avoid a mutation probe on a
    // read path; the filesystem read-only bit is the best side-effect-free
    // signal and "Unknown" remains available for metadata failures.
    match std::fs::metadata(&resolved) {
        Ok(metadata) => ProjectWriteAccess {
            status: if metadata.permissions().readonly() {
                ProjectWriteAccessStatus::ReadOnly
            } else {
                ProjectWriteAccessStatus::Writable
            },
            reason: metadata
                .permissions()
                .readonly()
                .then(|| "filesystem_read_only".into()),
            writable_roots: roots,
        },
        Err(_) => ProjectWriteAccess {
            status: ProjectWriteAccessStatus::Unknown,
            reason: Some("permission_unknown".into()),
            writable_roots: roots,
        },
    }
}

/// Host paths mounted read-write into the backend. The primary root is always
/// passed by docker-compose; optional roots use the same colon-separated value
/// already consumed by Makefile's generated override.
pub fn writable_repo_roots() -> Vec<String> {
    let mut roots = Vec::new();
    if let Ok(root) = crate::core::child_env::var("KRONN_REPOS_DIR") {
        let root = root.trim();
        if !root.is_empty() {
            roots.push(root.trim_end_matches('/').to_string());
        }
    }
    if let Ok(extra) = crate::core::child_env::var("KRONN_EXTRA_REPOS") {
        for root in extra
            .split(':')
            .map(str::trim)
            .filter(|root| !root.is_empty())
        {
            let root = root.trim_end_matches('/').to_string();
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    roots
}

/// Every plausible host-home prefix the caller's path could start with.
/// Order matters: we try the raw KRONN_HOST_HOME first, then the macOS
/// firmlink alternatives. On Linux / WSL only the first entry is used.
///
/// Exposed as `pub(crate)` so the scanner tests can sanity-check the
/// alias expansion logic in isolation.
pub fn host_home_aliases() -> Vec<String> {
    let Ok(host_home) = crate::core::child_env::var("KRONN_HOST_HOME") else {
        return Vec::new();
    };
    if host_home.is_empty() {
        return Vec::new();
    }
    let mut aliases = vec![host_home.clone()];

    // macOS APFS: `/Users/<name>` ↔ `/System/Volumes/Data/Users/<name>`
    // (firmlink on modern APFS) ↔ `/private/var/Users/<name>` (legacy
    // layout still seen in older homedirs / some VMs). Include all forms.
    if let Some(rest) = host_home.strip_prefix("/Users/") {
        let canonical = format!("/System/Volumes/Data/Users/{}", rest);
        if canonical != host_home {
            aliases.push(canonical);
        }
        let legacy = format!("/private/var/Users/{}", rest);
        if legacy != host_home {
            aliases.push(legacy);
        }
    }
    aliases
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serial_test::serial;

    // ─── restore_host_path ──────────────────────────────────────────────────

    #[test]
    fn the_deepest_mount_above_a_path_says_whether_it_is_read_only() {
        let table = "\
1 0 0:1 / / rw,relatime - overlay overlay rw
2 1 0:2 /home/u /host-home ro,relatime - ext4 /dev/sda1 rw
3 1 0:2 /data/u/Repositories /host-home/Repositories rw,relatime - ext4 /dev/sda1 rw
4 1 0:2 /data/u/My\\040Repos /host-home/My\\040Repos rw,relatime - ext4 /dev/sda1 rw
";
        let at = |path: &str| mount_at(table, Path::new(path)).map(|(_, read_only)| read_only);
        assert_eq!(at("/host-home/Repositories/x"), Some(false));
        assert_eq!(at("/host-home/other/x"), Some(true));
        assert_eq!(at("/host-home/Repositories2/x"), Some(true));
        assert_eq!(at("/host-home/My Repos/x"), Some(false));
        assert_eq!(at("/data/x"), Some(false));
        let remounted = "1 0 0:1 / / rw - ext4 /dev/sda1 ro,errors=remount-ro\n";
        assert_eq!(
            mount_at(remounted, Path::new("/x")),
            Some(("/".to_string(), true))
        );
        assert_eq!(mount_at("", Path::new("/x")), None);
    }

    /// A folder that does not exist yet is mapped from its deepest existing
    /// ancestor; the plain mapping keeps its host spelling.
    #[test]
    #[serial]
    fn a_host_path_not_created_yet_maps_from_its_deepest_existing_folder() {
        let mount = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(mount.path().join("data")).unwrap();
        let saved = crate::core::child_env::var_os("KRONN_HOST_HOME");
        crate::core::child_env::set_var("KRONN_HOST_HOME", "/home/u");
        test_host_home_mount::set(Some(mount.path()));
        let deep = resolve_host_path_deep("/home/u/data/new/project");
        let plain = resolve_host_path("/home/u/data/new/project");
        let existing = resolve_host_path_deep("/home/u/data");
        test_host_home_mount::set(None);
        match saved {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        let mounted = mount.path().display().to_string();
        assert_eq!(deep, PathBuf::from(format!("{mounted}/data/new/project")));
        assert_eq!(plain, PathBuf::from("/home/u/data/new/project"));
        assert_eq!(existing, PathBuf::from(format!("{mounted}/data")));
    }

    /// The Claude round-2 case: `/home/u` is a symlink to `/data/u`, so the
    /// declared folder reads `/data/u/Repositories` while projects are stored
    /// under `/home/u`. The mount table still says the folder is writable.
    #[cfg(unix)] // reads a POSIX mount table
    #[test]
    #[serial]
    fn a_repository_on_a_read_write_mount_is_writable_whatever_spelling_declared_it() {
        let mount = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(mount.path().join("Repositories/x")).unwrap();
        std::fs::create_dir_all(mount.path().join("other/y")).unwrap();
        let home = mount.path().canonicalize().unwrap();
        let names = [
            "KRONN_HOST_HOME",
            "KRONN_IN_DOCKER",
            "KRONN_REPOS_DIR",
            "KRONN_EXTRA_REPOS",
        ];
        let saved = names.map(|name| (name, crate::core::child_env::var_os(name)));
        crate::core::child_env::set_var("KRONN_HOST_HOME", "/home/u");
        crate::core::child_env::set_var("KRONN_IN_DOCKER", "1");
        crate::core::child_env::set_var("KRONN_REPOS_DIR", "/data/u/Repositories");
        crate::core::child_env::remove_var("KRONN_EXTRA_REPOS");
        test_host_home_mount::set(Some(mount.path()));
        test_host_home_mount::set_mount_table(Some(format!(
            "1 0 0:1 / / rw - overlay overlay rw\n2 1 0:2 /data/u {0} ro - ext4 /dev/sda1 rw\n3 1 0:2 /data/u/Repositories {0}/Repositories rw - ext4 /dev/sda1 rw\n",
            home.display()
        )));
        let inside = diagnose_project_write_access("/home/u/Repositories/x");
        let outside = diagnose_project_write_access("/home/u/other/y");
        // The container's own filesystem is writable, and still outside.
        let scratch = tempfile::tempdir().unwrap();
        let container = diagnose_project_write_access(&scratch.path().display().to_string());
        test_host_home_mount::set(None);
        test_host_home_mount::set_mount_table(None);
        for (name, value) in saved {
            match value {
                Some(value) => crate::core::child_env::set_var(name, value),
                None => crate::core::child_env::remove_var(name),
            }
        }
        assert_eq!(
            inside.status,
            ProjectWriteAccessStatus::Writable,
            "{inside:?}"
        );
        assert_eq!(
            outside.reason.as_deref(),
            Some("outside_rw_perimeter"),
            "{outside:?}"
        );
        assert_eq!(
            container.reason.as_deref(),
            Some("outside_rw_perimeter"),
            "{container:?}"
        );
    }

    #[test]
    fn a_sibling_folder_is_not_below_the_home() {
        assert_eq!(below("/home/alice/repo", "/home/alice"), Some("/repo"));
        assert_eq!(below("/home/alice", "/home/alice"), Some(""));
        assert_eq!(below("/home/alice_other/repo", "/home/alice"), None);
        assert_eq!(below("/host-home_other/repo", "/host-home"), None);
    }

    #[test]
    #[serial]
    fn restore_host_path_no_host_home() {
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
        let path = Path::new("/some/local/path");
        assert_eq!(restore_host_path(path), "/some/local/path");
    }

    // ─── resolve_host_path ──────────────────────────────────────────────────

    #[test]
    #[serial]
    fn resolve_host_path_passthrough_without_env() {
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
        let result = resolve_host_path("/home/user/repos");
        assert_eq!(result, PathBuf::from("/home/user/repos"));
    }

    // ─── path traversal rejection ───────────────────────────────────────────

    #[test]
    fn contains_parent_dir_detects_dotdot() {
        assert!(contains_parent_dir("/home/user/../etc/passwd"));
        assert!(contains_parent_dir("../../etc/passwd"));
        assert!(contains_parent_dir("/a/b/../c"));
    }

    #[test]
    fn contains_parent_dir_allows_clean_paths() {
        assert!(!contains_parent_dir("/home/user/repos"));
        assert!(!contains_parent_dir("/home/user/repos/.kronn"));
        assert!(!contains_parent_dir("relative/path"));
        // A literal '..' inside a filename component is fine — only path
        // separators around it count.
        assert!(!contains_parent_dir("/home/user/file..bak"));
    }

    #[test]
    #[serial]
    fn resolve_host_path_refuses_traversal_with_host_home() {
        // Even if KRONN_HOST_HOME is set, a `..` in the path must not be
        // mapped into /host-home — that would let a caller pivot outside
        // the mount root. We return the original PathBuf so downstream
        // operations fail rather than silently succeeding on the wrong target.
        // #[serial]: this env mutation raced every non-neighbouring #[serial]
        // test reading KRONN_HOST_HOME (the codex_global_sync flaky).
        crate::core::child_env::set_var("KRONN_HOST_HOME", "/home/user");
        let result = resolve_host_path("/home/user/../etc/passwd");
        assert_eq!(result, PathBuf::from("/home/user/../etc/passwd"));
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
    }

    // ─── host_home_aliases (macOS APFS firmlinks) ──────────────────────────

    #[test]
    #[serial]
    fn host_home_aliases_empty_when_env_unset() {
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
        assert!(host_home_aliases().is_empty());
    }

    #[test]
    #[serial]
    fn host_home_aliases_empty_when_env_blank() {
        crate::core::child_env::set_var("KRONN_HOST_HOME", "");
        assert!(host_home_aliases().is_empty());
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
    }

    #[test]
    #[serial]
    fn host_home_aliases_linux_wsl_single_entry() {
        // Non-macOS homedirs don't match the `/Users/` special-case, so we
        // return just the raw env value. Keeps the WSL/Linux hot path
        // identical to the pre-fix behavior.
        crate::core::child_env::set_var("KRONN_HOST_HOME", "/home/john");
        assert_eq!(host_home_aliases(), vec!["/home/john".to_string()]);
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
    }

    #[test]
    #[serial]
    fn host_home_aliases_macos_includes_firmlink_variants() {
        // `/Users/xxx` paths get the two APFS variants added so a
        // canonicalized path (e.g. `/System/Volumes/Data/Users/xxx/Code`)
        // still maps cleanly to `/host-home/Code` at scan time.
        crate::core::child_env::set_var("KRONN_HOST_HOME", "/Users/john");
        let aliases = host_home_aliases();
        assert_eq!(aliases.len(), 3);
        assert_eq!(aliases[0], "/Users/john");
        assert!(aliases.contains(&"/System/Volumes/Data/Users/john".to_string()));
        assert!(aliases.contains(&"/private/var/Users/john".to_string()));
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
    }

    // ─── resolve_host_path with APFS firmlink canonicalized paths ──────────

    #[test]
    #[serial]
    fn resolve_host_path_unmapped_when_no_alias_matches() {
        // A path entirely outside the configured HOST_HOME is returned
        // unchanged — `exists()` will then fail downstream and the caller
        // (scanner) will filter the entry.
        crate::core::child_env::set_var("KRONN_HOST_HOME", "/Users/john");
        let result = resolve_host_path("/etc/hosts");
        assert_eq!(result, PathBuf::from("/etc/hosts"));
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
    }

    #[test]
    #[serial]
    fn resolve_host_path_no_mapping_when_env_missing() {
        // If KRONN_HOST_HOME isn't set we can't map anything — path
        // returned as-is. Prevents crashes on native (non-Docker) runs.
        crate::core::child_env::remove_var("KRONN_HOST_HOME");
        let result = resolve_host_path("/Users/john/Code/proj");
        assert_eq!(result, PathBuf::from("/Users/john/Code/proj"));
    }
}
