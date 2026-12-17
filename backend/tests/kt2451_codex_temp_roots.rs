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
    let opened: Vec<VerifiedCheckout> = read
        .iter()
        .map(|dir| {
            VerifiedCheckout::verify(&AgentType::Codex, work, &dir.display().to_string()).unwrap()
        })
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
    if kronn::core::task_worker_sandbox::Mechanism::Seatbelt
        .check_usable()
        .is_err()
    {
        eprintln!("skipped: a sandbox cannot be applied from here");
        return;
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

// The same under the real `bwrap`.
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial_test::serial]
fn a_shell_under_the_codex_room_bubblewrap_never_writes_a_project_under_a_temp_root() {
    let bwrap = kronn::core::task_worker_sandbox::Mechanism::Bubblewrap;
    if bwrap.check_usable().is_err() {
        eprintln!("skipped: a sandbox cannot be applied from here");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (work, read, other) = (
        repo(&base, "work"),
        repo(&base, "read"),
        repo(&base, "other"),
    );
    let roots = room_roots(&work, &[&read], std::slice::from_ref(&other));
    let mut args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let script = format!(
        "echo x > '{w}/notes.txt' && echo WROTE-own; echo x > '{b}/scratch.txt' && echo WROTE-temp; \
         echo x > '{r}/notes.txt' && echo WROTE-read; mv '{r}' '{r}.moved' && echo MOVED; \
         mv '{b}' '{b}.moved' && echo MOVED; true",
        w = work.display(),
        b = base.display(),
        r = read.display()
    );
    args.extend(["/bin/sh".to_string(), "-c".to_string(), script]);
    let output = kronn::core::cmd::sync_tool_cmd(bwrap.launcher())
        .args(&args)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        out.contains("WROTE-own") && out.contains("WROTE-temp"),
        "{out}"
    );
    assert!(
        !out.contains("WROTE-read") && !out.contains("MOVED"),
        "{out}"
    );
    assert!(!read.join("notes.txt").exists());
}
