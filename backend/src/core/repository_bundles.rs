//! KT-2202 — export bundles a team commits in its repository, wherever it keeps
//! them: `<folder>/<slug>/<slug>.kronn-artifact.json` (or `.kronn-workflow.json`).
//! They are read from the commit `HEAD` names, never from the working tree: an
//! uncommitted edit, an untracked file, a symlink or a special file placed in
//! the checkout is not a bundle of the repository. A bundle is known by its
//! git object id, so telling whether it moved reads no content at all.
//! An export kept as a folder (`<slug>/kronn-artifact.json`) is known by the object ids of
//! every file of that folder.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::process::{Output, Stdio};
use std::sync::{LazyLock, Mutex};

use anyhow::Context;

use crate::core::bundle_folder::{self, Files};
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
    /// What the working copy holds of a bundle published since, as `oid` once committed.
    pub working: Option<String>,
    /// A commit before held what was published: what came after is a later change.
    pub superseded: bool,
}

/// A regular file of the commit: its path below `root`, object id and size.
struct Committed {
    path: String,
    oid: String,
    size: u64,
}

/// The display name a bundle declares, read without building the whole
/// document: every other field is skipped. In a folder, the object is the file.
fn declared_name(
    kind: ProjectRepositoryResourceKind,
    folder: bool,
    bytes: &[u8],
) -> Option<String> {
    #[derive(Default, serde::Deserialize)]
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
        #[serde(flatten)]
        own: Named,
    }
    let envelope: Envelope = serde_json::from_slice(bytes).ok()?;
    let name = match (kind, folder) {
        (ProjectRepositoryResourceKind::Artifact, true) => envelope.own.title,
        (_, true) => envelope.own.name,
        (ProjectRepositoryResourceKind::Artifact, false) => envelope.artifact?.title,
        (_, false) => envelope.workflow?.name,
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

/// The committed files below `root`, or only `path`, from `git ls-tree HEAD`: regular files
/// only (no symlink, no submodule).
fn committed(root: &Path, only: Option<&str>) -> Vec<Committed> {
    committed_at(root, "HEAD", only)
}

fn committed_at(root: &Path, revision: &str, only: Option<&str>) -> Vec<Committed> {
    // lane-git-allow: reads the registered project checkout's commit, no worktree.
    let mut command = crate::core::cmd::project_git_cmd();
    command.arg("-C").arg(root).args([
        "--literal-pathspecs",
        "ls-tree",
        "-r",
        "-z",
        "--long",
        revision,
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
        .collect()
}

/// An export kept as a folder, in the commit.
struct Folder<'a> {
    /// The folder and its `/`.
    base: &'a str,
    manifest: &'a str,
    files: Vec<&'a Committed>,
}

/// Whether the bundle at `path` is a folder.
fn in_folder(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or_default();
    bundle_folder::manifest_field(file).is_some()
}

fn folder_oid<'f>(base: &str, files: impl Iterator<Item = (&'f String, &'f String)>) -> String {
    let lines: String = files
        .filter(|(path, _)| path[base.len()..] != *crate::core::bundle_readme::FILE)
        .map(|(path, oid)| format!("{oid} {}\n", &path[base.len()..]))
        .collect();
    crate::core::repository_resources::sha256(lines.as_bytes())
}

impl<'a> Folder<'a> {
    /// The export whose manifest is at `path`; `None` over the import's limit.
    fn of(tree: &'a [Committed], path: &'a str) -> Option<Self> {
        let base = &path[..path.rfind('/')? + 1];
        let files: Vec<&Committed> = tree
            .iter()
            .filter(|file| file.path.starts_with(base))
            .collect();
        let size: u64 = files.iter().map(|file| file.size).sum();
        (size <= MAX_BUNDLE_BYTES as u64).then_some(Self {
            base,
            manifest: path,
            files,
        })
    }

    /// One id for the whole folder: it changes with any of its files but the README, not
    /// with its place.
    fn oid(&self) -> String {
        let files = self.files.iter().map(|file| (&file.path, &file.oid));
        folder_oid(self.base, files)
    }

    /// The file that gives the object its name.
    fn definition(&self, kind: ProjectRepositoryResourceKind) -> Option<&'a Committed> {
        let file = match kind {
            ProjectRepositoryResourceKind::Artifact => "artifact.json",
            _ => "workflow.json",
        };
        let path = format!("{}{file}", self.base);
        self.files.iter().copied().find(|file| file.path == path)
    }

    /// The export as the JSON an import reads.
    fn content(&self, root: &Path) -> anyhow::Result<Vec<u8>> {
        Ok(self.read(root)?.0)
    }

    /// [`Self::content`], and the files it is made of.
    fn read(&self, root: &Path) -> anyhow::Result<(Vec<u8>, BTreeSet<String>)> {
        let mut read = Files::new();
        for (file, bytes) in self.files.iter().zip(read_blobs(root, &self.files)?) {
            read.insert(file.path.clone(), bytes);
        }
        let (bundle, named) = bundle_folder::unpack_named(&read, self.manifest)?;
        Ok((serde_json::to_vec(&bundle)?, named))
    }
}

fn base_of(path: &str) -> &str {
    &path[..path.rfind('/').map_or(0, |at| at + 1)]
}

/// Gives `input` to `command`, which answers while it still reads.
fn answer(command: &mut std::process::Command, input: String) -> std::io::Result<Output> {
    let mut git = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdin = git.stdin.take();
    let asking = std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(input.as_bytes());
        }
    });
    let output = git.wait_with_output();
    let _ = asking.join();
    output
}

/// The object ids `git add` would give these files of the working copy; `None` when one is
/// not there.
fn working_oids(root: &Path, paths: &[String]) -> Option<Vec<String>> {
    if paths
        .iter()
        .any(|path| path.contains('\n') || !root.join(path).is_file())
    {
        return None;
    }
    // lane-git-allow: hashes files of the registered project checkout, writes nothing.
    let mut git = crate::core::cmd::project_git_cmd();
    git.arg("-C")
        .arg(root)
        .args(["hash-object", "--stdin-paths"]);
    let asked = paths.iter().map(|path| format!("{path}\n")).collect();
    let output = answer(&mut git, asked).ok()?;
    let oids: Vec<String> = String::from_utf8(output.stdout)
        .ok()?
        .lines()
        .map(str::to_string)
        .collect();
    (output.status.success() && oids.len() == paths.len()).then_some(oids)
}

fn working_oid(root: &Path, base: &str, paths: &[String]) -> Option<String> {
    let oids = working_oids(root, paths)?;
    Some(folder_oid(base, paths.iter().zip(&oids)))
}

/// How many commits of a folder are searched for what was published.
const MAX_HISTORY: &str = "50";

/// Whether a commit of HEAD held the folder of `path` as `oid`.
fn was_committed(root: &Path, path: &str, oid: &str) -> bool {
    let base = base_of(path);
    // lane-git-allow: reads the registered project checkout's commits, no worktree.
    let output = crate::core::cmd::project_git_cmd()
        .arg("-C")
        .arg(root)
        .args([
            "--literal-pathspecs",
            "log",
            "-n",
            MAX_HISTORY,
            "--format=%H",
            "--",
        ])
        .arg(base.trim_end_matches('/'))
        .output();
    let Ok(output) = output else {
        return false;
    };
    let commits = String::from_utf8_lossy(&output.stdout);
    commits.lines().any(|commit| {
        let tree = committed_at(root, commit, Some(base.trim_end_matches('/')));
        let files = tree.iter().filter(|file| file.path.starts_with(base));
        folder_oid(base, files.map(|file| (&file.path, &file.oid))) == oid
    })
}

/// The first of these files git would leave out of a commit.
fn ignored(root: &Path, paths: &[&String]) -> anyhow::Result<Option<String>> {
    // lane-git-allow: asks about paths of the registered project checkout, writes nothing.
    let mut git = crate::core::cmd::project_git_cmd();
    git.arg("-C")
        .arg(root)
        .args(["check-ignore", "-z", "--stdin"]);
    let asked = paths.iter().map(|path| format!("{path}\0")).collect();
    let output = answer(&mut git, asked)?;
    // 1: none of them is ignored.
    anyhow::ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "Git could not say which files it ignores: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let first = output.stdout.split(|byte| *byte == 0).next();
    let first = first.filter(|path| !path.is_empty());
    Ok(first.map(|path| String::from_utf8_lossy(path).into_owned()))
}

/// A bundle written where it sat.
pub struct Placed {
    /// Its manifest: a single file becomes a folder in the same place.
    pub path: String,
    pub oid: String,
    /// The files that make `oid`, those of others in the folder included.
    pub paths: Vec<String>,
    /// The ones written.
    pub written: Vec<String>,
}

/// What was read before writing over a bundle.
pub struct Over<'a> {
    /// The object id this Kronn last imported or published.
    pub known: &'a str,
    /// What it wrote there since.
    pub last: Option<&'a crate::db::repository_bundles::Published>,
    /// The fingerprint of the later commit a person agreed to replace.
    pub replace: Option<&'a str>,
    /// The README the new one was made from.
    pub readme: &'a crate::core::repository_readme::Found,
}

/// Writes the export `files` (by path in its own folder) over the bundle HEAD holds at `path`.
/// A later commit is replaced only when a person agreed to that one. A change nobody committed
/// never is, nor is any file that belongs to no export, even beside it.
pub fn publish_over(
    root: &Path,
    path: &str,
    files: Files,
    over: &Over<'_>,
) -> anyhow::Result<Placed> {
    use crate::core::bundle_readme::FILE;
    use crate::core::fs_guard;
    let base = base_of(path);
    let folder = base.trim_end_matches('/');
    let tree = committed(root, Some(folder));
    let missing = || format!("« {path} » is not a bundle committed in this repository");
    // In a folder, only what its manifest names is the export's.
    let (head, mut in_head) = if in_folder(path) {
        let tracked = tree.iter().any(|file| file.path == path);
        let found = Folder::of(&tree, path).filter(|_| tracked);
        let found = found.with_context(missing)?;
        (found.oid(), found.read(root)?.1)
    } else {
        let (head, _) = read_in(root, &tree, path)?.with_context(missing)?;
        (head, BTreeSet::from([path.to_string()]))
    };
    let agreed = crate::core::repository_resources::fingerprint(&head);
    anyhow::ensure!(
        head.as_str() == over.known
            || over.last.is_some_and(|last| last.oid == head)
            || over.replace == Some(agreed.as_str()),
        "The repository has a later version of « {path} »: compare before replacing it"
    );
    let tracked: HashMap<&str, &str> = tree
        .iter()
        .map(|file| (file.path.as_str(), file.oid.as_str()))
        .collect();
    let (readme, mut writes) = (format!("{base}{FILE}"), Files::new());
    // Written by its own rules below, even when a step takes its text for a prompt.
    in_head.remove(&readme);
    for (file, bytes) in files {
        writes.insert(format!("{base}{file}"), bytes);
    }
    let text = writes.remove(&readme);
    let size: usize = writes.values().map(Vec::len).sum();
    anyhow::ensure!(
        size <= MAX_BUNDLE_BYTES,
        "This export is over the limit of an import"
    );
    let there = |file: &String| std::fs::symlink_metadata(root.join(file)).is_ok();
    let last_paths = over.last.map_or(&[][..], |last| &last.paths);
    let asked: BTreeSet<&String> = in_head
        .iter()
        .chain(last_paths)
        .chain(writes.keys())
        .collect();
    let asked: Vec<String> = asked
        .into_iter()
        .filter(|file| root.join(file).is_file())
        .cloned()
        .collect();
    // Before their ids: a file edited after this read is not the one that is replaced.
    let last_written = over.last.map_or(&[][..], |last| &last.written);
    let mut before: HashMap<&String, Vec<u8>> = HashMap::new();
    for file in in_head.iter().chain(last_written) {
        if let Some(bytes) = fs_guard::guarded_read(root, &root.join(file))? {
            before.insert(file, bytes);
        }
    }
    let oids = working_oids(root, &asked).context("The files there could not be read")?;
    let now: HashMap<&String, &String> = asked.iter().zip(&oids).collect();
    // The files that are the export's, and so may be replaced or removed: those written last
    // time while nobody changed them, else those HEAD holds, as it holds them.
    let untouched = over.last.filter(|last| {
        let present = last.paths.iter().map(|file| Some((file, *now.get(file)?)));
        present
            .collect::<Option<Vec<_>>>()
            .is_some_and(|files| folder_oid(base, files.into_iter()) == last.oid)
    });
    let own: BTreeSet<&String> = match untouched {
        Some(last) => last.written.iter().collect(),
        None => in_head.iter().collect(),
    };
    for file in &own {
        let as_committed =
            now.get(*file).map(|oid| oid.as_str()) == tracked.get(file.as_str()).copied();
        anyhow::ensure!(
            untouched.is_some() || as_committed,
            "« {file} » has changes that are not committed: commit or undo them first"
        );
    }
    for file in writes.keys().filter(|file| !own.contains(file)) {
        anyhow::ensure!(
            !there(file),
            "« {file} » is there and is no file of this export"
        );
    }
    let new: Vec<&String> = writes
        .keys()
        .filter(|file| !tracked.contains_key(file.as_str()))
        .collect();
    if let Some(file) = ignored(root, &new)? {
        anyhow::bail!("Git ignores « {file} »: it would be missing from the commit");
    }
    let manifest = writes
        .keys()
        .find(|file| in_folder(file) && base_of(file) == base);
    let manifest = manifest.context("This export has no manifest")?.clone();
    let again = committed(root, Some(folder));
    let same = again.iter().map(|file| (&file.path, &file.oid));
    anyhow::ensure!(
        same.eq(tree.iter().map(|file| (&file.path, &file.oid))),
        "The repository changed meanwhile: try again"
    );
    for (file, bytes) in &writes {
        let at = root.join(file);
        if own.contains(file) {
            let seen = before.get(file).map_or(&[][..], Vec::as_slice);
            fs_guard::guarded_replace_if_unchanged_keeping_mode(root, &at, bytes, seen)
                .map_err(anyhow::Error::msg)?;
        } else {
            let placed =
                fs_guard::guarded_write_new(root, &at, bytes).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(placed, "« {file} » appeared meanwhile: it was left alone");
        }
    }
    for file in own.iter().filter(|file| !writes.contains_key(**file)) {
        let gone = root.join(file);
        let now = fs_guard::guarded_read(root, &gone)?;
        anyhow::ensure!(
            now.is_none() || now.as_ref() == before.get(*file),
            "« {file} » changed meanwhile: it was left alone"
        );
        match fs_guard::guarded_remove_file(root, &gone) {
            Ok(()) => crate::core::repository_resources::remove_empty_parents(root, &gone),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => anyhow::bail!("« {file} » could not be removed: {error}"),
        }
    }
    if let Some(text) = text {
        let placed = crate::core::repository_readme::place(root, &readme, &text, over.readme);
        if let Err(error) = placed {
            tracing::warn!("The README of {path} was not written: {error}");
        }
    }
    let written: Vec<String> = writes.into_keys().collect();
    // The files of others in this folder are part of what an import reads.
    let others = tracked.keys().map(|file| file.to_string());
    let paths: BTreeSet<String> = others
        .filter(|file| *file != readme && root.join(file).is_file())
        .chain(written.iter().cloned())
        .collect();
    let paths: Vec<String> = paths.into_iter().collect();
    let oid = working_oid(root, base, &paths).context("The files written could not be read")?;
    Ok(Placed {
        path: manifest,
        oid,
        paths,
        written,
    })
}

/// The bytes of several committed blobs, from one `git`.
fn read_blobs(root: &Path, blobs: &[&Committed]) -> anyhow::Result<Vec<Vec<u8>>> {
    // lane-git-allow: reads the registered project checkout's commit, no worktree.
    let mut git = crate::core::cmd::project_git_cmd()
        .arg("-C")
        .arg(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let asked: String = blobs.iter().map(|blob| format!("{}\n", blob.oid)).collect();
    let mut stdin = git.stdin.take().context("git takes no input")?;
    // Apart: git answers while it still reads what is asked.
    let asking = std::thread::spawn(move || stdin.write_all(asked.as_bytes()));
    let mut out = std::io::BufReader::new(git.stdout.take().context("git gives no output")?);
    let mut read = || -> anyhow::Result<Vec<Vec<u8>>> {
        let mut contents = Vec::new();
        for blob in blobs {
            let mut header = String::new();
            out.read_line(&mut header)?;
            anyhow::ensure!(
                header.trim_end() == format!("{} blob {}", blob.oid, blob.size),
                "« {} » could not be read in the commit",
                blob.path
            );
            let mut bytes = vec![0; blob.size as usize + 1];
            out.read_exact(&mut bytes)?;
            bytes.pop();
            contents.push(bytes);
        }
        Ok(contents)
    };
    let contents = read();
    drop(out);
    let _ = asking.join();
    let _ = git.wait();
    contents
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

/// Every bundle the commit `HEAD` holds below `root`, by path. `published`: the ones this Kronn
/// wrote again since.
pub fn discover(
    root: &Path,
    published: &HashMap<String, crate::db::repository_bundles::Published>,
) -> Vec<FoundBundle> {
    let mut found = Vec::new();
    let mut budget = NAME_READ_BUDGET;
    let tree = committed(root, None);
    let folders = bundle_folder::outermost(tree.iter().map(|blob| blob.path.as_str()));
    for blob in &tree {
        let Some((kind, slug)) = bundle_path_kind(&blob.path) else {
            continue;
        };
        if blob.size > MAX_BUNDLE_BYTES as u64 {
            continue;
        }
        if found.len() == MAX_BUNDLES {
            tracing::warn!("Repository bundles past {MAX_BUNDLES} are not listed");
            break;
        }
        let in_folder = in_folder(&blob.path);
        let (oid, named) = if in_folder {
            if !folders.contains(&blob.path.as_str()) {
                continue;
            }
            let Some(folder) = Folder::of(&tree, &blob.path) else {
                continue;
            };
            (folder.oid(), folder.definition(kind))
        } else {
            (blob.oid.clone(), Some(blob))
        };
        let name = named.and_then(|blob| {
            let key = (
                blob.oid.clone(),
                kind == ProjectRepositoryResourceKind::Artifact,
            );
            if let Some(name) = NAMES.lock().ok().and_then(|names| names.get(&key).cloned()) {
                return name;
            }
            if blob.size > NAME_READ_MAX || blob.size > budget {
                return None;
            }
            budget -= blob.size;
            // A blob that could not be read is tried again next time.
            let name = declared_name(kind, in_folder, &read_blob(root, blob)?);
            if let Ok(mut names) = NAMES.lock() {
                if names.len() >= MAX_CACHED {
                    names.clear();
                }
                names.insert(key, name.clone());
            }
            name
        });
        let pending = published
            .get(&blob.path)
            .filter(|published| published.oid != oid);
        let working =
            pending.and_then(|published| working_oid(root, base_of(&blob.path), &published.paths));
        let superseded = pending.is_some_and(|published| {
            in_folder
                && working.as_ref() != Some(&published.oid)
                && was_committed(root, &blob.path, &published.oid)
        });
        found.push(FoundBundle {
            name: name.unwrap_or_else(|| slug.to_string()),
            slug: slug.to_string(),
            kind,
            working,
            superseded,
            oid,
            path: blob.path.clone(),
        });
    }
    found
}

/// The object id and the bytes an import reads of the committed bundle at `path`.
fn read_at(root: &Path, path: &str) -> anyhow::Result<Option<(String, Vec<u8>)>> {
    if bundle_path_kind(path).is_none() {
        return Ok(None);
    }
    // One path: the file, or the folder that holds it.
    let only = match path.rsplit_once('/') {
        Some((folder, _)) if in_folder(path) => folder,
        _ => path,
    };
    read_in(root, &committed(root, Some(only)), path)
}

/// [`read_at`] in files listed already.
fn read_in(
    root: &Path,
    tree: &[Committed],
    path: &str,
) -> anyhow::Result<Option<(String, Vec<u8>)>> {
    let Some(blob) = tree.iter().find(|blob| blob.path == path) else {
        return Ok(None);
    };
    if in_folder(path) {
        return match Folder::of(tree, path) {
            Some(folder) => Ok(Some((folder.oid(), folder.content(root)?))),
            None => Ok(None),
        };
    }
    if blob.size > MAX_BUNDLE_BYTES as u64 {
        return Ok(None);
    }
    Ok(read_blob(root, blob).map(|bytes| (blob.oid.clone(), bytes)))
}

/// The JSON of the committed bundle at `path` below `root`.
pub fn read_bundle(root: &Path, path: &str) -> anyhow::Result<Option<Vec<u8>>> {
    Ok(read_at(root, path)?.map(|(_, bytes)| bytes))
}

/// The object id of the committed bundle at `path`, when `content` is exactly
/// what it holds: an import records the bundle it really read, never a claim.
pub fn committed_oid_of(root: &Path, path: &str, content: &[u8]) -> anyhow::Result<String> {
    let (oid, bytes) = read_at(root, path)?.ok_or_else(|| {
        anyhow::anyhow!("« {path} » is not a bundle committed in this repository")
    })?;
    if bytes != content {
        anyhow::bail!(
            "The repository's « {path} » changed since it was read: open it again from the Repository panel"
        );
    }
    Ok(oid)
}

/// The row of one bundle: repository only until an import made a copy that
/// still exists, then which side moved since that import.
pub fn bundle_row(found: FoundBundle, imported: Option<ImportedCopy>) -> RepositoryBundle {
    let live = imported.filter(|copy| copy.current_fingerprint.is_some());
    let mut uncommitted = false;
    let status = match &live {
        None => ProjectRepositoryResourceStatus::RepositoryOnly,
        Some(copy) => {
            let mut then = (&copy.bundle_oid, &copy.target_fingerprint);
            let mut now = &found.oid;
            if let Some(published) = &copy.published {
                uncommitted =
                    found.oid == copy.bundle_oid && found.working.as_ref() == Some(&published.oid);
                if uncommitted {
                    now = &published.oid;
                }
                if uncommitted || found.superseded || published.oid == found.oid {
                    then = (&published.oid, &published.target_fingerprint);
                }
            }
            let repository_moved = then.0 != now;
            let kronn_moved = copy
                .current_fingerprint
                .as_ref()
                .is_none_or(|now| crate::db::repository_bundles::moved(then.1, now));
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
        uncommitted,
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
            working: None,
            superseded: false,
        }
    }

    fn copy(sha: &str, recorded: &str, current: Option<&str>) -> Option<ImportedCopy> {
        Some(ImportedCopy {
            target_id: "page".into(),
            bundle_oid: sha.into(),
            target_fingerprint: recorded.into(),
            imported_at: chrono::Utc::now(),
            published: None,
            current_fingerprint: current.map(str::to_string),
        })
    }

    #[test]
    fn a_bundle_name_is_a_string_or_the_slug_shows() {
        let artifact = ProjectRepositoryResourceKind::Artifact;
        let workflow = ProjectRepositoryResourceKind::Workflow;
        let read = |kind, text: &str| declared_name(kind, false, text.as_bytes());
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
