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
    registered_hidden_for, with_codex_room, CodexMode, LaunchRoots, LaunchSandbox,
};
use kronn::models::AgentType;

fn git(dir: &Path, args: &[&str]) {
    let status = kronn::core::cmd::git_cmd()
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-C"])
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} in {}", dir.display());
}

fn repo(base: &Path, name: &str) -> PathBuf {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "init"]);
    std::fs::write(dir.join("f"), "kept\n").unwrap();
    dir.canonicalize().unwrap()
}

/// A folder outside every temp root of the host: what is under it is writable
/// only where a launch's own roots say so.
fn outside() -> (tempfile::TempDir, PathBuf) {
    let parent = Path::new(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(parent).unwrap();
    let temp = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let base = temp.path().canonicalize().unwrap();
    (temp, base)
}

/// A room launch in `work` that edits `code`, reads `read` and leaves `other`.
fn room(work: &Path, code: &[&Path], read: &[&Path], other: &[PathBuf]) -> LaunchRoots {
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
fn alone(work: &Path, opened: &[PathBuf], registered: &[PathBuf]) -> LaunchRoots {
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
    let mode = CodexMode::WorkspaceWrite;
    [
        codex_seatbelt_profile(mode, roots, &[]).map(|_| ()),
        codex_bubblewrap_args(mode, roots, &[]).map(|_| ()),
    ]
}

struct Nested {
    name: &'static str,
    roots: LaunchRoots,
    /// The path the refusal names, or `None` for a project the launch was not
    /// given, whose path never appears.
    named: Option<PathBuf>,
    hidden: PathBuf,
    _keep: Vec<tempfile::TempDir>,
}

fn nested_launches() -> Vec<Nested> {
    let mut all = Vec::new();
    {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let read = repo(&own.join("vendor"), "ro");
        all.push(Nested {
            name: "a project read two folders inside the own repository",
            roots: alone(&own, std::slice::from_ref(&read), &[]),
            named: Some(read.clone()),
            hidden: read,
            _keep: vec![temp],
        });
    }
    {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let shared = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let closed = repo(&shared.path().join("team"), "closed");
        all.push(Nested {
            name: "a registered project under /tmp/<dir>/team",
            roots: room(&own, &[], &[], std::slice::from_ref(&closed)),
            named: None,
            hidden: closed,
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
            name: "a project read under $TMPDIR",
            roots: room(&own, &[], &[&read], &[]),
            named: Some(read.clone()),
            hidden: read,
            _keep: vec![temp, shared],
        });
    }
    {
        let shared = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let own = repo(shared.path(), "own");
        all.push(Nested {
            name: "the own repository under /tmp",
            roots: room(&own, &[], &[], &[]),
            named: Some(own.clone()),
            hidden: own.join(".git"),
            _keep: vec![shared],
        });
    }
    {
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let code = repo(&base, "code");
        let read = repo(&code.join("vendor"), "ro");
        all.push(Nested {
            name: "a project read two folders inside one opened for editing",
            roots: room(&own, &[&code], &[&read], &[]),
            named: Some(read.clone()),
            hidden: read,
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
            name: if deep {
                "a registered project spelled by a link two folders inside a temp root"
            } else {
                "a registered project spelled by a link right inside a temp root"
            },
            roots,
            named: None,
            hidden: link,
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
            name: "the Git directory a lane shares, two folders inside a temp root",
            roots,
            named: Some(main.clone()),
            hidden: main.join(".git"),
            _keep: vec![temp],
        });
    }
    all
}

// The owner's decision: below Full access, such a launch is refused, never
// confined. The refusal names what the launch was given and nothing else.
#[test]
fn a_protected_path_two_folders_inside_a_writable_root_refuses_the_launch() {
    let mut failures = Vec::new();
    for case in nested_launches() {
        for refused in refusals(&case.roots) {
            let Err(error) = refused else {
                failures.push(format!("{}: launched", case.name));
                continue;
            };
            let hidden = case.hidden.display().to_string();
            match &case.named {
                Some(path) if !error.contains(&path.display().to_string()) => {
                    failures.push(format!("{}: {path:?} not named: {error}", case.name))
                }
                None if error.contains(&hidden) || error.contains("closed") => {
                    failures.push(format!("{}: named: {error}", case.name))
                }
                _ => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_nested_refusal_is_actionable_in_every_language() {
    let (path, root) = (Path::new("/tmp/team/own"), Path::new("/tmp"));
    for (language, full) in [
        ("en", "Full access"),
        ("fr", "Accès complet"),
        ("es", "Acceso total"),
        ("zh", "完全访问"),
    ] {
        let named = nested_protected_refusal_in(Some(path), root, language);
        assert!(named.matches("/tmp/team/own").count() == 2, "{named}");
        assert!(named.contains(full), "{named}");
        let neutral = nested_protected_refusal_in(None, root, language);
        assert!(
            neutral.contains("/tmp") && !neutral.contains("team"),
            "{neutral}"
        );
        assert!(neutral.contains(full), "{neutral}");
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

fn quoted(path: &Path) -> String {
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
