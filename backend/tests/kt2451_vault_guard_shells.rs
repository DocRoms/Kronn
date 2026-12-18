//! Real shells under the room profile: what a Codex room hides of the disk, a
//! link inside a hidden lane, and the own `.git` sealed whole (moved from the
//! library's vault guard tests, public API only).
#![cfg(any(target_os = "macos", target_os = "linux"))] // the real sandboxes

use std::path::{Path, PathBuf};

use kronn::core::task_worker_sandbox::Mechanism;
#[cfg(target_os = "linux")]
use kronn::core::vault_guard::codex_bubblewrap_args;
#[cfg(target_os = "macos")]
use kronn::core::vault_guard::codex_seatbelt_profile;
use kronn::core::vault_guard::{CodexMode, LaunchRoots};

#[cfg(target_os = "linux")]
fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

/// A main checkout on `main` with a second branch `other`.
fn main_checkout_fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().canonicalize().unwrap().join("work");
    std::fs::create_dir(&work).unwrap();
    let git = |args: &[&str]| {
        let output = kronn::core::cmd::git_cmd()
            .arg("-C")
            .arg(&work)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-b", "main"]);
    std::fs::write(work.join("a"), "1").unwrap();
    git(&["add", "a"]);
    git(&["commit", "-m", "first"]);
    git(&["branch", "other"]);
    (temp, work)
}

// N8 — a Codex room reads the whole disk: a secret of a registered project it
// does not open, one behind a linked folder, one in `node_modules` and one in no
// project at all stay unreadable; a template and a CA bundle stay readable.
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial_test::serial]
fn a_codex_room_hides_the_secrets_of_the_whole_disk_and_keeps_templates() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let others = tempfile::tempdir().unwrap();
    let base = others.path().canonicalize().unwrap();
    let (registered, linked, loose) = (
        base.join("registered"),
        base.join("linked"),
        base.join("loose"),
    );
    for dir in [&registered, &linked, &loose.join("node_modules/pkg")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(registered.join(".env"), "REGISTERED_SECRET").unwrap();
    std::fs::write(registered.join(".env.example"), "TEMPLATE_OPEN").unwrap();
    std::fs::write(registered.join("id_ed25519"), "KEY_SECRET").unwrap();
    std::fs::write(linked.join(".env.local"), "LINKED_SECRET").unwrap();
    std::fs::write(loose.join("node_modules/pkg/.env"), "MODULE_SECRET").unwrap();
    std::fs::write(loose.join("PROD.PEM"), "PEM_SECRET").unwrap();
    std::fs::write(loose.join("cacert.pem"), "BUNDLE_OPEN").unwrap();
    // A template name inside a secret directory stays closed with it (F6).
    std::fs::create_dir_all(loose.join("x/.ssh")).unwrap();
    std::fs::write(loose.join("x/.ssh/.env.example"), "SSH_TEMPLATE_SECRET").unwrap();
    std::os::unix::fs::symlink(&linked, work.join("vendor")).unwrap();
    let launch = kronn::agents::read_only_repos::codex_room_launch_hiding(
        &work,
        &[],
        std::slice::from_ref(&registered),
    )
    .unwrap();
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    // The registered project's secret is hidden by its path too, not by its name only.
    assert!(
        profile.contains(&format!("\"{}\"", registered.join(".env").display())),
        "{profile}"
    );
    let reads = [
        registered.join(".env"),
        registered.join("id_ed25519"),
        work.join("vendor/.env.local"),
        loose.join("node_modules/pkg/.env"),
        loose.join("PROD.PEM"),
        loose.join("x/.ssh/.env.example"),
        registered.join(".env.example"),
        loose.join("cacert.pem"),
    ];
    let script: String = reads
        .iter()
        .map(|path| format!("cat '{}' 2>/dev/null; echo; ", path.display()))
        .collect();
    let read_under = |profile: &str| {
        let output = kronn::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args(["-p", profile])
            .args(["/bin/sh", "-c", &script])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let out = read_under(&profile);
    assert!(!out.contains("SECRET"), "{out}");
    for open in ["TEMPLATE_OPEN", "BUNDLE_OPEN"] {
        assert!(out.contains(open), "{open}: {out}");
    }
    // F8 — a Codex launch outside a room (debate, workflow step, quick prompt)
    // carries the same disk rules.
    let outside = LaunchRoots {
        work_dir: work.clone(),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &outside, &[]).unwrap();
    let out = read_under(&profile);
    for secret in [
        "KEY_SECRET",
        "MODULE_SECRET",
        "PEM_SECRET",
        "LINKED_SECRET",
        "SSH_TEMPLATE_SECRET",
    ] {
        assert!(!out.contains(secret), "{secret}: {out}");
    }
    assert!(out.contains("BUNDLE_OPEN"), "{out}");
}

/// KT-2246 — a work checkout whose task lane `task-b` holds a link `x` to a
/// folder outside every project, with a file no name rule hides. The path read
/// through the lane, then the target's real path.
fn lane_link_fixture(work: &Path, base: &Path) -> (PathBuf, PathBuf) {
    let outside = base.join("outside/dir");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("notes.txt"), "LANE_LINK_OPEN").unwrap();
    let lane = work.join(".kronn/worktrees/task-b");
    std::fs::create_dir_all(&lane).unwrap();
    std::os::unix::fs::symlink(&outside, lane.join("x")).unwrap();
    (lane.join("x/notes.txt"), outside.join("notes.txt"))
}

// KT-2246 — a lane hidden whole hides what a link inside it leads to when read
// through the lane: under sandbox-exec, the lookup of the link's own path is
// denied. The target's real path stays readable (the declared exception: the
// launch no longer walks the lanes, so no walk hides it by path).
#[cfg(target_os = "macos")] // a real shell under sandbox-exec, only on macOS
#[test]
#[serial_test::serial]
fn a_codex_room_cannot_read_through_a_link_inside_a_hidden_lane() {
    if let Err(reason) = Mechanism::Seatbelt.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let others = tempfile::tempdir().unwrap();
    let base = others.path().canonicalize().unwrap();
    let (through_lane, real) = lane_link_fixture(&work, &base);
    let launch = kronn::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    assert!(
        launch
            .roots
            .extra_hidden
            .contains(&work.join(".kronn/worktrees")),
        "{:?}",
        launch.roots.extra_hidden
    );
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let profile = codex_seatbelt_profile(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    let read = |path: &Path| {
        let output = kronn::core::cmd::sync_tool_cmd(Mechanism::Seatbelt.launcher())
            .args(["-p", &profile])
            .args(["/bin/cat", &path.display().to_string()])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), stdout)
    };
    let (read_through_lane, shown) = read(&through_lane);
    assert!(
        !read_through_lane && !shown.contains("LANE_LINK_OPEN"),
        "{shown}"
    );
    let (read_real, shown) = read(&real);
    assert!(read_real && shown.contains("LANE_LINK_OPEN"), "{shown}");
}

// KT-2246 — the same under real `bwrap`: the lane hidden whole is mounted
// over, so the link inside it is gone for the agent.
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial_test::serial]
fn a_shell_under_bubblewrap_cannot_read_through_a_link_inside_a_hidden_lane() {
    if let Err(reason) = Mechanism::Bubblewrap.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let others = tempfile::tempdir().unwrap();
    let base = others.path().canonicalize().unwrap();
    let (through_lane, real) = lane_link_fixture(&work, &base);
    let launch = kronn::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    assert!(
        launch
            .roots
            .extra_hidden
            .contains(&work.join(".kronn/worktrees")),
        "{:?}",
        launch.roots.extra_hidden
    );
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let read = |path: &Path| {
        let mut args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
        args.extend(strings(&["/bin/cat"]));
        args.push(path.display().to_string());
        let output = kronn::core::cmd::sync_tool_cmd(Mechanism::Bubblewrap.launcher())
            .args(&args)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (output.status.success(), stdout)
    };
    let (read_through_lane, shown) = read(&through_lane);
    assert!(
        !read_through_lane && !shown.contains("LANE_LINK_OPEN"),
        "{shown}"
    );
    let (read_real, shown) = read(&real);
    assert!(read_real && shown.contains("LANE_LINK_OPEN"), "{shown}");
}

// N5 — real `bwrap` behind the room profile: the own `.git` is sealed whole, so
// neither a name Git obeys nor a replacement `.git` can be planted; the tree is
// still written.
#[cfg(target_os = "linux")] // a real shell under bwrap, only on Linux
#[test]
#[serial_test::serial]
fn a_shell_under_bubblewrap_cannot_plant_or_replace_the_own_git_dir() {
    if let Err(reason) = Mechanism::Bubblewrap.check_usable() {
        let missing = format!("a sandbox cannot be applied from here ({reason})");
        return kronn::core::cmd::skip_without_real_sandbox(&missing);
    }
    let (_temp, work) = main_checkout_fixture();
    let launch = kronn::agents::read_only_repos::codex_room_launch(&work, &[]).unwrap();
    let roots = LaunchRoots {
        work_dir: work.clone(),
        room: Some(launch.roots),
        ..LaunchRoots::default()
    };
    let mut args = codex_bubblewrap_args(CodexMode::WorkspaceWrite, &roots, &[]).unwrap();
    args.extend(strings(&[
        "/bin/sh",
        "-c",
        "cd \"$0\"; echo tree > a; echo x > .git/commondir; mkdir .git/worktrees; \
         mkdir -p .git/rebase-merge; echo x > .git/HEAD; mv .git .g; \
         printf 'gitdir: /elsewhere' > .git; true",
    ]));
    args.push(work.display().to_string());
    let output = kronn::core::cmd::sync_tool_cmd(Mechanism::Bubblewrap.launcher())
        .args(&args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(work.join("a")).unwrap(), "tree\n");
    assert!(work.join(".git").is_dir());
    for planted in [
        ".git/commondir",
        ".git/worktrees",
        ".git/rebase-merge",
        ".g",
    ] {
        assert!(!work.join(planted).exists(), "{planted}");
    }
    assert_eq!(
        std::fs::read_to_string(work.join(".git/HEAD")).unwrap(),
        "ref: refs/heads/main\n"
    );
}
