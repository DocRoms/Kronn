//! KT-2451 — a project Codex does not own is never written, though a temp root
//! (`/tmp`, `/private/tmp`, `$TMPDIR`) holds it: the room's read and closed
//! projects, and outside a room the registered ones and those it reads.
#![cfg(unix)] // VerifiedCheckout::verify refuses Windows; the sandboxes are macOS and Linux

use std::path::{Path, PathBuf};

use kronn::agents::read_only_repos::{codex_room_launch_hiding, VerifiedCheckout};
use kronn::agents::runner::{codex_registered_hiding, RegisteredProjects};
use kronn::core::vault_guard::{
    codex_bubblewrap_args, codex_seatbelt_profile, registered_hidden_for, with_codex_room,
    CodexMode, LaunchRoots, LaunchSandbox,
};
use kronn::models::AgentType;

fn repo(base: &Path, name: &str) -> PathBuf {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let status = kronn::core::cmd::git_cmd()
        .args(["init", "-q"])
        .arg(&dir)
        .status()
        .unwrap();
    assert!(status.success());
    dir.canonicalize().unwrap()
}

/// A room launch in `work` that reads `read` and leaves `other` (registered)
/// unopened, on the host's real temp roots.
fn room_roots(work: &Path, read: &[&Path], other: &[PathBuf]) -> LaunchRoots {
    room_roots_with(work, &[], read, other)
}

/// [`room_roots`] that also opens `code` for editing.
fn room_roots_with(work: &Path, code: &[&Path], read: &[&Path], other: &[PathBuf]) -> LaunchRoots {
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
    let sandbox = LaunchSandbox::Codex(CodexMode::ReadOnly);
    assert_eq!(
        with_codex_room(sandbox, &mut roots, Some(&launch)),
        LaunchSandbox::Codex(CodexMode::WorkspaceWrite)
    );
    roots
}

/// A Codex launch outside a room (a worker, a workflow step, a Quick Prompt)
/// whose registered projects and opened ones are known.
fn outside_roots(
    mode: CodexMode,
    work: &Path,
    opened: &[PathBuf],
    registered: &[PathBuf],
) -> LaunchRoots {
    let known = RegisteredProjects::Known(registered.to_vec());
    let outside = codex_registered_hiding(cfg!(target_os = "linux"), work, opened, &known);
    let taken = registered_hidden_for(LaunchSandbox::Codex(mode), false, true, &outside).unwrap();
    let mut roots = LaunchRoots::discover(work, false);
    roots.codex_home = None;
    (roots.registered_hidden, roots.write_closed) = (taken.hidden, taken.write_closed);
    roots
}

fn quoted(path: &Path) -> String {
    format!("(subpath \"{}\")", path.display())
}

// The profile closes each project after the temp roots allow it: the last
// matching rule wins.
#[test]
fn the_codex_room_profile_denies_writes_to_projects_under_a_temp_root_after_allowing_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (work, read, other) = (
        repo(&base, "work"),
        repo(&base, "read"),
        repo(&base, "other"),
    );
    let roots = room_roots(&work, &[&read], std::slice::from_ref(&other));
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let allowed = profile.find("(allow file-write*\n").unwrap();
    for closed in [&read, &other] {
        let deny = format!("(deny file-write* {})", quoted(closed));
        let at = profile
            .find(&deny)
            .unwrap_or_else(|| panic!("{deny}: {profile}"));
        assert!(at > allowed, "{profile}");
    }
    assert!(!profile.contains(&format!("(deny file-write* {})", quoted(&work))));
    // Their folders cannot be renamed away from the rule that names them.
    assert!(
        profile.contains(&format!("(literal \"{}\")", base.display())),
        "{profile}"
    );
    // Outside a room: the registered projects and the read ones, and in
    // read-only mode the work directory itself.
    let outside = outside_roots(
        CodexMode::ReadOnly,
        &work,
        std::slice::from_ref(&read),
        std::slice::from_ref(&other),
    );
    let profile = codex_seatbelt_profile(CodexMode::ReadOnly, &outside, &[]).unwrap();
    for closed in [&read, &other, &work] {
        assert!(
            profile.contains(&format!("(deny file-write* {})", quoted(closed))),
            "{profile}"
        );
    }
    let outside = outside_roots(
        CodexMode::WorkspaceWrite,
        &work,
        &[],
        &[other.clone(), work.clone()],
    );
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    assert!(profile.contains(&format!("(deny file-write* {})", quoted(&other))));
    assert!(
        !profile.contains(&format!("(deny file-write* {})", quoted(&work))),
        "{profile}"
    );
}

// A project holding the work directory is closed, its own root reopened inside it.
#[test]
fn a_closed_project_around_the_work_dir_reopens_the_work_dir_last() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let main = repo(&base, "main");
    let work = repo(&main, "lane");
    let outside = outside_roots(
        CodexMode::WorkspaceWrite,
        &work,
        &[],
        std::slice::from_ref(&main),
    );
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    let deny = profile
        .find(&format!("(deny file-write* {})", quoted(&main)))
        .unwrap();
    let allow = profile
        .rfind(&format!("(allow file-write* {})", quoted(&work)))
        .unwrap();
    assert!(allow > deny, "{profile}");
}

// `bwrap`: each closed project is bound read-only after the temp roots, its
// folders above pinned first; the own root inside one is bound again.
#[test]
fn the_codex_room_bubblewrap_args_bind_projects_under_a_temp_root_read_only_after_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (work, read, other) = (
        repo(&base, "work"),
        repo(&base, "read"),
        repo(&base, "other"),
    );
    let roots = room_roots(&work, &[&read], std::slice::from_ref(&other));
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let bound = |flag: &str, dir: &Path| {
        let text = dir.to_string_lossy();
        args.windows(3)
            .position(|w| w[0] == flag && w[1] == text && w[2] == text)
    };
    let temp_bind = args
        .windows(2)
        .position(|w| w[0] == "--bind" && base.starts_with(&w[1]))
        .unwrap_or_else(|| panic!("no temp root bound: {args:?}"));
    let pinned = bound("--bind", &base).unwrap_or_else(|| panic!("{args:?}"));
    for closed in [&read, &other] {
        let at = bound("--ro-bind", closed).unwrap_or_else(|| panic!("{closed:?}: {args:?}"));
        assert!(at > pinned && pinned > temp_bind, "{args:?}");
    }
    assert!(bound("--ro-bind", &work).is_none(), "{args:?}");
}

/// The folders `args` bind onto themselves, in order, before the masks.
fn self_mounts(args: &[String]) -> Vec<(String, PathBuf)> {
    let end = args
        .iter()
        .position(|arg| arg == "--tmpfs" || arg == "--share-net")
        .unwrap_or(args.len());
    args[..end]
        .windows(3)
        .filter(|w| (w[0] == "--bind" || w[0] == "--ro-bind") && w[1] == w[2])
        .map(|w| (w[0].clone(), PathBuf::from(&w[1])))
        .collect()
}

// A project opened to read inside one opened for editing, with its own `.git`:
// a later bind replaces what is below it, so each folder is bound once, shallow
// first, and the read project ends read-only (Claude BLOCKER 1, NEON 4).
#[test]
fn the_codex_room_bubblewrap_args_bind_each_folder_once_shallow_first() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let work = repo(&base, "work");
    let code = repo(&base, "code");
    let read = repo(&code, "read");
    std::fs::create_dir_all(read.join("deep/inner")).unwrap();
    let nested = repo(&read.join("deep/inner"), "nested");
    let other = repo(&base, "other");
    let mut roots = room_roots_with(&work, &[&code], &[&read], &[other.clone(), nested.clone()]);
    roots.artifacts = None;
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let mounts = self_mounts(&args);
    for (at, (_, path)) in mounts.iter().enumerate() {
        assert_eq!(
            mounts.iter().filter(|(_, seen)| seen == path).count(),
            1,
            "{path:?} bound twice: {mounts:?}"
        );
        for (_, later) in &mounts[at + 1..] {
            assert!(
                !(path.starts_with(later) && path != later),
                "{later:?} bound after {path:?} below it: {mounts:?}"
            );
        }
    }
    let flag = |dir: &Path| {
        mounts
            .iter()
            .find(|(_, path)| path == dir)
            .map(|(flag, _)| flag.as_str())
    };
    assert_eq!(flag(&code), Some("--bind"), "{mounts:?}");
    assert_eq!(flag(&work), Some("--bind"), "{mounts:?}");
    for closed in [&read, &read.join(".git"), &other, &nested] {
        assert_eq!(flag(closed), Some("--ro-bind"), "{closed:?}: {mounts:?}");
    }
    // The folders between the read project and a closed one inside it are pinned
    // read-only: the read project's own rule, never a writable bind.
    assert_eq!(flag(&read.join("deep")), Some("--ro-bind"), "{mounts:?}");
}

// Outside a room, a project read inside the work directory is closed, and a
// scratch work directory (a temp root: a Quick Prompt, a project-less step) owns
// none of the projects under it (Claude 2, NEON BLOCKER 1, Argon BLOCKER 1-2).
#[test]
fn outside_a_room_a_nested_read_project_and_projects_under_a_scratch_dir_are_closed() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let work = repo(&base, "work");
    let inside = repo(&work, "vendor");
    let outside = outside_roots(
        CodexMode::WorkspaceWrite,
        &work,
        std::slice::from_ref(&inside),
        &[],
    );
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    assert!(
        profile.contains(&format!("(deny file-write* {})", quoted(&inside))),
        "{profile}"
    );
    let scratch = std::env::temp_dir().canonicalize().unwrap();
    let project = repo(&base, "project");
    assert!(
        project.starts_with(&scratch),
        "{project:?} under {scratch:?}"
    );
    let outside = outside_roots(
        CodexMode::ReadOnly,
        &scratch,
        &[],
        std::slice::from_ref(&project),
    );
    let profile = codex_seatbelt_profile(CodexMode::ReadOnly, &outside, &[]).unwrap();
    assert!(
        profile.contains(&format!("(deny file-write* {})", quoted(&project))),
        "{profile}"
    );
    // The scratch directory itself stays writable: it is no project.
    assert!(
        !profile.contains(&format!("(deny file-write* {})", quoted(&scratch))),
        "{profile}"
    );
}

// A registered project that is a temp root itself is closed, and the deny is
// never followed by an allow of the same folder (Argon BLOCKER 2).
#[test]
fn a_project_that_is_a_temp_root_is_closed_without_being_allowed_again() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let work = repo(&base, "work");
    let project = repo(&base, "project");
    let mut outside = outside_roots(
        CodexMode::WorkspaceWrite,
        &work,
        &[],
        std::slice::from_ref(&project),
    );
    outside.temp = vec![project.clone()];
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    let deny = format!("(deny file-write* {})", quoted(&project));
    let at = profile
        .find(&deny)
        .unwrap_or_else(|| panic!("{deny}: {profile}"));
    assert!(
        !profile[at..].contains(&format!("(allow file-write* {})", quoted(&project))),
        "{profile}"
    );
    assert_eq!(profile.matches(&deny).count(), 1, "{profile}");
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    let mounts = self_mounts(&args);
    let last = mounts.iter().rev().find(|(_, path)| path == &project);
    assert_eq!(
        last.map(|(flag, _)| flag.as_str()),
        Some("--ro-bind"),
        "{mounts:?}"
    );
}

// `bwrap` binds only what exists: a registered project missing from the disk,
// under a folder the launch writes, refuses the launch rather than being
// created by the agent (Argon SHOULD 3). Seatbelt denies the path itself.
#[test]
fn a_registered_project_missing_under_a_temp_root_refuses_the_bwrap_launch() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let work = repo(&base, "work");
    let missing = base.join("gone");
    let outside = outside_roots(
        CodexMode::WorkspaceWrite,
        &work,
        &[],
        std::slice::from_ref(&missing),
    );
    let refused = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &outside, &[]).unwrap_err();
    assert!(refused.contains("missing from the disk"), "{refused}");
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    assert!(profile.contains(&format!("(deny file-write* {})", quoted(&missing))));
    let room = room_roots(&work, &[], std::slice::from_ref(&missing));
    let refused = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &room, &[]).unwrap_err();
    assert!(refused.contains("missing from the disk"), "{refused}");
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &room, &[]).unwrap();
    assert!(
        profile.contains(&format!("(deny file-write* {})", quoted(&missing))),
        "{profile}"
    );
}

/// What a shell under the Seatbelt profile wrote, as `WROTE-<name>` lines.
#[cfg(target_os = "macos")]
fn seatbelt_writes(profile: &str, writes: &[(&str, PathBuf)], moves: &[(&str, PathBuf)]) -> String {
    let mut script = String::new();
    for (name, path) in writes {
        script.push_str(&format!(
            "echo x > '{}' 2>/dev/null && echo WROTE-{name}; ",
            path.display()
        ));
    }
    for (name, path) in moves {
        script.push_str(&format!(
            "mv '{0}' '{0}.moved' 2>/dev/null && echo MOVED-{name}; ",
            path.display()
        ));
    }
    let output = kronn::core::cmd::sync_tool_cmd("/usr/bin/sandbox-exec")
        .args(["-p", profile, "/bin/sh", "-c", &script])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

// The real `sandbox-exec` with the host's real temp roots: a project opened
// to read under `$TMPDIR` and one under `/private/tmp`, and a registered one not
// opened, are neither written nor moved; the own root and the temp dir are.
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial_test::serial]
fn a_shell_under_the_codex_room_profile_never_writes_a_project_under_a_temp_root() {
    if let Err(reason) = kronn::core::task_worker_sandbox::Mechanism::Seatbelt.check_usable() {
        let missing = format!("no sandbox can be applied here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let temp = tempfile::tempdir().unwrap();
    let private_tmp = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
    let base = temp.path().canonicalize().unwrap();
    let elsewhere = private_tmp.path().canonicalize().unwrap();
    let (work, read, other) = (
        repo(&base, "work"),
        repo(&base, "read"),
        repo(&base, "other"),
    );
    let read_tmp = repo(&elsewhere, "read");
    let roots = room_roots(&work, &[&read, &read_tmp], std::slice::from_ref(&other));
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let out = seatbelt_writes(
        &profile,
        &[
            ("own", work.join("notes.txt")),
            ("temp", base.join("scratch.txt")),
            ("read", read.join("notes.txt")),
            ("read-tmp", read_tmp.join("notes.txt")),
            ("other", other.join("notes.txt")),
        ],
        &[
            ("read", read.clone()),
            ("read-tmp", read_tmp.clone()),
            ("base", base.clone()),
        ],
    );
    assert!(
        out.contains("WROTE-own") && out.contains("WROTE-temp"),
        "{out}"
    );
    for closed in ["WROTE-read", "WROTE-read-tmp", "WROTE-other", "MOVED"] {
        assert!(!out.contains(closed), "{closed}: {out}");
    }
    assert!(!read.join("notes.txt").exists() && !read_tmp.join("notes.txt").exists());
    // Outside a room, read-only: the work directory and the projects stay unwritten.
    let outside = outside_roots(
        CodexMode::ReadOnly,
        &work,
        std::slice::from_ref(&read_tmp),
        std::slice::from_ref(&other),
    );
    let profile = codex_seatbelt_profile(CodexMode::ReadOnly, &outside, &[]).unwrap();
    let out = seatbelt_writes(
        &profile,
        &[
            ("temp", base.join("scratch-2.txt")),
            ("work", work.join("notes-2.txt")),
            ("read-tmp", read_tmp.join("notes-2.txt")),
            ("other", other.join("notes-2.txt")),
        ],
        &[],
    );
    assert!(out.contains("WROTE-temp"), "{out}");
    for closed in ["WROTE-work", "WROTE-read-tmp", "WROTE-other"] {
        assert!(!out.contains(closed), "{closed}: {out}");
    }
}

// The real `sandbox-exec`: a project read inside one opened for editing, its
// `.git` and a project closed below it are neither written nor moved; the
// project opened for editing is written (Claude BLOCKER 1, the Seatbelt side).
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial_test::serial]
fn a_shell_under_the_codex_room_profile_keeps_a_nested_read_project_read_only() {
    if let Err(reason) = kronn::core::task_worker_sandbox::Mechanism::Seatbelt.check_usable() {
        let missing = format!("no sandbox can be applied here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let work = repo(&base, "work");
    let code = repo(&base, "code");
    let read = repo(&code, "read");
    let nested = repo(&read, "nested");
    let roots = room_roots_with(&work, &[&code], &[&read], std::slice::from_ref(&nested));
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let out = seatbelt_writes(
        &profile,
        &[
            ("own", work.join("notes.txt")),
            ("code", code.join("notes.txt")),
            ("read", read.join("notes.txt")),
            ("read-git", read.join(".git/notes.txt")),
            ("nested", nested.join("notes.txt")),
        ],
        &[("read", read.clone()), ("nested", nested.clone())],
    );
    assert!(
        out.contains("WROTE-own") && out.contains("WROTE-code"),
        "{out}"
    );
    for closed in ["WROTE-read", "WROTE-nested", "MOVED"] {
        assert!(!out.contains(closed), "{closed}: {out}");
    }
}

// The same under the real `bwrap`. A registered project is hidden there under an
// empty tmpfs: it is not seen, and a write lands in the tmpfs, never on the disk.
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial_test::serial]
fn a_shell_under_the_codex_room_bubblewrap_never_writes_a_project_under_a_temp_root() {
    let bwrap = kronn::core::task_worker_sandbox::Mechanism::Bubblewrap;
    if let Err(reason) = bwrap.check_usable() {
        let missing = format!("no sandbox can be applied here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (work, read, other) = (
        repo(&base, "work"),
        repo(&base, "read"),
        repo(&base, "other"),
    );
    let roots = room_roots(&work, &[&read], std::slice::from_ref(&other));
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let script = format!(
        "echo x > '{w}/notes.txt' && echo WROTE-own; echo x > '{b}/scratch.txt' && echo WROTE-temp; \
         echo x > '{r}/notes.txt' && echo WROTE-read; test -e '{o}/.git' && echo SAW-other; \
         echo x > '{o}/notes.txt'; mv '{r}' '{r}.moved' && echo MOVED; mv '{b}' '{b}.moved' && echo MOVED; true",
        w = work.display(),
        b = base.display(),
        r = read.display(),
        o = other.display()
    );
    let out = bwrap_shell(args, &script);
    assert!(
        out.contains("WROTE-own") && out.contains("WROTE-temp"),
        "{out}"
    );
    for closed in ["WROTE-read", "SAW-other", "MOVED"] {
        assert!(!out.contains(closed), "{closed}: {out}");
    }
    assert!(!read.join("notes.txt").exists() && !other.join("notes.txt").exists());
    // Outside a room, read-only: the work directory and the projects stay unwritten.
    let outside = outside_roots(
        CodexMode::ReadOnly,
        &work,
        std::slice::from_ref(&read),
        std::slice::from_ref(&other),
    );
    let args = codex_bubblewrap_args(CodexMode::ReadOnly, &outside, &[]).unwrap();
    let script = format!(
        "echo x > '{b}/scratch-2.txt' && echo WROTE-temp; echo x > '{w}/notes-2.txt' && echo WROTE-work; \
         echo x > '{r}/notes-2.txt' && echo WROTE-read; test -e '{o}/.git' && echo SAW-other; \
         echo x > '{o}/notes-2.txt'; true",
        w = work.display(),
        b = base.display(),
        r = read.display(),
        o = other.display()
    );
    let out = bwrap_shell(args, &script);
    assert!(out.contains("WROTE-temp"), "{out}");
    for closed in ["WROTE-work", "WROTE-read", "SAW-other"] {
        assert!(!out.contains(closed), "{closed}: {out}");
    }
    for dir in [&work, &read, &other] {
        assert!(
            !dir.join("notes-2.txt").exists(),
            "{} written",
            dir.display()
        );
    }
}

// The real `bwrap`: a project read inside one opened for editing, its `.git` and
// a project registered below it (walked with it) are neither written nor moved;
// the project opened for editing is written (Claude BLOCKER 1, the bubblewrap side).
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial_test::serial]
fn a_shell_under_the_codex_room_bubblewrap_keeps_a_nested_read_project_read_only() {
    let bwrap = kronn::core::task_worker_sandbox::Mechanism::Bubblewrap;
    if let Err(reason) = bwrap.check_usable() {
        let missing = format!("no sandbox can be applied here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let work = repo(&base, "work");
    let code = repo(&base, "code");
    let read = repo(&code, "read");
    let nested = repo(&read, "nested");
    let roots = room_roots_with(&work, &[&code], &[&read], std::slice::from_ref(&nested));
    let args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let script = format!(
        "echo x > '{w}/notes.txt' && echo WROTE-own; echo x > '{c}/notes.txt' && echo WROTE-code; \
         echo x > '{r}/notes.txt' && echo WROTE-read; echo x > '{r}/.git/notes.txt' && echo WROTE-read-git; \
         echo x > '{n}/notes.txt' && echo WROTE-nested; mv '{r}' '{c}/moved' && echo MOVED; true",
        w = work.display(),
        c = code.display(),
        r = read.display(),
        n = nested.display()
    );
    let out = bwrap_shell(args, &script);
    assert!(
        out.contains("WROTE-own") && out.contains("WROTE-code"),
        "{out}"
    );
    for closed in ["WROTE-read", "WROTE-nested", "MOVED"] {
        assert!(!out.contains(closed), "{closed}: {out}");
    }
    for file in [
        read.join("notes.txt"),
        read.join(".git/notes.txt"),
        nested.join("notes.txt"),
    ] {
        assert!(!file.exists(), "{} written", file.display());
    }
}

/// What a shell under these `bwrap` arguments printed.
#[cfg(target_os = "linux")]
fn bwrap_shell(mut args: Vec<String>, script: &str) -> String {
    args.extend(["/bin/sh".to_string(), "-c".to_string(), script.to_string()]);
    let output = kronn::core::cmd::sync_tool_cmd(
        kronn::core::task_worker_sandbox::Mechanism::Bubblewrap.launcher(),
    )
    .args(&args)
    .output()
    .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}
