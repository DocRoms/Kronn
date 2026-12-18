//! KT-2451 — what the nested refusal reaches: every Git directory the host's
//! `git` obeys in a project the launch opens, met as its pointer spells it, and
//! the work directory as given; never a name a rule or a mount already holds.
#![cfg(unix)] // VerifiedCheckout::verify refuses Windows; the sandboxes are macOS and Linux

use std::path::{Path, PathBuf};

use crate::kt2451_ancestor_rename::{alone, git, names, outside, quoted, refusals_in, repo, room};
use kronn::core::task_worker_sandbox::Mechanism;
use kronn::core::vault_guard::{
    codex_bubblewrap_args, codex_seatbelt_profile, CodexMode, LaunchRoots,
};

const BOTH: [CodexMode; 2] = [CodexMode::WorkspaceWrite, CodexMode::ReadOnly];

/// A launch after which the host's `git` in `project` would obey a Git directory
/// the agent could write or swap: `script` does it, and leaves `kronn.planted` set
/// where that `git` reads its configuration.
struct Obeyed {
    name: &'static str,
    mode: CodexMode,
    roots: LaunchRoots,
    project: PathBuf,
    script: String,
    /// The path the refusal names.
    named: PathBuf,
    /// Which sandbox refuses it, Seatbelt then `bwrap`; the other holds it.
    refused_by: [bool; 2],
    _keep: tempfile::TempDir,
}

const BOTH_REFUSE: [bool; 2] = [true, true];
/// `bwrap` mounts the own `.git` read-only whole: it reopens nothing.
const SEATBELT_REFUSES: [bool; 2] = [true, false];

/// The shell line that sets `kronn.planted` in the Git directory `git_dir`.
fn plant(git_dir: &Path) -> String {
    format!(
        "printf '[kronn]\\n\\tplanted = yes\\n' >> {}",
        quoted(&git_dir.join("config"))
    )
}

/// A separate Git directory at `git_dir` for the work folder `work`, its `.git`
/// then rewritten to `pointer`.
fn pointed(work: &Path, git_dir: &Path, pointer: &str) {
    std::fs::create_dir_all(work).unwrap();
    std::fs::create_dir_all(git_dir.parent().unwrap()).unwrap();
    let separate = git_dir.display().to_string();
    git(work, &["init", "-q", "--separate-git-dir", &separate]);
    std::fs::write(work.join(".git"), format!("gitdir: {pointer}\n")).unwrap();
}

fn obeyed() -> Vec<Obeyed> {
    let mut all = Vec::new();
    for mode in BOTH {
        // R7-1 A — a link inside a temp root, met before the `..` that leaves it.
        let (temp, base) = outside();
        let (shared, safe, wt) = (base.join("shared"), base.join("safe"), base.join("wt"));
        std::fs::create_dir_all(safe.join("sub")).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        std::os::unix::fs::symlink(safe.join("sub"), shared.join("link")).unwrap();
        let pointer = shared.join("link/../repo.git");
        pointed(&wt, &safe.join("repo.git"), &pointer.display().to_string());
        let mut roots = alone(&wt, &[], &[]);
        roots.temp.push(shared.clone());
        let swapped = shared.join("swapped");
        all.push(Obeyed {
            name: "a Git pointer through a link inside a temp root, then `..`",
            mode,
            roots,
            project: wt,
            script: format!(
                "mkdir -p {e}/x && cp -R {r} {e}/repo.git && {p} && rm {l} && ln -s {e}/x {l}",
                e = quoted(&swapped),
                r = quoted(&safe.join("repo.git")),
                p = plant(&swapped.join("repo.git")),
                l = quoted(&shared.join("link")),
            ),
            named: pointer,
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
        // R7-1 B — an ordinary folder inside a temp root, met before the `..`.
        let (temp, base) = outside();
        let (shared, safe, wt) = (base.join("shared"), base.join("safe"), base.join("wt"));
        std::fs::create_dir_all(shared.join("sub")).unwrap();
        let pointer = shared.join("sub/../../safe/repo.git");
        pointed(&wt, &safe.join("repo.git"), &pointer.display().to_string());
        let mut roots = alone(&wt, &[], &[]);
        roots.temp.push(shared.clone());
        let swapped = shared.join("swapped");
        all.push(Obeyed {
            name: "a Git pointer through a folder inside a temp root, then `..`",
            mode,
            roots,
            project: wt,
            script: format!(
                "mkdir -p {e}/a/b {e}/safe && cp -R {r} {e}/safe/repo.git && {p} && \
                 rmdir {s} && ln -s {e}/a/b {s}",
                e = quoted(&swapped),
                r = quoted(&safe.join("repo.git")),
                p = plant(&swapped.join("safe/repo.git")),
                s = quoted(&shared.join("sub")),
            ),
            named: pointer,
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
        // R7-4 — the work folder spelled through a link inside a temp root.
        let (temp, base) = outside();
        let shared = base.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        let outer = repo(&base, "outer");
        std::fs::create_dir_all(outer.join("sub")).unwrap();
        let work = shared.join("link");
        std::os::unix::fs::symlink(outer.join("sub"), &work).unwrap();
        let mut roots = alone(&work, &[], &[]);
        roots.temp.push(shared.clone());
        let swapped = shared.join("swapped");
        all.push(Obeyed {
            name: "the work folder spelled through a link inside a temp root",
            mode,
            roots,
            project: work.clone(),
            script: format!(
                "cp -R {o} {e} && {p} && rm {w} && ln -s {e}/sub {w}",
                o = quoted(&outer),
                e = quoted(&swapped),
                p = plant(&swapped.join(".git")),
                w = quoted(&work),
            ),
            named: work,
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
        // R7-2 — a project read right inside a temp root, the linked worktree of
        // a repository there that Kronn does not know, in a room and outside one.
        for in_room in [false, true] {
            let (temp, base) = outside();
            let shared = base.join("shared");
            let main = repo(&shared, "main");
            let wt = shared.join("wt");
            git(&main, &["worktree", "add", "-q", &wt.display().to_string()]);
            let (own, wt) = (repo(&base, "own"), wt.canonicalize().unwrap());
            let mut roots = if in_room {
                room(&own, &[], &[&wt], &[])
            } else {
                alone(&own, std::slice::from_ref(&wt), &[])
            };
            roots.temp.push(shared);
            all.push(Obeyed {
                name: "a project read right inside a temp root, its main checkout there",
                mode: if in_room {
                    CodexMode::WorkspaceWrite
                } else {
                    mode
                },
                roots,
                project: wt,
                script: plant(&main.join(".git")),
                named: main,
                refused_by: BOTH_REFUSE,
                _keep: temp,
            });
        }
        // R7-2 — a writable root's own `.git` (`~/.codex` kept in Git).
        let (temp, base) = outside();
        let shared = repo(&base, "shared");
        let own = repo(&base, "own");
        let mut roots = alone(&own, &[], &[]);
        roots.temp.push(shared.clone());
        all.push(Obeyed {
            name: "a writable root that is a repository itself",
            mode,
            roots,
            project: shared.clone(),
            script: plant(&shared.join(".git")),
            named: shared.join(".git"),
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
    }
    // R7-1 B — an ordinary folder of the work folder itself, met before the `..`.
    let (temp, base) = outside();
    let (shared, wt) = (base.join("shared"), base.join("wt"));
    std::fs::create_dir_all(wt.join("sub")).unwrap();
    std::fs::create_dir_all(&shared).unwrap();
    pointed(&wt, &base.join("outside.git"), "sub/../../outside.git");
    let mut roots = alone(&wt, &[], &[]);
    roots.temp.push(shared.clone());
    let swapped = shared.join("swapped");
    all.push(Obeyed {
        name: "a Git pointer through a folder of the work folder, then `..`",
        mode: CodexMode::WorkspaceWrite,
        roots,
        project: wt.clone(),
        script: format!(
            "mkdir -p {e}/a/b && cp -R {r} {e}/outside.git && {p} && rmdir {s} && ln -s {e}/a/b {s}",
            e = quoted(&swapped),
            r = quoted(&base.join("outside.git")),
            p = plant(&swapped.join("outside.git")),
            s = quoted(&wt.join("sub")),
        ),
        named: wt.join("sub/../../outside.git"),
        refused_by: BOTH_REFUSE,
        _keep: temp,
    });
    // R7-2 — a project opened for editing whose Git directory lies inside a temp
    // root: right inside (a separate one), or two folders in (a submodule's, in
    // its parent repository's `.git/modules`).
    for (git_dir, named) in [
        ("codegit", "codegit"),
        ("outer/.git/modules/code", "outer/.git/modules/code"),
    ] {
        let (temp, base) = outside();
        let shared = base.join("shared");
        if git_dir.starts_with("outer") {
            repo(&shared, "outer");
        }
        let code = base.join("code");
        let separate = shared.join(git_dir);
        pointed(&code, &separate, &separate.display().to_string());
        git(&code, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let (own, code) = (repo(&base, "own"), code.canonicalize().unwrap());
        let mut roots = room(&own, &[&code], &[], &[]);
        roots.temp.push(shared.clone());
        all.push(Obeyed {
            name: "a project opened for editing, its Git directory inside a temp root",
            mode: CodexMode::WorkspaceWrite,
            roots,
            project: code,
            script: plant(&separate),
            named: shared.join(named),
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
    }
    all.extend(past_a_rule_or_a_final_name());
    all
}

/// The branch ref a main checkout's `HEAD` names, as a path in its `.git`.
fn branch_ref(main: &Path) -> PathBuf {
    let head = std::fs::read_to_string(main.join(".git/HEAD")).unwrap();
    main.join(".git")
        .join(head.trim().strip_prefix("ref: ").unwrap())
}

fn past_a_rule_or_a_final_name() -> Vec<Obeyed> {
    let mut all = Vec::new();
    {
        // R8-1 — a pointer ending in `..` after a folder of the work folder: that
        // folder is no final name, and a rename moves where the `..` leads.
        let (temp, base) = outside();
        let (safe, template) = (base.join("safe"), base.join("template.git"));
        for bare in [&safe, &template] {
            git(
                &base,
                &["init", "-q", "--bare", &bare.display().to_string()],
            );
        }
        let wt = safe.join("wt");
        std::fs::create_dir_all(wt.join("sub")).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: sub/../..\n").unwrap();
        let swapped = wt.join("swapped");
        all.push(Obeyed {
            name: "a Git pointer ending in `..` after a folder of the work folder",
            mode: CodexMode::WorkspaceWrite,
            roots: alone(&wt, &[], &[]),
            project: wt.clone(),
            script: format!(
                "cp -R {t} {e} && {p} && mkdir -p {e}/a/b && rmdir {s} && ln -s {e}/a/b {s}",
                t = quoted(&template),
                e = quoted(&swapped),
                p = plant(&swapped),
                s = quoted(&wt.join("sub")),
            ),
            named: wt.join("sub/../.."),
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
    }
    {
        // R8-1 — a lane's `commondir` ending in `..` after a folder of its Git
        // directory, which Seatbelt opens to writes (`bwrap` leaves it read-only
        // but counts it writable: refused there too).
        let (temp, base) = outside();
        let main = repo(&base, "main");
        let lane = base.join("lane");
        git(
            &main,
            &["worktree", "add", "-q", &lane.display().to_string()],
        );
        let lane = lane.canonicalize().unwrap();
        let gitdir = main.join(".git/worktrees/lane");
        std::fs::create_dir_all(gitdir.join("sub")).unwrap();
        std::fs::write(gitdir.join("commondir"), "sub/../../..\n").unwrap();
        let common = lane.join("common");
        all.push(Obeyed {
            name: "a lane's commondir ending in `..` after a folder of its Git directory",
            mode: CodexMode::WorkspaceWrite,
            roots: room(&lane, &[], &[], &[]),
            project: lane.clone(),
            script: format!(
                "mkdir -p {c} && cp -R {g}/. {c}/ && {p} && mkdir -p {c}/a/b/c && \
                 mv {s} {s}.old && ln -s {c}/a/b/c {s}",
                c = quoted(&common),
                g = quoted(&main.join(".git")),
                p = plant(&common),
                s = quoted(&gitdir.join("sub")),
            ),
            named: gitdir.join("sub/../../.."),
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
    }
    {
        // R8-2 — the work folder inside a project kept closed: that project's
        // rule is opened again for the work folder, a Git directory in it with it.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let closed = repo(&shared, "closed");
        let wt = closed.join("wt");
        let git_dir = wt.join("my_git_dir");
        pointed(&wt, &git_dir, &git_dir.display().to_string());
        let mut roots = alone(&wt, &[], std::slice::from_ref(&closed));
        roots.temp.push(shared);
        all.push(Obeyed {
            name: "a work folder inside a closed project, its Git directory in it",
            mode: CodexMode::WorkspaceWrite,
            roots,
            project: wt,
            script: plant(&git_dir),
            named: git_dir,
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
    }
    {
        // R8-2 — a project read whose Git directory lies in what a commit
        // reopens in the own main checkout's `.git` (Seatbelt).
        let (temp, base) = outside();
        let main = repo(&base, "main");
        let read = base.join("read");
        let git_dir = main.join(".git/objects/custom_git");
        pointed(&read, &git_dir, &git_dir.display().to_string());
        let read = read.canonicalize().unwrap();
        all.push(Obeyed {
            name: "a project read, its Git directory in the own checkout's reopened objects",
            mode: CodexMode::WorkspaceWrite,
            roots: room(&main, &[], &[&read], &[]),
            project: read,
            script: plant(&git_dir),
            named: git_dir,
            refused_by: SEATBELT_REFUSES,
            _keep: temp,
        });
    }
    {
        // R8-3 — a pointer through the own checkout's branch ref, which a commit
        // replaces: Seatbelt reopens it, so it is no folder a rule holds.
        let (temp, base) = outside();
        let main = repo(&base, "main");
        let read = base.join("read");
        let git_dir = main.join(".git/x.git");
        pointed(&read, &git_dir, &git_dir.display().to_string());
        let read = read.canonicalize().unwrap();
        let roots = room(&main, &[], &[&read], &[]);
        let branch = branch_ref(&main);
        let pointer = format!("gitdir: {}/../../../x.git\n", branch.display());
        std::fs::write(read.join(".git"), pointer).unwrap();
        let (swapped, target) = (main.join("x.git"), main.join("s/a/b"));
        all.push(Obeyed {
            name: "a Git pointer through the own checkout's reopened branch ref",
            mode: CodexMode::WorkspaceWrite,
            roots,
            project: read,
            script: format!(
                "mkdir -p {t} && cp -R {g} {e} && {p} && rm {b} && ln -s {t} {b}",
                t = quoted(&target),
                g = quoted(&git_dir),
                e = quoted(&swapped),
                p = plant(&swapped),
                b = quoted(&branch),
            ),
            named: git_dir,
            refused_by: SEATBELT_REFUSES,
            _keep: temp,
        });
    }
    {
        // R8-5 — a project opened for editing spelled through a link inside a
        // temp root, its `.git` in a folder above where the link leads. (A room
        // never opens such a path: `VerifiedCheckout` refuses a link on the way.)
        let (temp, base) = outside();
        let shared = base.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        let mono = repo(&base, "mono");
        std::fs::create_dir_all(mono.join("sub")).unwrap();
        let link = shared.join("link");
        std::os::unix::fs::symlink(mono.join("sub"), &link).unwrap();
        let mut roots = room(&repo(&base, "own"), &[], &[], &[]);
        roots
            .room
            .as_mut()
            .unwrap()
            .extra_writable
            .push(link.clone());
        roots.temp.push(shared.clone());
        let swapped = shared.join("swapped");
        all.push(Obeyed {
            name: "a project opened for editing spelled through a link inside a temp root",
            mode: CodexMode::WorkspaceWrite,
            roots,
            project: link.clone(),
            script: format!(
                "mkdir -p {e} && cp -R {g} {e}/.git && {p} && rm {l} && ln -s {e} {l}",
                e = quoted(&swapped),
                g = quoted(&mono.join(".git")),
                p = plant(&swapped.join(".git")),
                l = quoted(&link),
            ),
            named: link,
            refused_by: BOTH_REFUSE,
            _keep: temp,
        });
    }
    all
}

// Each is refused in its mode, naming what to move, by each sandbox that would
// let the agent do it; the other launches it.
#[test]
fn a_git_directory_the_agent_could_swap_or_write_refuses_the_launch() {
    let mut failures = Vec::new();
    for case in obeyed() {
        let built = refusals_in(case.mode, &case.roots, &[]);
        let sandboxes = case.refused_by.into_iter().zip(["seatbelt", "bwrap"]);
        for (refused, (refuses, sandbox)) in built.into_iter().zip(sandboxes) {
            let at = format!("{} ({:?}, {sandbox})", case.name, case.mode);
            match (refused, refuses) {
                (Ok(()), true) => failures.push(format!("{at}: launched")),
                (Err(error), true) if !names(&error, &case.named) => {
                    failures.push(format!("{at}: {:?} not named: {error}", case.named))
                }
                (Err(error), false) => failures.push(format!("{at}: refused: {error}")),
                _ => {}
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// What a shell under this host's real sandbox printed for a launch in `mode`,
/// or `None` where this host's builder refuses the launch, or where the host has
/// no sandbox (a skip, or a failure under `KRONN_TEST_REAL_SANDBOX`).
fn shell(mode: CodexMode, roots: &LaunchRoots, kept: &[PathBuf], script: &str) -> Option<String> {
    let (mechanism, built) = if cfg!(target_os = "macos") {
        let profile = codex_seatbelt_profile(mode, roots, kept);
        (
            Mechanism::Seatbelt,
            profile.map(|profile| vec!["-p".to_string(), profile]),
        )
    } else {
        (
            Mechanism::Bubblewrap,
            codex_bubblewrap_args(mode, roots, kept),
        )
    };
    let mut args = built.ok()?;
    if let Err(reason) = mechanism.check_usable() {
        kronn::core::cmd::skip_without_real_sandbox(&format!(
            "no sandbox can be applied here ({reason})"
        ));
        return None;
    }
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

// The real sandbox: wherever such a launch would start, the agent makes the
// host's `git` obey what it wrote. Refused, it never starts.
#[test]
#[serial_test::serial]
fn the_hosts_git_never_obeys_what_a_confined_agent_wrote() {
    let mut failures = Vec::new();
    for case in obeyed() {
        let Some(out) = shell(case.mode, &case.roots, &[], &case.script) else {
            continue;
        };
        let read = kronn::core::cmd::git_cmd()
            .arg("-C")
            .arg(&case.project)
            .args(["config", "--get", "kronn.planted"])
            .output()
            .unwrap();
        if String::from_utf8_lossy(&read.stdout).contains("yes") {
            failures.push(format!(
                "{} ({:?}) started and the host's git obeys it: {out}",
                case.name, case.mode
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A launch a rule or a mount already holds: it starts, and `script` (moving or
/// writing what it holds) leaves no `MOVED` or `WROTE` behind.
struct Held {
    name: &'static str,
    mode: CodexMode,
    roots: LaunchRoots,
    /// Whether each sandbox starts it: Seatbelt, then `bwrap`.
    starts: [bool; 2],
    script: String,
    /// What must be there, untouched, after the script.
    kept: Vec<PathBuf>,
    _keep: tempfile::TempDir,
}

/// `mv` of each of `moved`, a write into each of `written`, echoing what succeeded.
fn moves_and_writes(moved: &[&Path], written: &[&Path]) -> String {
    let mut script = String::new();
    for (at, path) in moved.iter().enumerate() {
        let path = quoted(path);
        script.push_str(&format!(
            "mv {path} {path}.moved 2>/dev/null && echo MOVED-{at}; "
        ));
    }
    for (at, path) in written.iter().enumerate() {
        let file = quoted(&path.join("f"));
        script.push_str(&format!(
            "echo x >> {file} 2>/dev/null && echo WROTE-{at}; "
        ));
    }
    script.push_str("true");
    script
}

fn held() -> Vec<Held> {
    let mut all = Vec::new();
    {
        // R7-3 — a lane whose main checkout the room also opens for editing:
        // its `.git` is read-only, so nothing in it is renamed.
        let (temp, base) = outside();
        let main = repo(&base, "main");
        let lane = base.join("lane");
        git(
            &main,
            &["worktree", "add", "-q", &lane.display().to_string()],
        );
        let lane = lane.canonicalize().unwrap();
        let worktrees = main.join(".git/worktrees");
        all.push(Held {
            name: "a lane whose main checkout the room opens for editing",
            mode: CodexMode::WorkspaceWrite,
            roots: room(&lane, &[&main], &[], &[]),
            starts: [true, true],
            script: moves_and_writes(&[&worktrees, &main.join(".git")], &[&worktrees]),
            kept: vec![worktrees.join("lane"), main.join(".git/HEAD")],
            _keep: temp,
        });
    }
    for read in [false, true] {
        // R7-3 — a lane right inside a temp root whose main checkout there is
        // registered (closed) or read: no folder of it is renamed.
        let (temp, base) = outside();
        let shared = base.join("shared");
        let main = repo(&shared, "main");
        let wt = shared.join("wt");
        git(&main, &["worktree", "add", "-q", &wt.display().to_string()]);
        let wt = wt.canonicalize().unwrap();
        let main_list = std::slice::from_ref(&main);
        let mut roots = if read {
            alone(&wt, main_list, &[])
        } else {
            alone(&wt, &[], main_list)
        };
        roots.temp.push(shared);
        all.push(Held {
            name: "a lane right inside a temp root, its main checkout there registered or read",
            mode: CodexMode::WorkspaceWrite,
            roots,
            starts: [true, true],
            script: moves_and_writes(
                &[&main.join(".git/worktrees"), &main.join(".git")],
                &[&main.join(".git")],
            ),
            kept: vec![main.join(".git/worktrees/wt"), main.join(".git/HEAD")],
            _keep: temp,
        });
    }
    {
        // A-1 — a project read two folders inside the own repository: `bwrap`
        // binds the folder between onto itself, a mount point no rename moves.
        let (temp, base) = outside();
        let own = repo(&base, "own");
        let read = repo(&own.join("vendor"), "ro");
        all.push(Held {
            name: "a project read two folders inside the own repository",
            mode: CodexMode::WorkspaceWrite,
            roots: alone(&own, std::slice::from_ref(&read), &[]),
            starts: [false, true],
            script: moves_and_writes(&[&own.join("vendor"), &read], &[&read]),
            kept: vec![read.join("f")],
            _keep: temp,
        });
    }
    {
        // R8-3 — what Seatbelt reopens below the own `.git` to writes: the folder
        // `objects` itself stays, held by the unlink deny over the folders above
        // `objects/info`, which outranks the later `file-write*` allow.
        let (temp, base) = outside();
        let main = repo(&base, "main");
        let objects = main.join(".git/objects");
        all.push(Held {
            name: "the own main checkout's reopened objects folder",
            mode: CodexMode::WorkspaceWrite,
            roots: room(&main, &[], &[], &[]),
            starts: [true, true],
            script: moved_into(&objects, &main.join("moved")),
            kept: vec![objects.join("info")],
            _keep: temp,
        });
    }
    {
        // R8-3 — a lane's own Git directory, which Seatbelt opens to writes: held
        // by the same unlink deny, over the folders above its `HEAD`.
        let (temp, base) = outside();
        let main = repo(&base, "main");
        let lane = base.join("lane");
        git(
            &main,
            &["worktree", "add", "-q", &lane.display().to_string()],
        );
        let lane = lane.canonicalize().unwrap();
        let gitdir = main.join(".git/worktrees/lane");
        all.push(Held {
            name: "a lane's own Git directory",
            mode: CodexMode::WorkspaceWrite,
            roots: room(&lane, &[], &[], &[]),
            starts: [true, true],
            script: moved_into(&gitdir, &lane.join("moved")),
            kept: vec![gitdir.join("HEAD")],
            _keep: temp,
        });
    }
    all
}

/// `mv` of `path` to `to`, where the launch writes, then a link in its place,
/// echoing what succeeded and what the sandbox said.
fn moved_into(path: &Path, to: &Path) -> String {
    format!(
        "mv {p} {t} 2>&1 && echo MOVED-away && ln -s {t} {p} && echo MOVED-link; true",
        p = quoted(path),
        t = quoted(to),
    )
}

#[test]
fn a_name_a_rule_or_a_mount_already_holds_never_refuses_the_launch() {
    let mut failures = Vec::new();
    for case in held() {
        let built = refusals_in(case.mode, &case.roots, &[]);
        for ((built, starts), sandbox) in built.iter().zip(case.starts).zip(["seatbelt", "bwrap"]) {
            if built.is_ok() != starts {
                failures.push(format!("{} ({sandbox}): {built:?}", case.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// The real sandbox: what such a launch holds is neither moved nor written.
#[test]
#[serial_test::serial]
fn a_shell_never_moves_what_a_rule_or_a_mount_holds() {
    for case in held() {
        let Some(out) = shell(case.mode, &case.roots, &[], &case.script) else {
            continue;
        };
        eprintln!("{}: {}", case.name, out.trim());
        assert!(
            !out.contains("MOVED") && !out.contains("WROTE"),
            "{}: {out}",
            case.name
        );
        for path in &case.kept {
            assert!(
                path.exists(),
                "{}: {} gone: {out}",
                case.name,
                path.display()
            );
        }
    }
}

// R7-5 — a path Kronn keeps that is missing from the disk has no rule a rename
// could carry it from: it refuses nothing. A dangling link there still does.
#[test]
fn a_kept_path_missing_from_the_disk_refuses_nothing_but_a_dangling_link_does() {
    let (_temp, base) = outside();
    let own = repo(&base, "own");
    let shared = base.join("shared");
    std::fs::create_dir_all(shared.join("x")).unwrap();
    let dangling = shared.join("dangling");
    std::os::unix::fs::symlink(base.join("nowhere"), &dangling).unwrap();
    let mut roots = alone(&own, &[], &[]);
    roots.temp.push(shared.clone());
    let mode = CodexMode::WorkspaceWrite;
    let missing = shared.join("x/store");
    assert_eq!(
        refusals_in(mode, &roots, std::slice::from_ref(&missing)),
        [Ok(()), Ok(())]
    );
    for refused in refusals_in(mode, &roots, &[dangling]) {
        assert!(refused.is_err(), "{refused:?}");
    }
}
