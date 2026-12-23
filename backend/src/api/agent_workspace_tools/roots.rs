//! KT-2103 — the roots an HTTP agent's file tools reach in a room turn, built from
//! the room's access decision: the same shape as a native agent's broker roots.

use std::path::{Component, Path, PathBuf};

use super::Refusal;
use crate::acp::BrokerRoot;
use crate::agents::tools::ToolCall;

/// Tools whose `path` is checked against the roots; the rest stay in the own root.
const WRITE_TOOLS: [&str; 4] = ["write_file", "edit_file", "edit_lines", "insert_after_line"];
const READ_TOOLS: [&str; 5] = [
    "read_file",
    "list_files",
    "git_status",
    "git_diff",
    "git_log",
];
/// Tools that walk from their glob's literal folder, with the field holding it.
const SEARCH_TOOLS: [(&str, &str); 2] = [("search_text", "path_glob"), ("find_files", "pattern")];

/// Where one HTTP agent's file tools may read and write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRoots {
    /// The own root first; empty refuses every path.
    pub roots: Vec<BrokerRoot>,
    /// Accès complet: the agents' instruction files are editable too.
    pub instructions_open: bool,
    /// Accès complet in a room: `git_commit` commits in a root it may write (KT-2400).
    pub commit_open: bool,
}

/// A path settled inside one root, relative to it.
#[derive(Debug, PartialEq, Eq)]
pub struct Resolved {
    pub root: PathBuf,
    pub relative: String,
}

impl HttpRoots {
    /// The roots of a launch: what the plan opens, and at Accès complet every
    /// registered project in `registered`, those in `read_grants` read-only.
    pub fn build(
        work_dir: &Path,
        checkouts: &[crate::agents::read_only_repos::VerifiedCheckout],
        registered: Option<&[PathBuf]>,
        read_grants: &[PathBuf],
    ) -> Self {
        let mut roots = match crate::agents::read_only_repos::native_room_roots(work_dir, checkouts)
        {
            Ok(roots) => roots,
            // Kronn's data is never a workspace; any other refusal keeps the
            // own root alone, as before the access levels.
            Err(_) if crate::agents::read_only_repos::overlaps_protected_dir(work_dir) => {
                Vec::new()
            }
            Err(_) => single_root(work_dir, false).roots,
        };
        if let Some(paths) = registered.filter(|_| !roots.is_empty()) {
            let read_only: Vec<PathBuf> = read_grants
                .iter()
                .filter_map(|path| path.canonicalize().ok())
                .collect();
            for path in paths {
                if let Some(mut root) =
                    crate::agents::read_only_repos::registered_project_root(path)
                {
                    // A read grant stays read at every level, as `edit_access` says (KT-2103).
                    if read_only.contains(&root.path) {
                        root.writable = false;
                    }
                    if !roots.iter().any(|known| known.path == root.path) {
                        roots.push(root);
                    }
                }
            }
        }
        Self {
            commit_open: registered.is_some() && !roots.is_empty(),
            roots,
            instructions_open: registered.is_some(),
        }
    }

    /// Settle every file of one commit: they must all be writable in one root.
    /// Returns that root and the paths relative to it.
    pub fn resolve_commit(
        &self,
        files: &[String],
        path: Option<&serde_json::Value>,
    ) -> Result<(PathBuf, Vec<String>), String> {
        // git_status returns a repository plus relative names. If a caller
        // selects that repository, never fall back to the primary checkout.
        let selected = match path {
            None => None,
            Some(value) => {
                let path = value
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("refused: `path` must name a repository root")?;
                let resolved = self.resolve(path, true).map_err(|why| why.message())?;
                if resolved.relative != "." {
                    return Err("refused: use the repository root from git_status as `path`".into());
                }
                Some(resolved.root)
            }
        };
        let mut target: Option<(PathBuf, String)> = None;
        let mut relative = Vec::with_capacity(files.len());
        for file in files {
            if file.trim() != file {
                return Err(
                    "refused: name each file exactly without surrounding whitespace".into(),
                );
            }
            let absolute;
            let name = match &selected {
                Some(root) => {
                    absolute = root.join(file);
                    absolute.to_str().ok_or("refused: invalid commit path")?
                }
                None => file.as_str(),
            };
            let resolved = self
                .resolve(name, true)
                .map_err(|refusal| refusal.message())?;
            if selected.as_ref().is_some_and(|root| root != &resolved.root) {
                return Err("refused: `files` and `path` must name the same repository".into());
            }
            // `git add <folder>` would take what lies below it, which no check saw.
            if resolved.root.join(&resolved.relative).is_dir() {
                return Err(format!(
                    "refused: `{file}` is a folder; name each file to commit"
                ));
            }
            match &target {
                Some((root, first)) if *root != resolved.root => {
                    return Err(format!(
                        "refused: one commit is one repository; `{first}` is in {} and `{file}` in {}. Commit each repository with its own git_commit call.",
                        root.display(),
                        resolved.root.display()
                    ))
                }
                Some(_) => {}
                None => target = Some((resolved.root.clone(), file.clone())),
            }
            relative.push(resolved.relative);
        }
        let (root, _) = target.ok_or("refused: `files` must name at least one path".to_string())?;
        Ok((root, relative))
    }

    /// KT-2426: suggest an absolute path for a sibling the room has already
    /// opened. Never walk the parent or run the rejected call. Recheck the
    /// suggestion like any other absolute path, including read-only grants.
    pub fn sibling_retry_path(&self, call: &ToolCall) -> Option<String> {
        let write = WRITE_TOOLS.contains(&call.name.as_str());
        if !write && !READ_TOOLS.contains(&call.name.as_str()) {
            return None;
        }
        let own = self.roots.iter().find(|root| root.own)?;
        let mut parts = Path::new(call.arguments["path"].as_str()?).components();
        let (Some(Component::ParentDir), Some(Component::Normal(name))) =
            (parts.next(), parts.next())
        else {
            return None;
        };
        let sibling = self.roots.iter().find(|root| {
            !root.own
                && root.path.file_name() == Some(name)
                && root.path.parent() == own.path.parent()
        })?;
        let mut wanted = sibling.path.clone();
        for part in parts {
            let Component::Normal(segment) = part else {
                return None;
            };
            wanted.push(segment);
        }
        let path = wanted.to_str()?;
        let checked = self.resolve(path, write).ok()?;
        (checked.root == sibling.path).then(|| path.to_owned())
    }

    /// Settle `requested` (relative to the own root, or absolute) for a read or,
    /// with `write`, a change.
    pub fn resolve(&self, requested: &str, write: bool) -> Result<Resolved, Refusal> {
        let own = self
            .roots
            .iter()
            .find(|root| root.own)
            .ok_or(Refusal::NoWorkspace)?;
        let raw = Path::new(requested);
        if raw
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(Refusal::OutsideWorkspace(requested.to_string()));
        }
        let wanted = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            own.path.join(raw)
        };
        let outside = || Refusal::OutsideRoots(requested.to_string());
        let resolved = crate::acp::permission_broker::resolve_location(&own.path, &wanted)
            .ok_or_else(outside)?;
        // A link with nothing behind it would be created wherever it points.
        if std::fs::symlink_metadata(&wanted).is_ok_and(|meta| meta.file_type().is_symlink())
            && wanted.canonicalize().is_err()
        {
            return Err(outside());
        }
        let protected = crate::core::trust_sandbox::protected_dirs();
        if protected
            .iter()
            .any(|dir| resolved.starts_with(dir) || (write && dir.starts_with(&resolved)))
        {
            return Err(Refusal::KronnData(requested.to_string()));
        }
        // Judged below the root that holds each path: the folders a root sits in
        // never count (a project under `~/credentials`).
        let secret = |path: &Path| match self
            .roots
            .iter()
            .filter(|root| path.starts_with(&root.path))
            .max_by_key(|root| root.path.components().count())
        {
            Some(root) => crate::acp::secret_files::is_secret_path_below(&root.path, path),
            None => crate::acp::secret_files::is_secret_path(path),
        };
        if secret(&wanted) || secret(&resolved) {
            return Err(Refusal::SecretFile(requested.to_string()));
        }
        let root = self
            .roots
            .iter()
            .filter(|root| resolved.starts_with(&root.path))
            .max_by_key(|root| root.path.components().count())
            .ok_or_else(outside)?;
        if write && !root.writable {
            return Err(Refusal::ReadOnlyRoot(requested.to_string()));
        }
        let relative = resolved
            .strip_prefix(&root.path)
            .map_err(|_| outside())?
            .to_path_buf();
        if write
            && crate::agents::read_only_repos::write_is_closed(
                &root.path,
                &resolved,
                &relative,
                root.own,
                &root.hooks,
                root.branch.as_deref(),
                self.instructions_open,
            )
        {
            return Err(Refusal::ClosedPath(requested.to_string()));
        }
        let relative = super::listed_path(&relative, cfg!(windows));
        Ok(Resolved {
            root: root.path.clone(),
            relative: if relative.is_empty() {
                ".".into()
            } else {
                relative
            },
        })
    }

    /// The call with its `path` settled in the root that holds it: that root and
    /// the call to run there. `None` leaves a call with no path in the own root.
    pub fn scope_call(&self, call: &ToolCall) -> Result<Option<(PathBuf, ToolCall)>, Refusal> {
        if self.roots.is_empty() {
            return Err(Refusal::NoWorkspace);
        }
        // A search walks the own root from its glob's literal folder: that folder
        // is checked like a read, and the call stays in the own root.
        if let Some((_, field)) = SEARCH_TOOLS.iter().find(|(name, _)| *name == call.name) {
            let start = call.arguments[*field]
                .as_str()
                .map(super::glob_scope_path)
                .filter(|prefix| !prefix.is_empty());
            if let Some(start) = start {
                self.resolve(&start, false)?;
            }
            return Ok(None);
        }
        let write = WRITE_TOOLS.contains(&call.name.as_str());
        if !write && !READ_TOOLS.contains(&call.name.as_str()) {
            return Ok(None);
        }
        let Some(path) = call.arguments["path"].as_str() else {
            return Ok(None);
        };
        let resolved = self.resolve(path, write)?;
        let mut scoped = call.clone();
        scoped.arguments["path"] = serde_json::Value::String(resolved.relative);
        Ok(Some((resolved.root, scoped)))
    }
}

/// KT-2103 — the single root (a step, an audit, a worker room, a project-less
/// room) closes what a room's own root closes: credentials, links to them,
/// executables and hooks, Kronn's data. An audit or a worker edits the agents'
/// instruction files it delivers (`instructions_open`).
pub fn single_root(root: &Path, instructions_open: bool) -> HttpRoots {
    HttpRoots {
        roots: root
            .canonicalize()
            .map(|path| {
                // A shared directory (the home, the temp dir) is read, never written.
                let writable = !crate::agents::read_only_repos::is_shared_directory(&path);
                vec![BrokerRoot::new(path, writable, true)]
            })
            .unwrap_or_default(),
        instructions_open,
        commit_open: false,
    }
}

#[cfg(all(test, feature = "full-tests", unix))] // links made with std::os::unix::fs::symlink
mod tests {
    use super::*;
    use crate::agents::read_only_repos::VerifiedCheckout;
    use crate::models::AgentType;

    struct Fixture {
        _temp: tempfile::TempDir,
        own: PathBuf,
        code: PathBuf,
        read: PathBuf,
        other: PathBuf,
        stray: PathBuf,
    }

    fn repo(parent: &Path, name: &str) -> PathBuf {
        let dir = parent.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        dir.canonicalize().unwrap()
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let stray = parent.join("stray");
        std::fs::create_dir(&stray).unwrap();
        Fixture {
            own: repo(&parent, "own"),
            code: repo(&parent, "code"),
            read: repo(&parent, "read"),
            other: repo(&parent, "other"),
            stray: stray.canonicalize().unwrap(),
            _temp: temp,
        }
    }

    fn checkout(own: &Path, path: &Path, writable: bool) -> VerifiedCheckout {
        let opened =
            VerifiedCheckout::verify(&AgentType::Ollama, own, &path.to_string_lossy()).unwrap();
        if writable {
            opened.writable().unwrap()
        } else {
            opened
        }
    }

    /// Standard and Confiance: the room's own repository, a `code` project and a
    /// `read` project.
    fn standard(f: &Fixture) -> HttpRoots {
        let checkouts = [
            checkout(&f.own, &f.code, true),
            checkout(&f.own, &f.read, false),
        ];
        HttpRoots::build(&f.own, &checkouts, None, &[])
    }

    /// Accès complet: every registered project, `other` included.
    fn full(f: &Fixture) -> HttpRoots {
        HttpRoots::build(
            &f.own,
            &[],
            Some(&[
                f.own.clone(),
                f.code.clone(),
                f.read.clone(),
                f.other.clone(),
            ]),
            &[],
        )
    }

    fn at(root: &Path, relative: &str) -> String {
        root.join(relative).to_string_lossy().into_owned()
    }

    #[test]
    fn a_relative_path_stays_in_the_own_root_at_every_level() {
        let f = fixture();
        for roots in [standard(&f), full(&f)] {
            for write in [false, true] {
                let resolved = roots.resolve("src/lib.rs", write).unwrap();
                assert_eq!(resolved.root, f.own);
                assert_eq!(resolved.relative, "src/lib.rs");
            }
        }
    }

    #[test]
    fn an_absolute_path_is_settled_in_the_opened_root_that_holds_it() {
        let f = fixture();
        let roots = standard(&f);
        let resolved = roots.resolve(&at(&f.code, "src/new.rs"), true).unwrap();
        assert_eq!(
            (resolved.root, resolved.relative.as_str()),
            (f.code.clone(), "src/new.rs")
        );
        let read = roots.resolve(&at(&f.read, "README.md"), false).unwrap();
        assert_eq!(read.root, f.read);
    }

    #[test]
    fn a_read_grant_stays_read_at_full_access() {
        let f = fixture();
        let registered = [f.own.clone(), f.read.clone(), f.other.clone()];
        let roots = HttpRoots::build(
            &f.own,
            &[],
            Some(&registered),
            std::slice::from_ref(&f.read),
        );
        assert!(roots.resolve(&at(&f.read, "README.md"), false).is_ok());
        assert_eq!(
            roots.resolve(&at(&f.read, "README.md"), true),
            Err(Refusal::ReadOnlyRoot(at(&f.read, "README.md")))
        );
        assert!(roots.resolve(&at(&f.other, "new.txt"), true).is_ok());
    }

    #[test]
    fn a_read_root_is_never_written() {
        let f = fixture();
        assert_eq!(
            standard(&f).resolve(&at(&f.read, "README.md"), true),
            Err(Refusal::ReadOnlyRoot(at(&f.read, "README.md")))
        );
    }

    #[test]
    fn outside_every_opened_root_is_refused_at_standard_and_open_at_full() {
        let f = fixture();
        let target = at(&f.other, "src/main.rs");
        for write in [false, true] {
            assert_eq!(
                standard(&f).resolve(&target, write),
                Err(Refusal::OutsideRoots(target.clone()))
            );
            assert_eq!(full(&f).resolve(&target, write).unwrap().root, f.other);
        }
        // Accès complet is every registered project, not the whole disk.
        let stray = at(&f.stray, "notes.txt");
        assert_eq!(
            full(&f).resolve(&stray, false),
            Err(Refusal::OutsideRoots(stray))
        );
    }

    #[test]
    fn a_credential_file_is_refused_at_every_level_and_for_both_directions() {
        let f = fixture();
        for roots in [standard(&f), full(&f)] {
            for path in [".env", ".env.local", ".ssh/id_rsa", "deploy/.npmrc"] {
                for write in [false, true] {
                    assert!(
                        matches!(roots.resolve(path, write), Err(Refusal::SecretFile(_))),
                        "{path} write={write}"
                    );
                }
            }
            let absolute = at(&f.code, ".env");
            assert!(matches!(
                roots.resolve(&absolute, false),
                Err(Refusal::SecretFile(_)) | Err(Refusal::OutsideRoots(_))
            ));
        }
        assert!(matches!(
            full(&f).resolve(&at(&f.other, ".env"), false),
            Err(Refusal::SecretFile(_))
        ));
    }

    #[test]
    fn what_git_and_the_agents_run_is_never_written() {
        let f = fixture();
        for roots in [standard(&f), full(&f)] {
            for path in [
                ".git/hooks/pre-commit",
                ".git/config",
                ".claude/settings.json",
                ".mcp.json",
                ".husky/pre-commit",
            ] {
                // `.mcp.json` is a credential file first, a closed name second.
                assert!(
                    matches!(
                        roots.resolve(path, true),
                        Err(Refusal::ClosedPath(_) | Refusal::SecretFile(_))
                    ),
                    "{path}"
                );
                // Reading a hook is not changing it (the credential files stay shut).
                if !matches!(path, ".git/config" | ".mcp.json") {
                    assert!(roots.resolve(path, false).is_ok(), "{path} read");
                }
            }
        }
        assert!(matches!(
            standard(&f).resolve(&at(&f.code, ".git/hooks/x"), true),
            Err(Refusal::ClosedPath(_))
        ));
        assert!(matches!(
            full(&f).resolve(&at(&f.other, ".claude/settings.json"), true),
            Err(Refusal::ClosedPath(_))
        ));
    }

    #[test]
    fn an_instruction_file_is_editable_only_at_full_access() {
        let f = fixture();
        for name in ["CLAUDE.md", "AGENTS.md"] {
            assert!(
                matches!(
                    standard(&f).resolve(name, true),
                    Err(Refusal::ClosedPath(_))
                ),
                "{name}"
            );
            assert!(standard(&f).resolve(name, false).is_ok());
            assert!(full(&f).resolve(name, true).is_ok(), "{name}");
        }
    }

    #[test]
    fn traversal_and_links_cannot_leave_the_roots() {
        let f = fixture();
        std::os::unix::fs::symlink(&f.stray, f.own.join("to-stray")).unwrap();
        std::os::unix::fs::symlink(&f.other, f.own.join("to-other")).unwrap();
        std::os::unix::fs::symlink(f.stray.join("missing"), f.own.join("dangling")).unwrap();
        for roots in [standard(&f), full(&f)] {
            for escape in ["../other/x", "src/../../other/x", &at(&f.own, "../stray/x")] {
                assert!(
                    matches!(
                        roots.resolve(escape, false),
                        Err(Refusal::OutsideWorkspace(_))
                    ),
                    "{escape}"
                );
            }
            for link in ["to-stray/notes.txt", "dangling"] {
                for write in [false, true] {
                    assert!(
                        matches!(roots.resolve(link, write), Err(Refusal::OutsideRoots(_))),
                        "{link} write={write}"
                    );
                }
            }
        }
        // A link into a project the level opens lands in that project's rules.
        assert!(standard(&f).resolve("to-other/x", false).is_err());
        assert_eq!(full(&f).resolve("to-other/x", false).unwrap().root, f.other);
    }

    #[test]
    fn a_search_starts_only_where_a_read_may_go() {
        let f = fixture();
        std::os::unix::fs::symlink(&f.stray, f.own.join("to-stray")).unwrap();
        let call = |name: &str, field: &str, glob: &str| {
            let mut arguments = serde_json::json!({ "query": "token" });
            arguments[field] = serde_json::Value::String(glob.into());
            ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments,
            }
        };
        for roots in [standard(&f), full(&f)] {
            for (name, field) in SEARCH_TOOLS {
                assert!(
                    matches!(
                        roots.scope_call(&call(name, field, "to-stray/**/*.yml")),
                        Err(Refusal::OutsideRoots(_))
                    ),
                    "{name}"
                );
                for inside in ["src/**/*.rs", "**/*.rs"] {
                    assert_eq!(roots.scope_call(&call(name, field, inside)), Ok(None));
                }
            }
        }
    }

    /// A root under a folder named like a credential still resolves its ordinary
    /// files, and still refuses its own credentials.
    #[test]
    fn a_root_under_a_credential_named_folder_resolves_its_ordinary_files() {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap().join("credentials");
        std::fs::create_dir_all(&parent).unwrap();
        let own = repo(&parent, "myapp");
        std::fs::write(own.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::write(own.join("a.rs"), "fn a() {}\n").unwrap();
        let roots = HttpRoots::build(&own, &[], None, &[]);
        assert!(roots.resolve("a.rs", false).is_ok());
        assert!(matches!(
            roots.resolve(".env", false),
            Err(Refusal::SecretFile(_))
        ));
    }

    /// A glob with no wildcard is a path: it is checked whole.
    #[test]
    fn an_exact_path_glob_is_checked_whole() {
        let f = fixture();
        std::os::unix::fs::symlink(&f.stray, f.own.join("to-stray.d")).unwrap();
        std::fs::write(f.own.join(".env"), "TOKEN=x\n").unwrap();
        std::fs::create_dir(f.own.join("sub")).unwrap();
        std::fs::write(f.own.join("sub/.env"), "TOKEN=x\n").unwrap();
        let call = |name: &str, field: &str, glob: &str| {
            let mut arguments = serde_json::json!({ "query": "token" });
            arguments[field] = serde_json::Value::String(glob.into());
            ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments,
            }
        };
        for roots in [standard(&f), full(&f)] {
            for (name, field) in SEARCH_TOOLS {
                for secret in [".env", "sub/.env"] {
                    let scoped = roots.scope_call(&call(name, field, secret));
                    assert!(
                        matches!(scoped, Err(Refusal::SecretFile(_))),
                        "{name} {secret}: {scoped:?}"
                    );
                }
                let outside = roots.scope_call(&call(name, field, "to-stray.d"));
                assert!(
                    matches!(outside, Err(Refusal::OutsideRoots(_))),
                    "{name}: {outside:?}"
                );
                let up = roots.scope_call(&call(name, field, ".."));
                assert!(up.is_err(), "{name}: {up:?}");
            }
        }
    }

    /// A dotted folder before a wildcard is a folder: it is checked like a read.
    #[test]
    fn a_search_from_a_dotted_folder_is_checked_like_a_read() {
        let f = fixture();
        std::os::unix::fs::symlink(&f.stray, f.own.join("to-stray.d")).unwrap();
        std::fs::create_dir(f.own.join(".ssh")).unwrap();
        let call = |name: &str, field: &str, glob: &str| {
            let mut arguments = serde_json::json!({ "query": "token" });
            arguments[field] = serde_json::Value::String(glob.into());
            ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments,
            }
        };
        for roots in [standard(&f), full(&f)] {
            for (name, field) in SEARCH_TOOLS {
                let outside = roots.scope_call(&call(name, field, "to-stray.d/**/*.yml"));
                assert!(
                    matches!(outside, Err(Refusal::OutsideRoots(_))),
                    "{name}: {outside:?}"
                );
                let secret = roots.scope_call(&call(name, field, ".ssh/**"));
                assert!(
                    matches!(secret, Err(Refusal::SecretFile(_))),
                    "{name}: {secret:?}"
                );
                assert_eq!(
                    roots.scope_call(&call(name, field, "src/main.rs")),
                    Ok(None)
                );
            }
        }
    }

    #[test]
    #[serial_test::serial] // KRONN_DATA_DIR is process-wide
    fn kronn_data_is_closed_at_every_level() {
        let f = fixture();
        let data = f.own.join("kronn-data");
        std::fs::create_dir(&data).unwrap();
        // Built first: a root holding the data directory is not built at all, so
        // this is the second line, for a directory that appears inside a root.
        let built = [standard(&f), full(&f)];
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &data);
        let outcomes: Vec<_> = built
            .iter()
            .flat_map(|roots| {
                [false, true].map(|write| {
                    (
                        roots.resolve("kronn-data/kronn.db", write),
                        roots.resolve(&at(&f.own, "kronn-data"), write),
                    )
                })
            })
            .collect();
        match previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        for (inside, directory) in outcomes {
            assert!(matches!(inside, Err(Refusal::KronnData(_))), "{inside:?}");
            assert!(
                matches!(directory, Err(Refusal::KronnData(_))),
                "{directory:?}"
            );
        }
    }

    #[test]
    fn scope_call_runs_the_call_in_the_root_that_holds_its_path() {
        let f = fixture();
        let call = |name: &str, path: String| ToolCall {
            id: "c".into(),
            name: name.into(),
            arguments: serde_json::json!({ "path": path, "content": "x" }),
        };
        let roots = standard(&f);
        let (root, scoped) = roots
            .scope_call(&call("write_file", at(&f.code, "a/b.rs")))
            .unwrap()
            .unwrap();
        assert_eq!(root, f.code);
        assert_eq!(scoped.arguments["path"], "a/b.rs");
        assert_eq!(scoped.arguments["content"], "x");
        // No path (or a tool that takes none) stays in the own root.
        let none = ToolCall {
            id: "c".into(),
            name: "git_status".into(),
            arguments: serde_json::json!({}),
        };
        assert_eq!(roots.scope_call(&none), Ok(None));
        assert!(roots
            .scope_call(&call("read_file", at(&f.other, "x")))
            .is_err());
        // No own root at all refuses everything, a path-less call included.
        let closed = HttpRoots {
            roots: Vec::new(),
            instructions_open: false,
            commit_open: false,
        };
        assert_eq!(closed.scope_call(&none), Err(Refusal::NoWorkspace));
    }
}
