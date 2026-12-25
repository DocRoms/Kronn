//! KT-1727 — what of a Cargo target built in one checkout is valid in another.
//!
//! Cargo keys a workspace unit by paths relative to its package, so most of a
//! target cloned from another checkout is reusable. Two things are not:
//!
//! * a unit that reads a file outside its package (`include_str!("../../x")`, a
//!   `[lib] path` outside the crate) keeps that file's ABSOLUTE path in its
//!   dep-info, so a clone would keep checking the other checkout's file and never
//!   see an edit in the lane: a stale binary;
//! * a unit that uses `env!("CARGO_MANIFEST_DIR")` (or a build script that prints
//!   such a path) has the other checkout's path compiled in, and Cargo does not
//!   track that variable.
//!
//! [`drop_foreign_units`] removes the fingerprint of every unit whose dep-info,
//! fingerprint or build-script output names the checkout the target was built
//! in, so Cargo rebuilds it (and, through the rebuilt dependency, every unit
//! above it). The rest is fresh once the lane's unchanged sources carry the
//! seed checkout's mtimes ([`align_mtimes`]).
//!
//! Both of Cargo's build-dir layouts are read: `.fingerprint/<pkg>-<hash>` with
//! `deps/` and `build/<pkg>-<hash>` up to Cargo 1.99, and one directory per unit,
//! `build/<pkg>/<hash>/{fingerprint,out,run}`, from Cargo 1.100.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FINGERPRINT_DIR: &str = ".fingerprint";
const DEPS_DIR: &str = "deps";
const BUILD_DIR: &str = "build";
/// Layout v2 (Cargo 1.100): a unit's fingerprint, rustc output and script run.
const UNIT_FINGERPRINT: &str = "fingerprint";
const UNIT_OUT: &str = "out";
const UNIT_RUN: &str = "run";
/// Fingerprint files are a few kilobytes; a bigger one is not read.
const MAX_SCANNED_BYTES: u64 = 4 * 1024 * 1024;

/// What [`drop_foreign_units`] did to one cloned `debug/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortabilityReport {
    /// Units (fingerprint directories) looked at.
    pub units: usize,
    /// The fingerprint directories removed, sorted: these units rebuild.
    pub dropped: Vec<String>,
}

/// The unit hash Cargo appends to a fingerprint, `deps/` or `build/` name.
fn unit_hash(name: &str) -> Option<&str> {
    name.rsplit_once('-')
        .map(|(_, hash)| hash)
        .filter(|hash| !hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Does `bytes` name a path under `root` that is not under one of `ignored`
/// (the seed's own target, whose `OUT_DIR` paths Cargo relocates itself)?
fn names_root(bytes: &[u8], root: &[u8], ignored: &[Vec<u8>]) -> bool {
    let mut start = 0;
    while let Some(found) = find(&bytes[start..], root) {
        let at = start + found;
        let rest = &bytes[at..];
        if !ignored.iter().any(|prefix| rest.starts_with(prefix)) {
            return true;
        }
        start = at + 1;
    }
    false
}

/// Where `needle` first starts in `haystack` (`None` for an empty needle).
pub(crate) fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let (&first, _) = needle.split_first()?;
    let mut at = 0;
    while at + needle.len() <= haystack.len() {
        let skip = haystack[at..=haystack.len() - needle.len()]
            .iter()
            .position(|byte| *byte == first)?;
        let start = at + skip;
        if &haystack[start..start + needle.len()] == needle {
            return Some(start);
        }
        at = start + 1;
    }
    None
}

fn with_separator(path: &Path) -> Vec<u8> {
    let mut bytes = path.as_os_str().as_encoded_bytes().to_vec();
    if bytes.last() != Some(&b'/') && bytes.last() != Some(&b'\\') {
        bytes.push(std::path::MAIN_SEPARATOR as u8);
    }
    bytes
}

/// `path` with its longest existing ancestor resolved (`/var` → `/private/var`):
/// a directory that is gone, or not made yet, has the resolved form it is
/// written with.
fn resolved(path: &Path) -> Option<PathBuf> {
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    let mut at = path;
    loop {
        if let Ok(mut real) = at.canonicalize() {
            real.extend(rest.iter().rev());
            return Some(real);
        }
        rest.push(at.file_name()?);
        at = at.parent()?;
    }
}

/// The path as given and as resolved (`/tmp` and `/private/tmp`), each ending
/// with a separator: either may be written.
pub(crate) fn forms(path: &Path) -> Vec<Vec<u8>> {
    let mut forms = vec![with_separator(path)];
    if let Some(real) = resolved(path) {
        let real = with_separator(&real);
        if !forms.contains(&real) {
            forms.push(real);
        }
    }
    forms
}

fn refused(path: &Path) -> io::Error {
    io::Error::other(format!(
        "{} is a link or not a regular file or directory",
        path.display()
    ))
}

/// The entries of the directory `dir`, never through a link: `None` when there is
/// no such entry. A link, anything but a directory, or an entry that cannot be
/// read fails: a target that cannot be read whole cannot vouch for itself.
fn dir_entries(dir: &Path) -> io::Result<Option<Vec<std::fs::DirEntry>>> {
    match std::fs::symlink_metadata(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_dir() => return Err(refused(dir)),
        Ok(_) => {}
    }
    std::fs::read_dir(dir)?.collect::<io::Result<_>>().map(Some)
}

/// Whether `entry` is a directory (`true`) or a regular file (`false`); a link,
/// a FIFO, a device or a socket fails.
fn is_dir_entry(entry: &std::fs::DirEntry) -> io::Result<bool> {
    let kind = entry.file_type()?;
    if kind.is_dir() || kind.is_file() {
        Ok(kind.is_dir())
    } else {
        Err(refused(&entry.path()))
    }
}

/// Opened without following a link nor waiting on a FIFO or a device.
#[cfg(unix)]
pub(crate) fn open_scanned(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

/// The `symlink_metadata` check before it refused a link or a special file.
#[cfg(not(unix))]
pub(crate) fn open_scanned(path: &Path) -> io::Result<std::fs::File> {
    std::fs::File::open(path)
}

/// Does the regular file `path` name a path under one of `roots`? A file larger
/// than [`MAX_SCANNED_BYTES`] cannot vouch for its unit: it does. Anything but a
/// regular file fails before it is opened.
fn file_names_root(path: &Path, roots: &[Vec<u8>], ignored: &[Vec<u8>]) -> io::Result<bool> {
    use std::io::Read;
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(refused(path));
    }
    let file = open_scanned(path)?;
    if !file.metadata()?.is_file() {
        return Err(refused(path));
    }
    let mut bytes = Vec::new();
    file.take(MAX_SCANNED_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(bytes.len() as u64 > MAX_SCANNED_BYTES
        || roots.iter().any(|root| names_root(&bytes, root, ignored)))
}

/// Does one of `entries` kept by `pick` name a root? A picked entry must be a
/// regular file; a directory among the others is not read.
fn entries_name_root(
    entries: &[std::fs::DirEntry],
    pick: impl Fn(&Path) -> bool,
    roots: &[Vec<u8>],
    ignored: &[Vec<u8>],
) -> io::Result<bool> {
    let mut names = false;
    for entry in entries {
        let path = entry.path();
        if !pick(&path) {
            continue;
        }
        if is_dir_entry(entry)? {
            return Err(refused(&path));
        }
        names |= file_names_root(&path, roots, ignored)?;
    }
    Ok(names)
}

pub(crate) fn is_dep_info(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "d")
}

/// What one layout of a cloned `debug/` holds.
#[derive(Default)]
struct Scan {
    /// Every unit with a fingerprint: its name in the report, its key, its
    /// fingerprint directory and the resolved directory that must hold it.
    units: Vec<(String, Option<String>, PathBuf, PathBuf)>,
    /// The keys of the units that name the checkout.
    foreign: BTreeSet<String>,
    /// Build-script units, compile or run: package and key.
    scripts: Vec<(String, String)>,
}

/// Remove, in the cloned `debug` directory, the fingerprint of every unit that
/// names a file of `foreign_root` (the checkout the clone was built in), except
/// paths under `ignored` (that build's own `debug/`, whose paths Cargo relocates).
/// Nothing is followed: a link or a special file anywhere it reads fails, and so
/// does an entry it cannot read.
pub(crate) fn drop_foreign_units(
    debug: &Path,
    foreign_root: &Path,
    ignored: &[PathBuf],
) -> io::Result<PortabilityReport> {
    let root = forms(foreign_root);
    let ignored: Vec<Vec<u8>> = ignored.iter().flat_map(|path| forms(path)).collect();
    if std::fs::symlink_metadata(debug).is_ok_and(|meta| !meta.is_dir()) {
        return Err(refused(debug));
    }
    // A target two Cargo versions built holds both layouts: both are checked.
    let mut scan = scan_v1(debug, &root, &ignored)?;
    let v2 = scan_v2(&debug.join(BUILD_DIR), &root, &ignored)?;
    scan.units.extend(v2.units);
    scan.foreign.extend(v2.foreign);
    scan.scripts.extend(v2.scripts);
    // A build script's compile and its run are two units, of either layout: a
    // foreign one drops every build-script unit of its package.
    let packages: BTreeSet<String> = scan
        .scripts
        .iter()
        .filter(|(_, key)| scan.foreign.contains(key))
        .map(|(package, _)| package.clone())
        .collect();
    for (package, key) in &scan.scripts {
        if packages.contains(package) {
            scan.foreign.insert(key.clone());
        }
    }
    let mut dropped = Vec::new();
    for (name, key, fingerprint, home) in &scan.units {
        if !key.as_ref().is_some_and(|key| scan.foreign.contains(key)) {
            continue;
        }
        // Only a fingerprint directory of this very clone is removed.
        let own = std::fs::symlink_metadata(fingerprint).is_ok_and(|meta| meta.is_dir())
            && fingerprint
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .is_some_and(|parent| &parent == home);
        if !own {
            return Err(io::Error::other(format!(
                "{} is not a unit of {}",
                fingerprint.display(),
                debug.display()
            )));
        }
        std::fs::remove_dir_all(fingerprint)?;
        dropped.push(name.clone());
    }
    dropped.sort();
    Ok(PortabilityReport {
        units: scan.units.len(),
        dropped,
    })
}

/// The layout up to Cargo 1.99: `.fingerprint/<pkg>-<hash>`, rustc's dep-info
/// in `deps/`, build scripts in `build/<pkg>-<hash>`. A unit's key is its hash.
fn scan_v1(debug: &Path, root: &[Vec<u8>], ignored: &[Vec<u8>]) -> io::Result<Scan> {
    let mut scan = Scan::default();
    let fingerprints = debug.join(FINGERPRINT_DIR);
    if let Some(entries) = dir_entries(&fingerprints)? {
        let inside = fingerprints.canonicalize()?;
        for entry in entries {
            if !is_dir_entry(&entry)? {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let key = unit_hash(&name).map(str::to_string);
            let files = dir_entries(&entry.path())?.unwrap_or_default();
            if let Some(key) = &key {
                if entries_name_root(&files, |_| true, root, ignored)? {
                    scan.foreign.insert(key.clone());
                }
            }
            scan.units.push((name, key, entry.path(), inside.clone()));
        }
    }
    // rustc's own dep-info keeps the `env!` values Cargo leaves out of its own.
    let deps = dir_entries(&debug.join(DEPS_DIR))?.unwrap_or_default();
    for entry in &deps {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(hash) = name.strip_suffix(".d").and_then(unit_hash) else {
            continue;
        };
        if entries_name_root(std::slice::from_ref(entry), |_| true, root, ignored)? {
            scan.foreign.insert(hash.to_string());
        }
    }
    for entry in dir_entries(&debug.join(BUILD_DIR))?.unwrap_or_default() {
        if !is_dir_entry(&entry)? {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let (Some(hash), Some((package, _))) = (unit_hash(&name), name.rsplit_once('-')) else {
            continue;
        };
        // A build script's run output, and its compile's dep-info (`env!` in build.rs).
        let files = dir_entries(&entry.path())?.unwrap_or_default();
        let v1 = |path: &Path| {
            path.file_name().is_some_and(|name| name == "output") || is_dep_info(path)
        };
        // `build/<pkg>/` of the other layout, whose name happens to end like a hash.
        if !files.iter().any(|file| v1(&file.path())) && is_v2_package(&entry.path())? {
            continue;
        }
        scan.scripts.push((package.to_string(), hash.to_string()));
        if entries_name_root(&files, v1, root, ignored)? {
            scan.foreign.insert(hash.to_string());
        }
    }
    Ok(scan)
}

/// The fingerprint directory of every unit of `debug`, in either layout; a link
/// is neither listed nor followed.
pub(crate) fn unit_fingerprint_dirs(debug: &Path) -> Vec<PathBuf> {
    let real_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let entries = move |dir: PathBuf| {
        real_dir(&dir)
            .then(|| std::fs::read_dir(dir))
            .into_iter()
            .flatten()
            .flatten()
            .flatten()
            .filter(is_real_dir)
            .map(|entry| entry.path())
    };
    let v2 = entries(debug.join(BUILD_DIR))
        .flat_map(entries)
        .map(|unit| unit.join(UNIT_FINGERPRINT))
        .filter(move |fingerprint| real_dir(fingerprint));
    entries(debug.join(FINGERPRINT_DIR)).chain(v2).collect()
}

/// A `build/<pkg>/` holding units of the layout from Cargo 1.100: a unit with a
/// `fingerprint` entry of any kind (the scan refuses one that is not a directory).
fn is_v2_package(dir: &Path) -> io::Result<bool> {
    for unit in dir_entries(dir)?.unwrap_or_default() {
        if unit.file_type()?.is_dir()
            && std::fs::symlink_metadata(unit.path().join(UNIT_FINGERPRINT)).is_ok()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The layout from Cargo 1.100, one directory per unit,
/// `build/<pkg>/<hash>/{fingerprint,out,run}`: a foreign unit loses its
/// `fingerprint/`. A unit's key is `<pkg>/<hash>`. A unit whose fingerprint is
/// already gone is not counted, but its build script still marks its package.
fn scan_v2(build: &Path, root: &[Vec<u8>], ignored: &[Vec<u8>]) -> io::Result<Scan> {
    let mut scan = Scan::default();
    let Some(packages) = dir_entries(build)? else {
        return Ok(scan);
    };
    let inside = build.canonicalize()?;
    for package in packages {
        if !is_dir_entry(&package)? || !is_v2_package(&package.path())? {
            continue;
        }
        let name = package.file_name().to_string_lossy().into_owned();
        for unit in dir_entries(&package.path())?.unwrap_or_default() {
            if !is_dir_entry(&unit)? {
                continue;
            }
            let hash = unit.file_name().to_string_lossy().into_owned();
            let fingerprint = dir_entries(&unit.path().join(UNIT_FINGERPRINT))?;
            let out = dir_entries(&unit.path().join(UNIT_OUT))?.unwrap_or_default();
            let run = dir_entries(&unit.path().join(UNIT_RUN))?;
            let fingerprint_files = fingerprint.as_deref().unwrap_or_default();
            let named = |entries: &[std::fs::DirEntry], prefixes: &[&str]| {
                entries.iter().any(|entry| {
                    let file = entry.file_name().to_string_lossy().into_owned();
                    prefixes.iter().any(|prefix| file.starts_with(prefix))
                })
            };
            let script = run.is_some()
                || named(fingerprint_files, &["build-script-", "run-build-script-"])
                || named(&out, &["build_script_build"]);
            let printed = |path: &Path| {
                path.file_name()
                    .is_some_and(|name| name == "stdout" || name == "output")
            };
            let key = format!("{name}/{hash}");
            // Its fingerprint, rustc's dep-info in `out/` (`env!` values) and a
            // build script's printed lines.
            let names = entries_name_root(fingerprint_files, |_| true, root, ignored)?
                | entries_name_root(&out, is_dep_info, root, ignored)?
                | entries_name_root(run.as_deref().unwrap_or_default(), printed, root, ignored)?;
            if names {
                scan.foreign.insert(key.clone());
            }
            if script {
                scan.scripts.push((name.clone(), key.clone()));
            }
            if fingerprint.is_some() {
                let home = inside.join(&name).join(&hash);
                let dir = unit.path().join(UNIT_FINGERPRINT);
                scan.units.push((key.clone(), Some(key), dir, home));
            }
        }
    }
    Ok(scan)
}

/// A directory entry that is a directory itself, not a link to one.
fn is_real_dir(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|kind| kind.is_dir())
}

/// The first symlink found under `root` (never followed), if any.
pub(crate) fn first_symlink(root: &Path) -> io::Result<Option<PathBuf>> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let meta = match std::fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound && dir == root => {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        if meta.is_symlink() {
            return Ok(Some(dir));
        }
        if !meta.is_dir() {
            continue;
        }
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Ok(Some(entry.path()));
            }
            if kind.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(None)
}

/// Give each of `files` (relative paths, the same content in both checkouts) in
/// `lane_root` the mtime it has in `seed_root`, so Cargo sees what the seed built
/// from as unchanged. A file that differs in kind or size is left as it is (it
/// rebuilds). Returns how many were aligned.
pub(crate) fn align_mtimes(lane_root: &Path, seed_root: &Path, files: &[PathBuf]) -> usize {
    let mut aligned = 0;
    for file in files {
        let (Ok(seed), Ok(lane)) = (
            std::fs::symlink_metadata(seed_root.join(file)),
            std::fs::symlink_metadata(lane_root.join(file)),
        ) else {
            continue;
        };
        if !seed.is_file() || !lane.is_file() || seed.len() != lane.len() {
            continue;
        }
        let Ok(modified) = seed.modified() else {
            continue;
        };
        if set_mtime(lane_root, file, modified).is_ok() {
            aligned += 1;
        }
    }
    aligned
}

/// Date `file` (relative to `root`, a tree a worker writes) through directories
/// opened without following a link: no link, FIFO or device is ever dated.
#[cfg(unix)]
fn set_mtime(root: &Path, file: &Path, time: std::time::SystemTime) -> io::Result<()> {
    let missing = || io::Error::from(io::ErrorKind::NotFound);
    let name = file.file_name().ok_or_else(missing)?;
    let parent = file.parent().unwrap_or(Path::new(""));
    let dir = crate::core::rooted_fd::Dir::open_path(root, parent, false)?.ok_or_else(missing)?;
    dir.open_regular(name)?
        .ok_or_else(missing)?
        .set_modified(time)
}

/// Opened for writing (Windows needs it to set a time), never truncated.
#[cfg(not(unix))]
fn set_mtime(root: &Path, file: &Path, time: std::time::SystemTime) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(root.join(file))
        .and_then(|handle| handle.set_modified(time))
}

/// Give each regular file of `files` (relative to `root`) the mtime `time`;
/// symlinks are not followed. Returns how many were dated.
pub(crate) fn touch_files(root: &Path, files: &[PathBuf], time: std::time::SystemTime) -> usize {
    files
        .iter()
        .filter(|file| set_mtime(root, file, time).is_ok())
        .count()
}

#[cfg(test)]
#[path = "task_worker_seed_portable_test.rs"]
mod tests;
