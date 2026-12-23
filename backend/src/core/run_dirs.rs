//! Where the run artifacts directories live and how one is opened: under
//! Kronn's own directory, outside every directory hidden from the agents, and
//! never through a link. What lives there, and for how long, is
//! `workflows::run_artifacts`.

use std::path::{Path, PathBuf};

use crate::core::rooted_fd as fd;
use crate::core::task_worker_sandbox::real_path;

/// Kronn's own directory under the chosen base: the sweep only ever lists
/// what Kronn created, never a directory a person pointed it at.
const OWN_DIR: &str = "kronn-run-artifacts";

/// Beside it, the empty working directories of the runs without a project
/// (KT-2572). A root of its own: a launch sees no artifacts directory but the
/// one it was granted, and its working directory must not be one of those.
const SCRATCH_DIR: &str = "kronn-run-scratch";

/// Where an operator puts the run directories; the Docker image sets it to a
/// volume of its own.
pub const ROOT_ENV: &str = "KRONN_RUN_ARTIFACTS_DIR";

/// Where every run's directory lives.
pub fn root() -> Option<PathBuf> {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            let data = crate::core::data_dir::config_dir().ok();
            let cache =
                std::env::temp_dir().join(format!("kronn-test-cache-{}", std::process::id()));
            let protected = crate::core::trust_sandbox::protected_dirs();
            resolve_root(None, data.as_deref(), Some(&cache), &protected).0
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        static ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        ROOT.get_or_init(|| {
            let configured = crate::core::child_env::var(ROOT_ENV).ok();
            let data = crate::core::data_dir::config_dir().ok();
            let cache = directories::ProjectDirs::from("com", "kronn", "kronn")
                .map(|dirs| dirs.cache_dir().to_path_buf());
            let protected = crate::core::trust_sandbox::protected_dirs();
            let (root, warnings) = resolve_root(
                configured.as_deref(),
                data.as_deref(),
                cache.as_deref(),
                &protected,
            );
            for warning in warnings {
                tracing::warn!("{warning}");
            }
            tracing::info!(root = ?root, "run artifacts root");
            root
        })
        .clone()
    }
}

/// The root for a data directory: `<base>/kronn-run-artifacts/<key>`, where
/// the base is `configured` when an agent can read it, else `cache_dir`, and
/// the key comes from the data directory so two instances never sweep each
/// other's runs. Pure; the warnings say what was refused and why.
pub fn resolve_root(
    configured: Option<&str>,
    data_dir: Option<&Path>,
    cache_dir: Option<&Path>,
    protected: &[PathBuf],
) -> (Option<PathBuf>, Vec<String>) {
    let mut warnings = Vec::new();
    let Some(data_dir) = data_dir else {
        warnings.push("no data directory: runs get no artifacts directory".to_string());
        return (None, warnings);
    };
    let key = crate::core::content_hash::sha256_of_bytes(
        real_path(data_dir).to_string_lossy().as_bytes(),
    );
    let under = |base: &Path| base.join(OWN_DIR).join(&key[..12]);
    let configured = configured
        .map(str::trim)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    if let Some(base) = configured {
        match refusal(&base, protected) {
            None => return (Some(under(&base)), warnings),
            Some(why) => warnings.push(format!(
                "{ROOT_ENV}={} {why}; the default run artifacts directory is used",
                base.display()
            )),
        }
    }
    let Some(base) = cache_dir else {
        warnings.push(format!(
            "no cache directory: runs get no artifacts directory; set {ROOT_ENV}"
        ));
        return (None, warnings);
    };
    match refusal(base, protected) {
        None => (Some(under(base)), warnings),
        Some(why) => {
            warnings.push(format!(
                "the default run artifacts directory {} {why}: runs get no artifacts \
                 directory; set {ROOT_ENV}",
                base.display()
            ));
            (None, warnings)
        }
    }
}

/// Why `base` cannot hold run directories: relative, inside a directory
/// hidden from agents, or containing one (the sweep must never reach it).
fn refusal(base: &Path, protected: &[PathBuf]) -> Option<String> {
    if !base.is_absolute() {
        return Some("is not absolute".to_string());
    }
    let real = real_path(base);
    protected.iter().find_map(|closed| {
        let closed_real = real_path(closed);
        let overlaps = [base, real.as_path()].into_iter().any(|dir| {
            [closed.as_path(), closed_real.as_path()]
                .into_iter()
                .any(|closed| dir.starts_with(closed) || closed.starts_with(dir))
        });
        overlaps.then(|| format!("overlaps {}, which agents cannot read", closed.display()))
    })
}

/// A run id names a directory only when it cannot leave the root.
fn safe_run_id(run_id: &str) -> bool {
    !run_id.is_empty()
        && run_id.len() <= 128
        && run_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// What the sweep and the migration may touch: a directory named exactly as
/// Kronn names a run (a hyphenated lowercase UUID).
pub fn is_run_dir_name(name: &str) -> bool {
    uuid::Uuid::parse_str(name).is_ok_and(|id| id.hyphenated().to_string() == name)
}

pub fn dir_for(run_id: &str) -> Option<PathBuf> {
    safe_run_id(run_id).then(|| root().map(|root| root.join(run_id)))?
}

/// The root as a directory fd (`core::rooted_fd`): no part is a link and it
/// is outside every protected directory, else refused and logged, so nothing
/// is read, created or removed. `Ok(None)`: not created yet.
pub fn open_root(root: &Path, create: bool) -> std::io::Result<Option<fd::Dir>> {
    let parts = (|| {
        let key = root.file_name()?.to_str()?;
        let own = root.parent()?;
        Some((own.parent()?, own.file_name()?.to_str()?, key))
    })();
    let Some((base, own, key)) = parts else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "run artifacts root must be <base>/<own>/<key>",
        ));
    };
    let protected = crate::core::trust_sandbox::protected_dirs();
    let opened = fd::Dir::open_under(base, &[own, key], create).and_then(|dir| {
        if let Some(dir) = &dir {
            dir.check_outside(&protected)?;
        }
        Ok(dir)
    });
    if let Err(error) = &opened {
        tracing::error!(
            root = %root.display(),
            "run artifacts root refused, nothing is read, created or removed: {error}"
        );
    }
    opened
}

/// Creates the root itself (owner-only), so a sandbox that hides it by mounting
/// over it (bubblewrap) has a directory to mount on before any run exists.
pub fn ensure_root() -> std::io::Result<()> {
    let root = root().ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    open_root(&root, true).map(|_| ())
}

/// Creates the run's directory (owner-only) and returns its canonical path.
pub fn ensure(run_id: &str) -> std::io::Result<PathBuf> {
    let root = root().filter(|_| safe_run_id(run_id)).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "run id cannot name an artifacts directory",
        )
    })?;
    ensure_under(&root, run_id)
}

/// `mkdirat` against the root fd: a link planted at the run dir or above it
/// is refused, never adopted.
fn ensure_under(root: &Path, run_id: &str) -> std::io::Result<PathBuf> {
    let dir =
        open_root(root, true)?.ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let path = dir.create_child(run_id)?.path()?;
    let protected = crate::core::trust_sandbox::protected_dirs();
    if let Some(why) = refusal(&path, &protected) {
        tracing::error!(path = %path.display(), "run artifacts directory refused: {why}");
        return Err(std::io::Error::other(why));
    }
    Ok(path)
}

/// Where the working directories of the runs without a project live.
pub fn scratch_root() -> Option<PathBuf> {
    let root = root()?;
    let key = root.file_name()?;
    Some(root.parent()?.parent()?.join(SCRATCH_DIR).join(key))
}

/// Creates (or finds again, for a resumed run) the working directory `name` of
/// a run without a project, owner-only and outside every protected directory.
pub fn ensure_scratch(run_id: &str, name: &str) -> std::io::Result<PathBuf> {
    let root = scratch_root()
        .filter(|_| safe_run_id(run_id) && safe_run_id(name))
        .ok_or_else(|| {
            std::io::Error::other(format!(
                "no directory of its own can be given to this run; set {ROOT_ENV}"
            ))
        })?;
    #[cfg(unix)]
    let path = open_root(&root, true)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?
        .create_child(run_id)?
        .create_child(name)?
        .path()?;
    #[cfg(not(unix))]
    let path = root.join(run_id).join(name);
    let protected = crate::core::trust_sandbox::protected_dirs();
    if let Some(why) = refusal(&path, &protected) {
        return Err(std::io::Error::other(format!("{} {why}", path.display())));
    }
    // No directory fds here: made once its place was checked.
    #[cfg(not(unix))]
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

/// Removes one working directory of a run, or all of them without a `name`.
pub fn remove_scratch(run_id: &str, name: Option<&str>) {
    let Some(root) = scratch_root().filter(|_| safe_run_id(run_id) && name.is_none_or(safe_run_id))
    else {
        return;
    };
    #[cfg(unix)]
    let removed = open_root(&root, false).and_then(|dir| match (dir, name) {
        (None, _) => Ok(()),
        (Some(dir), None) => dir.remove_child(run_id),
        (Some(dir), Some(name)) => match dir.open_child(run_id)? {
            Some(run) => run.remove_child(name),
            None => Ok(()),
        },
    });
    #[cfg(not(unix))]
    let removed = {
        let run = root.join(run_id);
        match std::fs::remove_dir_all(name.map_or(run.clone(), |name| run.join(name))) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    if let Err(error) = removed {
        tracing::warn!(run_id, "working directory of a run not removed: {error}");
    }
}

/// A working directory for a launch that belongs to no run (the Test button),
/// removed with this value.
pub struct OwnScratch {
    id: String,
    path: PathBuf,
}

impl OwnScratch {
    pub fn new() -> std::io::Result<Self> {
        let id = uuid::Uuid::new_v4().to_string();
        let path = ensure_scratch(&id, MAIN_SCRATCH)?;
        Ok(Self { id, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for OwnScratch {
    fn drop(&mut self) {
        remove_scratch(&self.id, None);
    }
}

/// The working directory the steps of a run without a project share.
pub const MAIN_SCRATCH: &str = "main";

/// Removes the run's directories; a missing one is not an error.
pub fn remove(run_id: &str) {
    remove_scratch(run_id, None);
    if let Some(root) = root().filter(|_| safe_run_id(run_id)) {
        remove_under(&root, run_id);
    }
}

/// Through the root fd: a link is unlinked as an entry, never followed.
fn remove_under(root: &Path, run_id: &str) {
    let Ok(Some(dir)) = open_root(root, false) else {
        return;
    };
    if let Err(error) = dir.remove_child(run_id) {
        tracing::warn!(
            run_id,
            root = %root.display(),
            "run artifacts directory not removed: {error}"
        );
    }
}

/// A run's directory (`{{run.artifacts_dir}}`) opened from the root fd,
/// never through a link: where Kronn writes approved copies and full outputs.
pub fn open_run_dir(artifacts_dir: &Path) -> std::io::Result<fd::Dir> {
    let missing = || std::io::Error::from(std::io::ErrorKind::NotFound);
    let run_id = artifacts_dir.file_name().ok_or_else(missing)?;
    let root = artifacts_dir.parent().ok_or_else(missing)?;
    open_root(root, false)?
        .ok_or_else(missing)?
        .open_child(run_id)?
        .ok_or_else(missing)
}

/// [`ensure`] under a given root, for the tests of the sweep.
#[cfg(any(test, feature = "test-support"))]
pub fn ensure_under_for_tests(root: &Path, run_id: &str) -> std::io::Result<PathBuf> {
    ensure_under(root, run_id)
}

/// [`remove`] under a given root, for the tests of the sweep.
#[cfg(any(test, feature = "test-support"))]
pub fn remove_under_for_tests(root: &Path, run_id: &str) {
    remove_under(root, run_id)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    const LIVE: &str = "0b4c1a52-7c51-4f0e-9d8a-1d2f3e4a5b6c";
    const DONE: &str = "1c5d2b63-8d62-4a1f-8e9b-2e3f4a5b6c7d";

    #[cfg(unix)] // run artifacts go through POSIX openat directory fds (rooted_fd)
    #[test]
    fn each_run_gets_its_own_owner_only_directory() {
        let first = ensure("run-artifacts-a1").unwrap();
        let second = ensure("run-artifacts-b2").unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir() && second.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&first).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        remove("run-artifacts-a1");
        remove("run-artifacts-b2");
        assert!(!first.exists() && !second.exists());
        remove("run-artifacts-a1");
    }

    /// KT-1585 — a base that is relative, inside a protected directory or
    /// containing one is refused; the root is always Kronn's own directory.
    #[test]
    fn the_root_is_kronns_own_directory_outside_every_protected_one() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join(".config/kronn");
        let cache = home.path().join(".cache/kronn");
        std::fs::create_dir_all(&data).unwrap();
        let protected = vec![data.clone()];
        let (default, warnings) = resolve_root(None, Some(&data), Some(&cache), &protected);
        let default = default.unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(default.starts_with(cache.join(OWN_DIR)), "{default:?}");
        assert!(!default.starts_with(&data));

        let chosen = home.path().join("artifacts");
        let (root, _) = resolve_root(chosen.to_str(), Some(&data), Some(&cache), &protected);
        assert!(root.unwrap().starts_with(chosen.join(OWN_DIR)));

        let containing = [
            home.path().to_path_buf(),
            home.path().join(".config"),
            home.path().ancestors().last().unwrap().to_path_buf(),
        ];
        for base in containing
            .iter()
            .chain([data.clone(), data.join("run-artifacts")].iter())
        {
            let (root, warnings) =
                resolve_root(base.to_str(), Some(&data), Some(&cache), &protected);
            assert_eq!(root.as_ref(), Some(&default), "{base:?}");
            assert!(warnings[0].contains("overlaps"), "{warnings:?}");
        }
        let (root, warnings) =
            resolve_root(Some("relative/dir"), Some(&data), Some(&cache), &protected);
        assert_eq!(root, Some(default.clone()));
        assert!(warnings[0].contains("not absolute"));

        // Linux with XDG_CACHE_HOME inside the data dir: no root at all.
        let (root, warnings) =
            resolve_root(None, Some(&data), Some(&data.join("cache")), &protected);
        assert_eq!(root, None);
        assert!(warnings[0].contains(ROOT_ENV));

        // A second data directory gets a root of its own.
        let other = home.path().join("other-data");
        let (second, _) = resolve_root(None, Some(&other), Some(&cache), &protected);
        assert_ne!(second.unwrap(), default);
    }

    /// The root this test process resolves is the production resolution.
    #[test]
    fn the_test_root_is_resolved_like_production() {
        let data = crate::core::data_dir::config_dir().unwrap();
        let root = root().unwrap();
        assert!(!root.starts_with(&data));
        assert!(root.parent().unwrap().ends_with(OWN_DIR));
        let protected = crate::core::trust_sandbox::protected_dirs();
        assert!(protected.iter().all(|closed| !root.starts_with(closed)));
    }

    /// KT-2572 — the working directory of a run without a project.
    #[test]
    fn a_scratch_directory_is_empty_and_apart_from_the_data_and_artifacts() {
        let data = real_path(&crate::core::data_dir::config_dir().unwrap());
        let main = ensure_scratch(LIVE, MAIN_SCRATCH).unwrap();
        let shadow = ensure_scratch(LIVE, "shadow-1").unwrap();
        for dir in [&main, &shadow] {
            assert_eq!(std::fs::read_dir(dir).unwrap().count(), 0);
            assert!(!dir.starts_with(&data) && !data.starts_with(dir), "{dir:?}");
            let artifacts = real_path(&root().unwrap());
            assert!(!dir.starts_with(&artifacts) && !artifacts.starts_with(dir));
            assert_ne!(dir.as_path(), real_path(&std::env::temp_dir()));
        }
        assert_ne!(main, shadow);

        // A resumed run finds its files again.
        std::fs::write(main.join("note"), "kept").unwrap();
        assert_eq!(ensure_scratch(LIVE, MAIN_SCRATCH).unwrap(), main);
        assert!(main.join("note").exists());

        remove_scratch(LIVE, Some("shadow-1"));
        assert!(!shadow.exists() && main.exists());
        remove(LIVE);
        assert!(!main.parent().unwrap().exists());
        for (run, name) in [("..", "main"), (LIVE, "../x"), (LIVE, "")] {
            assert!(ensure_scratch(run, name).is_err(), "{run:?} {name:?}");
        }

        let alone = OwnScratch::new().unwrap();
        let path = alone.path().to_path_buf();
        assert!(path.is_dir());
        drop(alone);
        assert!(!path.exists());
    }

    #[test]
    fn only_uuid_names_are_run_directories() {
        assert!(is_run_dir_name(LIVE));
        for name in [
            "kronn",
            "run-done",
            "Documents",
            "0B4C1A52-7C51-4F0E-9D8A-1D2F3E4A5B6C",
            "0b4c1a527c514f0e9d8a1d2f3e4a5b6c",
        ] {
            assert!(!is_run_dir_name(name), "{name}");
        }
    }

    /// A base swapped for a link into the data dir: the root now resolves
    /// inside a protected directory and is refused at use, not only at start.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_root_that_now_resolves_into_the_vault_is_refused() {
        let data = crate::core::data_dir::config_dir().unwrap();
        let inside = data.join(format!("kt1585-link-target-{}", std::process::id()));
        let kept = inside.join(OWN_DIR).join("0123456789ab").join(DONE);
        std::fs::create_dir_all(&kept).unwrap();
        let base = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&inside, base.path().join("cache")).unwrap();
        let root = base.path().join("cache").join(OWN_DIR).join("0123456789ab");
        let error = open_root(&root, false).err().unwrap();
        assert!(error.to_string().contains("overlaps"), "{error}");
        assert!(ensure_under(&root, LIVE).is_err());
        remove_under(&root, DONE);
        assert!(kept.is_dir());
        std::fs::remove_dir_all(&inside).unwrap();
    }

    /// A run directory planted as a link is refused, not adopted.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_linked_run_directory_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = base.path().join(OWN_DIR).join("0123456789ab");
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join(LIVE)).unwrap();
        assert!(ensure_under(&root, LIVE).is_err());
        assert!(ensure_under(&root, DONE)
            .unwrap()
            .starts_with(root.canonicalize().unwrap()));
    }

    #[test]
    fn a_run_id_never_escapes_the_root() {
        for id in ["", "..", "../x", "a/b", "a\\b", "é"] {
            assert!(dir_for(id).is_none(), "{id:?}");
            assert!(ensure(id).is_err(), "{id:?}");
        }
    }
}
