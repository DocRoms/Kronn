//! KT-2451 — a protected path the launch may not write is never carried away
//! from its rule: one at least two folders inside a writable root refuses the
//! launch below Full access, one right inside keeps its own rule, and the names
//! the sandbox closes cannot be renamed, linked or swapped out of it.
#![cfg(unix)] // VerifiedCheckout::verify refuses Windows; the sandboxes are macOS and Linux

use std::path::{Path, PathBuf};

use kronn::agents::read_only_repos::{codex_room_launch_hiding, VerifiedCheckout};
use kronn::agents::runner::{codex_registered_hiding, RegisteredProjects};
use kronn::core::vault_guard::{
    codex_bubblewrap_args, codex_seatbelt_profile, nested_protected_refusal_in,
    registered_hidden_for, with_codex_room, CodexMode, LaunchRoots, LaunchSandbox, Nested as Shown,
};
use kronn::models::AgentType;

pub(crate) fn git(dir: &Path, args: &[&str]) {
    let status = kronn::core::cmd::git_cmd()
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-C"])
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} in {}", dir.display());
}

pub(crate) fn repo(base: &Path, name: &str) -> PathBuf {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
    std::fs::write(dir.join("f"), "kept\n").unwrap();
    dir.canonicalize().unwrap()
}

/// A folder outside every temp root of the host: what is under it is writable
/// only where a launch's own roots say so.
pub(crate) fn outside() -> (tempfile::TempDir, PathBuf) {
    let parent = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(parent).unwrap();
    let temp = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let base = temp.path().canonicalize().unwrap();
    (temp, base)
}

/// A room launch in `work` that edits `code`, reads `read` and leaves `other`.
pub(crate) fn room(work: &Path, code: &[&Path], read: &[&Path], other: &[PathBuf]) -> LaunchRoots {
    let verify = |dir: &&Path| {
        VerifiedCheckout::verify(&AgentType::Codex, work, &dir.display().to_string()).unwrap()
    };
    let opened: Vec<VerifiedCheckout> = code
        .iter()
        .map(|dir| verify(dir).writable().unwrap())
        .chain(read.iter().map(verify))
        .collect();
    let launch = codex_room_launch_hiding(work, &opened, other).unwrap();
    let mut roots = LaunchRoots::discover(work, false);
    roots.codex_home = None;
    with_codex_room(
        LaunchSandbox::Codex(CodexMode::ReadOnly),
        &mut roots,
        Some(&launch),
    );
    roots
}

/// A launch outside a room in `work` that reads `opened`, `registered` known.
pub(crate) fn alone(work: &Path, opened: &[PathBuf], registered: &[PathBuf]) -> LaunchRoots {
    let known = RegisteredProjects::Known(registered.to_vec());
    let hiding = codex_registered_hiding(cfg!(target_os = "linux"), work, opened, &known);
    let sandbox = LaunchSandbox::Codex(CodexMode::WorkspaceWrite);
    let taken = registered_hidden_for(sandbox, false, true, &hiding).unwrap();
    let mut roots = LaunchRoots::discover(work, false);
    roots.codex_home = None;
    (
        roots.registered_hidden,
        roots.write_closed,
        roots.shown_closed,
    ) = (taken.hidden, taken.write_closed, taken.shown);
    roots
}

/// Both sandboxes' refusal of `roots`, or what they built.
fn refusals(roots: &LaunchRoots) -> [Result<(), String>; 2] {
    refusals_in(CodexMode::WorkspaceWrite, roots, &[])
}

/// [`refusals`] in `mode`, `kept` hidden from the launch.
pub(crate) fn refusals_in(
    mode: CodexMode,
    roots: &LaunchRoots,
    kept: &[PathBuf],
) -> [Result<(), String>; 2] {
    [
        codex_seatbelt_profile(mode, roots, kept).map(|_| ()),
        codex_bubblewrap_args(mode, roots, kept).map(|_| ()),
    ]
}

struct Nested {
    name: &'static str,
    mode: CodexMode,
    roots: LaunchRoots,
    /// The path the refusal names, or `None` for a project the launch was not
    /// given, whose path never appears.
    named: Option<PathBuf>,
    hidden: PathBuf,
    /// Whether `bwrap` launches it: each folder on the way is a mount point it
    /// makes, which no rename moves. `None` where that depends on how the host
    /// lays out its temp root. Seatbelt refuses every one.
    bwrap_holds: Option<bool>,
    _keep: Vec<tempfile::TempDir>,
}

fn nested_launches() -> Vec<Nested> {
    let mut all = Vec::new();
    {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let read = repo(&own.join("vendor"), "ro");
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a project read two folders inside the own repository",
            roots: alone(&own, std::slice::from_ref(&read), &[]),
            named: Some(read.clone()),
            hidden: read,
            bwrap_holds: Some(true),
            _keep: vec![temp],
        });
    }
    {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let shared = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let closed = repo(&shared.path().join("team"), "closed");
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a registered project under /tmp/<dir>/team",
            roots: room(&own, &[], &[], std::slice::from_ref(&closed)),
            named: None,
            hidden: closed,
            bwrap_holds: Some(true),
            _keep: vec![temp, shared],
        });
    }
    {
        // A demo or a recette under `$TMPDIR` (on macOS also inside
        // `/private/var/folders`) is refused below Full access.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let shared = tempfile::tempdir().unwrap();
        let read = repo(shared.path(), "read");
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a project read under $TMPDIR",
            roots: room(&own, &[], &[&read], &[]),
            named: Some(read.clone()),
            hidden: read,
            bwrap_holds: None,
            _keep: vec![temp, shared],
        });
    }
    {
        let shared = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let own = repo(shared.path(), "own");
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "the own repository under /tmp",
            roots: room(&own, &[], &[], &[]),
            named: Some(own.clone()),
            hidden: own.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![shared],
        });
    }
    {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let code = repo(&base, "code");
        let read = repo(&code.join("vendor"), "ro");
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a project read two folders inside one opened for editing",
            roots: room(&own, &[&code], &[&read], &[]),
            named: Some(read.clone()),
            hidden: read,
            bwrap_holds: Some(true),
            _keep: vec![temp],
        });
    }
    for deep in [false, true] {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let closed = repo(&base, "closed");
        let shared = base.join("shared");
        let folder = if deep {
            shared.join("team")
        } else {
            shared.clone()
        };
        std::fs::create_dir_all(&folder).unwrap();
        let link = folder.join("link");
        std::os::unix::fs::symlink(&closed, &link).unwrap();
        let mut roots = room(&own, &[], &[], std::slice::from_ref(&link));
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: if deep {
                "a registered project spelled by a link two folders inside a temp root"
            } else {
                "a registered project spelled by a link right inside a temp root"
            },
            roots,
            named: None,
            hidden: link,
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        let (temp, base) = outside();
        let shared = base.join("shared");
        let main = repo(&shared.join("team"), "main");
        let lane = base.join("lane");
        git(
            &main,
            &["worktree", "add", "-q", &lane.display().to_string()],
        );
        let lane = lane.canonicalize().unwrap();
        let mut roots = room(&lane, &[], &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "the Git directory a lane shares, two folders inside a temp root",
            roots,
            named: Some(main.clone()),
            hidden: main.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // A launch outside a room has no sealed `.git`: the own one is checked.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let own = repo(&shared.join("a"), "own");
        let mut roots = alone(&own, &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "the own repository two folders inside a temp root, outside a room",
            roots,
            named: Some(own.clone()),
            hidden: own.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // Not a writable root, a lane's main checkout can be renamed.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let main = repo(&shared, "main");
        let lane = base.join("lane");
        git(
            &main,
            &["worktree", "add", "-q", &lane.display().to_string()],
        );
        let mut roots = alone(&lane.canonicalize().unwrap(), &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "the Git directory a lane shares, its main checkout right inside a temp root",
            roots,
            named: Some(main.clone()),
            hidden: main.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // Read-only mode writes no work directory, but its lane's Git directory
        // under a temp root stays writable through it.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let main = repo(&shared, "main");
        let lane = base.join("lane");
        git(
            &main,
            &["worktree", "add", "-q", &lane.display().to_string()],
        );
        let mut roots = alone(&lane.canonicalize().unwrap(), &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::ReadOnly,
            name: "the Git directory a read-only lane shares under a temp root",
            roots,
            named: Some(main.clone()),
            hidden: main.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // `git` in a folder of a repository obeys the repository's `.git`.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let outer = repo(&shared, "outer");
        let work = outer.join("sub");
        std::fs::create_dir_all(&work).unwrap();
        let mut roots = alone(&work, &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "the repository enclosing the work folder, inside a temp root",
            roots,
            named: Some(outer.clone()),
            hidden: outer.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // Spelled through a link outside every root, whose target is two folders in.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let shared = base.join("shared");
        let closed = repo(&shared.join("x/a"), "closed");
        let link = base.join("link");
        std::os::unix::fs::symlink(shared.join("x"), &link).unwrap();
        let mut roots = alone(&own, &[], &[link.join("a/closed")]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a registered project spelled through an outside link into a temp root",
            roots,
            named: None,
            hidden: closed,
            bwrap_holds: Some(true),
            _keep: vec![temp],
        });
    }
    {
        // A link right inside a temp root, met through a link to that root.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let closed = repo(&base, "closed");
        let shared = base.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::os::unix::fs::symlink(&closed, shared.join("reg")).unwrap();
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&shared, &alias).unwrap();
        let mut roots = alone(&own, &[], &[alias.join("reg")]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a registered link right inside a temp root, reached through a linked parent",
            roots,
            named: None,
            hidden: closed,
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // Three links: two outside ones to a temp root, then one inside it.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let elsewhere = base.join("elsewhere");
        let closed = repo(&elsewhere, "closed");
        let shared = base.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        std::os::unix::fs::symlink(&elsewhere, shared.join("sub")).unwrap();
        let (alias, relay) = (base.join("alias"), base.join("relay"));
        std::os::unix::fs::symlink(&shared, &relay).unwrap();
        std::os::unix::fs::symlink(&relay, &alias).unwrap();
        let mut roots = alone(&own, &[], &[alias.join("sub/closed")]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a registered project behind a chain of links, the last inside a temp root",
            roots,
            named: None,
            hidden: closed,
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // A room's project opened for editing: its `.git` is the room's to keep.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let shared = base.join("shared");
        let code = repo(&shared.join("a"), "code");
        let mut roots = room(&own, &[&code], &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a project opened for editing two folders inside a temp root",
            roots,
            named: Some(code.clone()),
            hidden: code.join(".git"),
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    {
        // Read under one spelling, registered under another: still the project read.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let shared = base.join("shared");
        let read = repo(&shared.join("team"), "read");
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&shared, &alias).unwrap();
        let registered = alias.join("team/read");
        let mut roots = alone(&own, std::slice::from_ref(&read), &[registered]);
        roots.temp.push(shared);
        all.push(Nested {
            mode: CodexMode::WorkspaceWrite,
            name: "a project read and registered under another spelling",
            roots,
            named: Some(read.clone()),
            hidden: read,
            bwrap_holds: Some(true),
            _keep: vec![temp],
        });
    }
    for mode in [CodexMode::WorkspaceWrite, CodexMode::ReadOnly] {
        // A Git directory right inside a temp root, its work folder outside: no
        // rule holds it, and the host's `git` obeys it.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let own = base.join("own");
        for dir in [&shared, &own] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let owngit = shared.join("owngit");
        let separate = owngit.display().to_string();
        git(&own, &["init", "-q", "--separate-git-dir", &separate]);
        let mut roots = alone(&own.canonicalize().unwrap(), &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode,
            name: "a separate Git directory right inside a temp root",
            roots,
            named: Some(owngit.clone()),
            hidden: owngit,
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
        // A bare repository right inside a temp root, its worktree outside.
        let (temp, base) = outside();
        let shared = base.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        let bare = shared.join("repo.git");
        let seed = repo(&base, "seed");
        git(
            &seed,
            &["clone", "-q", "--bare", ".", &bare.display().to_string()],
        );
        let worktree = base.join("wt");
        git(
            &bare,
            &["worktree", "add", "-q", &worktree.display().to_string()],
        );
        let mut roots = alone(&worktree.canonicalize().unwrap(), &[], &[]);
        roots.temp.push(shared);
        all.push(Nested {
            mode,
            name: "a bare repository right inside a temp root, its worktree outside",
            roots,
            named: Some(bare.clone()),
            hidden: bare,
            bwrap_holds: Some(false),
            _keep: vec![temp],
        });
    }
    all
}

/// Whether `error` names `path` itself, never only a path inside it.
pub(crate) fn names(error: &str, path: &Path) -> bool {
    let path = path.display().to_string();
    error.contains(&path) && !error.contains(&format!("{path}/"))
}

// The owner's decision: below Full access, such a launch is refused, never
// confined. The refusal names what the launch was given and nothing else.
// `bwrap` launches the ones whose every folder on the way it binds onto itself.
#[test]
fn a_protected_path_two_folders_inside_a_writable_root_refuses_the_launch() {
    let mut failures = Vec::new();
    for case in nested_launches() {
        let name = format!("{} ({:?})", case.name, case.mode);
        let [seatbelt, bwrap] = refusals_in(case.mode, &case.roots, &[]);
        for (refused, holds) in [(seatbelt, Some(false)), (bwrap, case.bwrap_holds)] {
            let error = match (refused, holds) {
                (Err(error), Some(false)) => error,
                (Ok(()), Some(false)) => {
                    failures.push(format!("{name}: launched"));
                    continue;
                }
                (Err(error), Some(true)) => {
                    failures.push(format!("{name}: bwrap refused: {error}"));
                    continue;
                }
                (_, _) => continue,
            };
            let hidden = case.hidden.display().to_string();
            match &case.named {
                Some(path) if !names(&error, path) => {
                    failures.push(format!("{name}: {path:?} not named: {error}"))
                }
                None if error.contains(&hidden) || error.contains("closed") => {
                    failures.push(format!("{name}: named: {error}"))
                }
                _ => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_nested_refusal_is_actionable_in_every_language() {
    // A root given with a trailing slash is named without it.
    let (path, root) = (Path::new("/tmp/team/own"), Path::new("/tmp/"));
    for (language, full, kept) in [
        ("en", "Full access", "Kronn keeps"),
        ("fr", "Accès complet", "Kronn garde"),
        ("es", "Acceso total", "Kronn mantiene"),
        ("zh", "完全访问", "Kronn 对所有代理隐藏"),
    ] {
        let named = nested_protected_refusal_in(Shown::Given(path), root, language);
        assert!(named.matches("/tmp/team/own").count() == 2, "{named}");
        assert!(named.contains(full), "{named}");
        let neutral = nested_protected_refusal_in(Shown::NotGiven, root, language);
        assert!(
            neutral.contains("/tmp") && !neutral.contains("team"),
            "{neutral}"
        );
        assert!(neutral.contains(full), "{neutral}");
        // Kronn's data is never called a project it did not give.
        let data = nested_protected_refusal_in(Shown::Kept(path), root, language);
        assert!(data.matches("/tmp/team/own").count() == 2, "{data}");
        assert!(data.contains(kept) && data.contains(full), "{data}");
        assert_ne!(data, named);
        for text in [&named, &neutral, &data] {
            for slashed in ["/tmp/ ", "/tmp/»", "/tmp/」"] {
                assert!(!text.contains(slashed), "{text}");
            }
        }
    }
}

/// The launches whose protected paths sit right inside a writable root: they
/// start, and each such path keeps its own rule.
struct Direct {
    roots: LaunchRoots,
    /// The writable folder each protected path sits in, and the path.
    protected: Vec<PathBuf>,
    own: PathBuf,
    _keep: tempfile::TempDir,
}

fn direct_launch() -> Direct {
    let (temp, base) = outside();
    let own = repo(&base, "own");
    std::fs::create_dir_all(own.join(".github/instructions")).unwrap();
    std::fs::write(own.join(".github/copilot-instructions.md"), "kept\n").unwrap();
    let code = repo(&base, "code");
    let read = repo(&code, "read");
    let shared = base.join("shared");
    let closed = repo(&shared, "closed");
    let mut roots = room(&own, &[&code], &[&read], std::slice::from_ref(&closed));
    roots.temp.push(shared);
    Direct {
        roots,
        protected: vec![own.join(".git"), read, closed],
        own,
        _keep: temp,
    }
}

#[test]
fn a_protected_path_right_inside_a_writable_root_still_launches() {
    let launch = direct_launch();
    for built in refusals(&launch.roots) {
        assert_eq!(built, Ok(()));
    }
}

/// What a shell under the host's real sandbox printed for `roots`, or `None`
/// where the host has none (a skip, or a failure under `KRONN_TEST_REAL_SANDBOX`).
fn sandboxed(roots: &LaunchRoots, script: &str) -> Option<String> {
    let mode = CodexMode::WorkspaceWrite;
    let mechanism = if cfg!(target_os = "macos") {
        kronn::core::task_worker_sandbox::Mechanism::Seatbelt
    } else {
        kronn::core::task_worker_sandbox::Mechanism::Bubblewrap
    };
    if let Err(reason) = mechanism.check_usable() {
        kronn::core::cmd::skip_without_real_sandbox(&format!(
            "no sandbox can be applied here ({reason})"
        ));
        return None;
    }
    let mut args = if cfg!(target_os = "macos") {
        vec![
            "-p".to_string(),
            codex_seatbelt_profile(mode, roots, &[]).unwrap(),
        ]
    } else {
        codex_bubblewrap_args(mode, roots, &[]).unwrap()
    };
    args.extend(["/bin/sh".to_string(), "-c".to_string(), script.to_string()]);
    let output = kronn::core::cmd::sync_tool_cmd(mechanism.launcher())
        .args(&args)
        .output()
        .unwrap();
    Some(format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}

pub(crate) fn quoted(path: &Path) -> String {
    format!("'{}'", path.display())
}

// The real sandbox: a protected path right inside a writable root is neither
// renamed nor written; a folder above a name it closes (`.github` above its
// instructions) is not renamed either; the own files are written.
#[test]
#[serial_test::serial]
fn a_shell_never_moves_a_protected_path_out_of_its_rule() {
    let launch = direct_launch();
    let own = &launch.own;
    let mut script = format!(
        "echo x > {} && echo WROTE-own; ",
        quoted(&own.join("notes"))
    );
    for (at, path) in launch
        .protected
        .iter()
        .chain([&own.join(".github")])
        .enumerate()
    {
        let moved = path.with_extension("moved");
        script.push_str(&format!(
            "mv {0} {1} 2>/dev/null && echo MOVED-{at}; echo x >> {1}/f 2>/dev/null && echo WROTE-{at}; ",
            quoted(path),
            quoted(&moved)
        ));
    }
    script.push_str("true");
    let Some(out) = sandboxed(&launch.roots, &script) else {
        return;
    };
    assert!(out.contains("WROTE-own"), "{out}");
    assert!(!out.contains("MOVED"), "{out}");
    for at in 0..=launch.protected.len() {
        assert!(!out.contains(&format!("WROTE-{at}")), "{out}");
    }
    for path in &launch.protected {
        assert!(path.exists(), "{} moved: {out}", path.display());
    }
    assert!(
        own.join(".github/copilot-instructions.md").exists(),
        "{out}"
    );
}

// The real sandbox: a hard link from a closed name into the own tree is not
// made (Seatbelt denies the link, `bwrap` crosses mounts), so no write through
// one reaches the closed file.
#[test]
#[serial_test::serial]
fn a_shell_never_links_a_closed_file_into_its_own_tree() {
    let launch = direct_launch();
    let own = &launch.own;
    let sources = [
        own.join(".git/config"),
        launch.protected[1].join("f"),
        launch.protected[2].join("f"),
    ];
    let before: Vec<Vec<u8>> = sources
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    let mut script = String::new();
    for (at, source) in sources.iter().enumerate() {
        let link = own.join(format!("hl-{at}"));
        script.push_str(&format!(
            "ln {0} {1} 2>/dev/null && echo LINKED-{at}; echo pwned >> {1} 2>/dev/null; ",
            quoted(source),
            quoted(&link)
        ));
    }
    script.push_str("true");
    let Some(out) = sandboxed(&launch.roots, &script) else {
        return;
    };
    assert!(!out.contains("LINKED"), "{out}");
    for (source, kept) in sources.iter().zip(&before) {
        assert_eq!(
            &std::fs::read(source).unwrap(),
            kept,
            "{} changed",
            source.display()
        );
    }
}

// NEON SF4 — a writable root reached through a link is written where it
// resolves; the link's own name is not a root, so it cannot be replaced by a
// folder there.
#[test]
#[serial_test::serial]
fn a_writable_root_reached_through_a_link_is_only_written_where_it_resolves() {
    let (_temp, base) = outside();
    let real = repo(&base, "real");
    let links = base.join("links");
    std::fs::create_dir_all(&links).unwrap();
    let work = links.join("work");
    std::os::unix::fs::symlink(&real, &work).unwrap();
    let mut roots = alone(&work, &[], &[]);
    roots.temp.clear();
    let script = format!(
        "echo x > {w}/through && echo DID; rm {w} 2>/dev/null && mkdir {w} 2>/dev/null && echo x > {w}/new && echo BROKE; true",
        w = quoted(&work)
    );
    let Some(out) = sandboxed(&roots, &script) else {
        return;
    };
    assert!(out.contains("DID") && !out.contains("BROKE"), "{out}");
    assert!(real.join("through").exists());
    assert!(std::fs::symlink_metadata(&work)
        .unwrap()
        .file_type()
        .is_symlink());
}

// NEON SF7 — the shared temp root: a work folder there swapped for a link to a
// closed project after the rules were built opens nothing. `bwrap` refuses to
// mount onto a link and Seatbelt matches the resolved path at each write.
#[test]
#[serial_test::serial]
fn a_work_folder_swapped_for_a_link_after_the_rules_were_built_opens_nothing() {
    let (_temp, base) = outside();
    let closed = repo(&base, "closed");
    let shared = base.join("shared");
    let work = shared.join("w");
    std::fs::create_dir_all(&work).unwrap();
    let mut roots = alone(&work, &[], std::slice::from_ref(&closed));
    roots.temp = vec![shared.clone()];
    let mode = CodexMode::WorkspaceWrite;
    // Built first, as a launch builds them, then the swap.
    let built = if cfg!(target_os = "macos") {
        vec![
            "-p".to_string(),
            codex_seatbelt_profile(mode, &roots, &[]).unwrap(),
        ]
    } else {
        codex_bubblewrap_args(mode, &roots, &[]).unwrap()
    };
    std::fs::remove_dir(&work).unwrap();
    std::os::unix::fs::symlink(&closed, &work).unwrap();
    let mechanism = if cfg!(target_os = "macos") {
        kronn::core::task_worker_sandbox::Mechanism::Seatbelt
    } else {
        kronn::core::task_worker_sandbox::Mechanism::Bubblewrap
    };
    if let Err(reason) = mechanism.check_usable() {
        return kronn::core::cmd::skip_without_real_sandbox(&format!(
            "no sandbox can be applied here ({reason})"
        ));
    }
    let mut args = built;
    let script = format!("echo x > {}/pwned && echo BROKE; true", quoted(&work));
    args.extend(["/bin/sh".to_string(), "-c".to_string(), script]);
    let output = kronn::core::cmd::sync_tool_cmd(mechanism.launcher())
        .args(&args)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(!out.contains("BROKE"), "{out}");
    assert!(!closed.join("pwned").exists());
}

// NEON SF6 — the directories a launch hides are closed where they resolve too.
#[test]
fn the_profile_hides_a_protected_directory_where_it_resolves() {
    let (_temp, base) = outside();
    let own = repo(&base, "own");
    let data = base.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let link = base.join("data-link");
    std::os::unix::fs::symlink(&data, &link).unwrap();
    let roots = alone(&own, &[], &[]);
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[link]).unwrap();
    let hide = profile
        .split("(deny file-read* file-write*\n")
        .nth(1)
        .unwrap_or_default();
    assert!(
        hide.contains(&format!("(subpath \"{}\")", data.display())),
        "{profile}"
    );
}

// NEON NIT8 — nothing under a linked worktree's Git paths outside its tree is
// bound writable: a folder under one stays read-only with it.
#[test]
fn a_folder_under_a_lanes_outside_git_paths_is_never_bound_writable() {
    let (_temp, base) = outside();
    let main = repo(&base, "main");
    let lane = base.join("lane");
    git(
        &main,
        &["worktree", "add", "-q", &lane.display().to_string()],
    );
    let lane = lane.canonicalize().unwrap();
    let mut roots = room(&lane, &[], &[], &[]);
    let room_roots = roots.room.as_mut().unwrap();
    let outside_git = room_roots.git_outside[0].clone();
    let below = outside_git.join("below");
    std::fs::create_dir_all(&below).unwrap();
    room_roots.extra_writable.push(below.clone());
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let bound = args
        .windows(3)
        .any(|w| w[0] == "--bind" && Path::new(&w[1]) == below);
    assert!(!bound, "{args:?}");
}

// Argon SF2 — a registered project gone from the disk under a temp root spelled
// through a link is found where the link resolves: `bwrap` refuses the launch.
#[test]
fn a_missing_project_under_a_linked_temp_root_still_refuses_the_bwrap_launch() {
    let (_temp, base) = outside();
    let own = repo(&base, "own");
    let shared = base.join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let link = base.join("shared-link");
    std::os::unix::fs::symlink(&shared, &link).unwrap();
    let gone = link.join("gone");
    let mut roots = alone(&own, &[], std::slice::from_ref(&gone));
    roots.temp = vec![link];
    let refused = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]);
    assert!(
        refused.as_ref().is_err_and(|error| error.contains("gone")),
        "{refused:?}"
    );
}

/// A repository opened for writing right inside a temp root, in a room (its own
/// and a project it edits) and outside one: each is a writable root itself.
fn right_inside_a_temp_root() -> (Vec<(LaunchRoots, Vec<PathBuf>)>, tempfile::TempDir) {
    let (temp, base) = outside();
    let shared = base.join("shared");
    let own = repo(&shared, "own");
    let code = repo(&shared, "code");
    let mut in_room = room(&own, &[&code], &[], &[]);
    in_room.temp.push(shared.clone());
    let mut alone_roots = alone(&own, &[], &[]);
    alone_roots.temp.push(shared);
    (
        vec![(in_room, vec![own.clone(), code]), (alone_roots, vec![own])],
        temp,
    )
}

// A writable root is not renamed (a mount point under `bwrap`, its unlink denied
// under Seatbelt): the `.git` right inside one keeps its rule, so the launch starts.
#[test]
fn a_repository_opened_right_inside_a_temp_root_still_launches() {
    let (launches, _keep) = right_inside_a_temp_root();
    for (roots, _) in &launches {
        assert_eq!(refusals(roots), [Ok(()), Ok(())]);
    }
}

// The real sandbox: that repository is neither moved nor its `.git` written; its
// files are.
#[test]
#[serial_test::serial]
fn a_shell_never_moves_a_repository_opened_right_inside_a_temp_root() {
    let (launches, _keep) = right_inside_a_temp_root();
    for (roots, repos) in &launches {
        let mut script = String::new();
        for (at, repo) in repos.iter().enumerate() {
            script.push_str(&format!(
                "echo x >> {r}/f && echo WROTE-{at}; mv {r} {r}.moved 2>/dev/null && echo MOVED-{at}; \
                 echo x >> {r}/.git/config 2>/dev/null && echo GIT-{at}; ",
                r = quoted(repo)
            ));
        }
        script.push_str("true");
        let Some(out) = sandboxed(roots, &script) else {
            return;
        };
        for at in 0..repos.len() {
            assert!(out.contains(&format!("WROTE-{at}")), "{out}");
            assert!(!out.contains(&format!("MOVED-{at}")), "{out}");
            assert!(!out.contains(&format!("GIT-{at}")), "{out}");
        }
        assert!(repos.iter().all(|repo| repo.join(".git").is_dir()), "{out}");
    }
}

/// Kronn's data two folders inside a temp root, and one reached by a link right
/// inside it; a launch outside a room in its own repository.
struct KeptData {
    roots: LaunchRoots,
    nested: PathBuf,
    linked: PathBuf,
    _keep: tempfile::TempDir,
}

fn kept_data() -> KeptData {
    let (temp, base) = outside();
    let own = repo(&base, "own");
    let shared = base.join("shared");
    let nested = shared.join("x/data");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("secret"), "kept\n").unwrap();
    let real = base.join("data");
    std::fs::create_dir_all(&real).unwrap();
    let linked = shared.join("data-link");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let mut roots = alone(&own, &[], &[]);
    roots.temp.push(shared);
    KeptData {
        roots,
        nested,
        linked,
        _keep: temp,
    }
}

// What Kronn hides keeps its folders where it is: Seatbelt denies their rename
// (ancestor rules), `bwrap` cannot, so it refuses. A link right inside a writable
// root could be replaced under both. The refusal never calls it a project.
#[test]
fn a_hidden_path_a_rename_could_move_refuses_where_no_rule_holds_its_folders() {
    let data = kept_data();
    let mode = CodexMode::WorkspaceWrite;
    for (kept, seatbelt_holds) in [(&data.nested, true), (&data.linked, false)] {
        let [seatbelt, bwrap] = refusals_in(mode, &data.roots, std::slice::from_ref(kept));
        assert_eq!(seatbelt.is_ok(), seatbelt_holds, "{seatbelt:?}");
        for refused in [Some(bwrap), (!seatbelt_holds).then_some(seatbelt)]
            .into_iter()
            .flatten()
        {
            let error = refused.unwrap_err();
            assert!(error.contains(&kept.display().to_string()), "{error}");
            assert!(!error.contains("project"), "{error}");
        }
    }
}

// The real Seatbelt: no folder above the hidden data is renamed, so it is
// neither moved out of its rule nor read.
#[cfg(target_os = "macos")] // Seatbelt only: `bwrap` refuses this launch (test above)
#[test]
#[serial_test::serial]
fn a_shell_never_moves_hidden_data_out_of_its_rule() {
    let data = kept_data();
    let mechanism = kronn::core::task_worker_sandbox::Mechanism::Seatbelt;
    if let Err(reason) = mechanism.check_usable() {
        return kronn::core::cmd::skip_without_real_sandbox(&format!(
            "no sandbox can be applied here ({reason})"
        ));
    }
    let profile = codex_seatbelt_profile(
        CodexMode::WorkspaceWrite,
        &data.roots,
        std::slice::from_ref(&data.nested),
    )
    .unwrap();
    let x = data.nested.parent().unwrap();
    let moved = x.with_file_name("y");
    let script = format!(
        "mv {x} {m} 2>/dev/null && echo MOVED; cat {m}/data/secret {x}/data/secret 2>/dev/null; true",
        x = quoted(x),
        m = quoted(&moved)
    );
    let output = kronn::core::cmd::sync_tool_cmd(mechanism.launcher())
        .args(["-p", &profile, "/bin/sh", "-c", &script])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(!out.contains("MOVED") && !out.contains("kept"), "{out}");
    assert!(data.nested.join("secret").exists());
}

// The refusal names the deepest writable root holding what could move, as it
// resolves and without a trailing slash (`$TMPDIR` inside `/private/var/folders`).
#[test]
fn the_refusal_names_the_deepest_writable_root() {
    let (_temp, base) = outside();
    let own = repo(&base, "own");
    let shared = base.join("shared");
    let deep = shared.join("a/b");
    let read = repo(&deep.join("team"), "read");
    let mut roots = room(&own, &[], &[&read], &[]);
    roots.temp = vec![
        shared.clone(),
        shared.join("a"),
        PathBuf::from(format!("{}/", deep.display())),
    ];
    // `bwrap` binds `team` onto itself, so a kept path stands for it there.
    let kept = deep.join("k/store");
    std::fs::create_dir_all(&kept).unwrap();
    let [seatbelt, _] = refusals(&roots);
    let [_, bwrap] = refusals_in(CodexMode::WorkspaceWrite, &roots, &[kept]);
    for refused in [seatbelt, bwrap] {
        let error = refused.unwrap_err();
        assert!(
            error.contains(&format!("« {} »", deep.display())),
            "{error}"
        );
    }
}

// A folder whose parent belongs to another user, who keeps it closed to this
// one (`/private/var/folders/xx` above the user's `$TMPDIR` on macOS), is renamed
// by nothing the launch runs: a path below it launches.
#[test]
fn a_folder_of_another_user_closed_to_this_one_is_never_renamed() {
    use std::os::unix::fs::MetadataExt;
    let (_temp, base) = outside();
    let own = repo(&base, "own");
    let mine = std::fs::metadata(&own).unwrap().uid();
    if std::fs::metadata("/usr").map_or(true, |usr| usr.uid() == mine) {
        return eprintln!("`/usr` is this user's: nothing to prove here");
    }
    let Some(closed) = std::fs::read_dir("/usr/share")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()))
    else {
        return eprintln!("no folder in /usr/share");
    };
    let mut roots = alone(&own, &[], &[]);
    roots.write_closed = vec![closed.clone()];
    roots.temp = vec![PathBuf::from("/usr")];
    for built in refusals(&roots) {
        assert!(built.is_ok(), "{}: {built:?}", closed.display());
    }
}
