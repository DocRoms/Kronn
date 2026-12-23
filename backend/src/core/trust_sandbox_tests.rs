use super::*;
use crate::core::cmd::skip_without_real_sandbox;
use crate::core::task_worker_sandbox::Mechanism;
use serial_test::serial;
use std::path::Path;

fn probe(program: &str, args: &[&str], cwd: &Path) -> ProbeCommand {
    ProbeCommand {
        program: program.to_string(),
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
        timeout: std::time::Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    }
}

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn the_seatbelt_profile_allows_by_default_and_closes_only_the_data_dir() {
    let profile = seatbelt_profile(&[PathBuf::from("/data/kronn")]).unwrap();
    assert!(profile.starts_with("(version 1)\n(allow default)\n"));
    assert!(profile.contains("(deny file-read* file-write*\n  (subpath \"/data/kronn\")\n)"));
    // The deny comes after the allow: the last matching rule wins.
    assert!(profile.find("(allow default)") < profile.find("(deny file-read*"));
    // Nothing else is closed: not the network, not the Kronn API port, not Docker;
    // only the folder above it cannot be renamed (KT-2311).
    assert_eq!(profile.matches("(deny ").count(), 2);
    assert!(profile.ends_with(")\n(deny file-write-unlink file-clone\n  (literal \"/data\")\n)\n"));
    assert!(!profile.contains("network"), "{profile}");
}

#[test]
fn the_profile_escapes_the_path() {
    let profile = seatbelt_profile(&[PathBuf::from("/d/\"x\"")]).unwrap();
    assert!(profile.contains("\"/d/\\\"x\\\"\""));
}

/// A data directory reached through a symlink (a linked `$HOME`, a
/// `KRONN_DATA_DIR` through a link): `/` is bind-mounted, so a tmpfs over the
/// alias alone leaves the real directory readable. The tmpfs goes over the
/// resolved path, once, whichever form is given.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn bubblewrap_hides_the_resolved_data_dir_when_it_is_given_through_a_symlink() {
    let base = tempfile::tempdir().unwrap();
    let real = base.path().join("real-data");
    std::fs::create_dir(&real).unwrap();
    let link = base.path().join("linked-data");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let resolved = real_path(&real).to_string_lossy().into_owned();

    for given in [vec![link.clone()], vec![link.clone(), real.clone()]] {
        assert_eq!(
            bubblewrap_mount_points(&given).unwrap(),
            vec![resolved.clone()]
        );
        let args = bubblewrap_args(&given).unwrap();
        let mounts: Vec<&String> = args
            .iter()
            .enumerate()
            .filter(|(_, arg)| *arg == "--tmpfs")
            .map(|(at, _)| &args[at + 1])
            .collect();
        assert_eq!(mounts, vec![&resolved], "{args:?}");
    }

    // The worker sandbox's own `hiding` goes through the same resolution.
    let worker_args =
        crate::core::task_worker_sandbox::bubblewrap_args_hiding(&[], None, &[link]).unwrap();
    let at = worker_args.iter().position(|a| *a == resolved).unwrap();
    assert_eq!(worker_args[at - 1], "--tmpfs", "{worker_args:?}");
    assert_eq!(worker_args.iter().filter(|a| **a == resolved).count(), 1);
}

/// Gemini review: the worker sandbox emits the tmpfs mounts while it builds the
/// list, over every bind (the Docker socket included), before the namespace
/// flags and the `--` sentinel, whether or not the network is unshared. Nothing
/// is spliced into a finished list, so an option never splits and a path or
/// command named like a flag cannot move the mounts.
#[cfg(unix)] // asserts POSIX paths (/work, /var/run/docker.sock)
#[test]
fn the_worker_sandbox_hides_the_data_dir_inside_the_options_before_the_command() {
    use crate::core::task_worker_sandbox::{
        bubblewrap_args_hiding, bubblewrap_args_with, confine, SandboxPolicy,
    };
    let data = tempfile::tempdir().unwrap();
    let resolved = real_path(data.path()).to_string_lossy().into_owned();
    let hidden = [data.path().to_path_buf()];
    let mounts = |args: &[String]| -> Vec<usize> {
        args.iter()
            .enumerate()
            .filter(|(at, arg)| *arg == "--tmpfs" && args.get(at + 1) == Some(&resolved))
            .map(|(at, _)| at)
            .collect()
    };

    for (writable, socket) in [
        (vec![], None),
        (vec![PathBuf::from("/work")], None),
        (
            vec![PathBuf::from("/work")],
            Some(Path::new("/var/run/docker.sock")),
        ),
    ] {
        let hiding = bubblewrap_args_hiding(&writable, socket, &hidden).unwrap();
        let found = mounts(&hiding);
        assert_eq!(found.len(), 1, "{hiding:?}");
        // Taking the two mount tokens out gives back the list without hiding,
        // byte for byte: no option was split.
        let mut rest = hiding.clone();
        rest.drain(found[0]..found[0] + 2);
        assert_eq!(
            rest,
            bubblewrap_args_with(&writable, socket).unwrap(),
            "{hiding:?}"
        );
        // On top of every bind, before the namespace flags and the sentinel.
        assert!(hiding
            .iter()
            .rposition(|a| a == "--bind")
            .is_none_or(|bind| bind + 2 < found[0]));
        assert!(found[0] < hiding.iter().position(|a| a == "--unshare-net").unwrap());
        assert_eq!(hiding.last().map(String::as_str), Some("--"));
        assert_eq!(hiding.iter().filter(|a| *a == "--").count(), 1);
    }

    // Through `confine`: the command comes last, after the only `--`, even when
    // it and its arguments are named like options.
    let policy = SandboxPolicy {
        write_roots: vec![PathBuf::from("/work")],
        temp_dir: PathBuf::from("/work/tmp"),
        docker_socket: None,
        hidden: hidden.to_vec(),
        read_only: Vec::new(),
        read_only_git_under: Vec::new(),
    };
    let command = probe(
        "--unshare-net",
        &["--", "--tmpfs", "--unshare-net"],
        Path::new("/work"),
    );
    let confined = confine(Mechanism::Bubblewrap, &policy, &command).unwrap();
    let sentinel = confined.args.iter().position(|a| a == "--").unwrap();
    assert_eq!(
        &confined.args[sentinel + 1..],
        ["--unshare-net", "--", "--tmpfs", "--unshare-net"]
    );
    assert_eq!(mounts(&confined.args[..sentinel]).len(), 1);
    assert_eq!(mounts(&confined.args[sentinel..]).len(), 0);
}

#[test]
fn bubblewrap_replaces_the_data_dir_by_an_empty_tmpfs_and_keeps_the_host_network() {
    let dir = tempfile::tempdir().unwrap();
    let args =
        bubblewrap_args(&[dir.path().to_path_buf(), PathBuf::from("/does/not/exist")]).unwrap();
    let at = |needle: &str| args.iter().position(|a| a == needle);
    let tmpfs = at("--tmpfs").expect("a tmpfs hides the data dir");
    assert_eq!(args[tmpfs + 1], real_path(dir.path()).to_string_lossy());
    assert_eq!(args.iter().filter(|a| *a == "--tmpfs").count(), 1);
    assert!(at("--share-net").is_some(), "the host network is kept");
    assert!(
        at("--unshare-net").is_none() && at("--unshare-all").is_none(),
        "the network is never cut"
    );
    assert!(at("--die-with-parent").is_some() && at("--new-session").is_some());
    // A private PID namespace and a fresh /proc: the host's /proc is no way
    // around the tmpfs (`/proc/<pid>/root/<data dir>`).
    assert!(at("--unshare-pid").is_some());
    let proc_mount = at("--proc").expect("a fresh /proc is mounted");
    assert_eq!(args[proc_mount + 1], "/proc");
    assert!(
        proc_mount > at("--bind").unwrap() && proc_mount < tmpfs,
        "the fresh /proc replaces the bound one, before the tmpfs"
    );
    assert_eq!(args.last().map(String::as_str), Some("--"));
    assert!(
        at("--bind").unwrap() < tmpfs,
        "the tmpfs is mounted over the bind"
    );
}

#[test]
fn a_wrapped_command_is_the_launcher_then_the_profile_then_the_program() {
    let confinement = LevelConfinement::with(Mechanism::Seatbelt, vec![PathBuf::from("/d")]);
    let (program, args) = confinement
        .wrap("gh", &["pr".into(), "list".into()])
        .unwrap();
    assert_eq!(program, "/usr/bin/sandbox-exec");
    assert_eq!(args[0], "-p");
    assert_eq!(args[1], seatbelt_profile(&[PathBuf::from("/d")]).unwrap());
    assert_eq!(&args[2..], ["gh", "pr", "list"]);

    let confinement = LevelConfinement::with(Mechanism::Bubblewrap, vec![]);
    let (program, args) = confinement.wrap("gh", &["pr".into()]).unwrap();
    assert_eq!(program, "bwrap");
    assert_eq!(&args[args.len() - 3..], ["--", "gh", "pr"]);
}

#[test]
fn the_protected_dirs_hold_the_data_dir_as_given_and_resolved() {
    let real = tempfile::tempdir().unwrap();
    let link = real.path().parent().unwrap().join(format!(
        "kronn-link-{}",
        real.path().file_name().unwrap().to_string_lossy()
    ));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(real.path(), &link).unwrap();
        let dirs = protected_from(vec![link.clone()]);
        assert!(dirs.contains(&link));
        assert!(dirs.contains(&real_path(real.path())));
        std::fs::remove_file(&link).unwrap();
    }
}

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn a_docker_argument_that_names_the_data_dir_or_a_parent_is_caught() {
    let protected = vec![PathBuf::from("/home/me/.config/kronn")];
    let cwd = std::env::temp_dir();
    let hit = |arg: &str| argv_reaches_protected(&[arg.to_string()], &protected, &cwd).is_some();
    assert!(hit("/home/me/.config/kronn:/data"));
    assert!(hit("/home/me/.config/kronn/kronn.db:/db"));
    assert!(hit("type=bind,source=/home/me/.config,target=/c"));
    assert!(hit("/home/me/.config:/c"));
    assert!(hit("/:/host"));
    assert!(!hit("/home/me/project:/work"));
    assert!(!hit("/home/me/.config/kronn-other:/x"));
    assert!(!hit("--rm"));
    assert!(!hit("alpine:3"));
    // The short flag glued to its value, which Docker accepts.
    assert!(hit("-v/home/me/.config/kronn:/data"));
    assert!(hit("-v/:/host"));
    assert!(hit("-v\"/home/me/.config:/c\""));
    assert!(!hit("-v/home/me/project:/work"));
    assert!(!hit("-it"));
}

/// Docker (pflag) reads a group of short flags letter by letter, the last one
/// taking the glued value: every suffix after the leading letters is a source.
#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn a_docker_volume_glued_to_a_group_of_short_flags_is_caught() {
    let protected = vec![PathBuf::from("/home/me/.config/kronn")];
    let cwd = std::env::temp_dir();
    let hit = |arg: &str| argv_reaches_protected(&[arg.to_string()], &protected, &cwd).is_some();
    assert!(hit("-itv/home/me/.config/kronn:/c"));
    assert!(hit("-dv/home/me/.config/kronn:/c"));
    assert!(hit("-itdv/home/me/.config:/c"));
    assert!(hit("-itv/:/host"));
    assert!(hit("-itv\"/home/me/.config/kronn:/c\""));
    assert!(!hit("-itv/home/me/project:/work"));
    assert!(!hit("-itd"));
    assert!(!hit("-itv"));
    // `~` and `$HOME` expand the way the shell would, behind a group too.
    let home = Path::new("/home/me");
    let hit_home = |arg: &str| {
        argv_reaches_protected_from(&[arg.to_string()], &protected, &cwd, Some(home)).is_some()
    };
    assert!(hit_home("-dv~/.config/kronn:/c"));
    assert!(hit_home("-itv~/.config:/c"));
    assert!(hit_home("-itv$HOME/.config/kronn:/c"));
    assert!(!hit_home("-itv~/project:/c"));
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_docker_volume_that_reaches_the_data_dir_through_a_symlink_is_caught() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let work = root.path().join("worktree");
    std::fs::create_dir(&work).unwrap();
    // A worktree link to the data dir, and one to the directory holding it.
    std::os::unix::fs::symlink(&data, work.join("vault")).unwrap();
    std::os::unix::fs::symlink(root.path(), work.join("everything")).unwrap();
    let protected = protected_from(vec![data.clone()]);
    let hit = |arg: String| argv_reaches_protected(&[arg], &protected, &work).is_some();
    assert!(hit(format!("{}:/x", work.join("vault").display())));
    assert!(hit(format!(
        "type=bind,source={},target=/x",
        work.join("everything").display()
    )));
    assert!(hit(format!("{}:/x", work.join("vault/kronn.db").display())));
    assert!(!hit(format!("{}:/x", work.display())));
}

/// The forms a shell expands before Docker sees them, and the ones Docker
/// resolves against the working directory: `~`, `$HOME`, `${HOME}`, `./link`.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_docker_volume_written_with_a_tilde_a_variable_or_a_relative_link_is_caught() {
    let root = tempfile::tempdir().unwrap();
    let home = real_path(root.path());
    let data = home.join(".config/kronn");
    std::fs::create_dir_all(&data).unwrap();
    let work = home.join("worktree");
    std::fs::create_dir(&work).unwrap();
    std::os::unix::fs::symlink(&data, work.join("link-to-data")).unwrap();
    std::os::unix::fs::symlink(home.join(".config"), work.join("link-to-config")).unwrap();
    let protected = protected_from(vec![data.clone()]);
    let other_cwd = std::env::temp_dir();
    let hit = |arg: &str, cwd: &Path| {
        argv_reaches_protected_from(&[arg.to_string()], &protected, cwd, Some(&home)).is_some()
    };

    // The very example of the doc, and its siblings.
    assert!(hit("~/.config:/x", &work));
    assert!(hit("~/.config/kronn:/x", &work));
    assert!(hit("~:/x", &work));
    assert!(hit("$HOME/.config:/x", &work));
    assert!(hit("${HOME}/.config/kronn:/x", &work));
    assert!(hit("type=bind,source=~/.config/kronn,target=/x", &work));
    assert!(hit("\"~/.config:/x\"", &work));
    // A relative source is the validation's, not the backend's.
    assert!(hit("./link-to-data:/x", &work));
    assert!(hit("./link-to-config/kronn:/x", &work));
    assert!(
        hit("link-to-data:/x", &work),
        "an existing bare name is a path"
    );
    assert!(hit("type=bind,source=./link-to-data,target=/x", &work));
    assert!(hit("../.config:/x", &work));
    assert!(hit(".:/x", &home.join(".config")));
    assert!(
        !hit("./link-to-data:/x", &other_cwd),
        "the link lives in the worktree"
    );
    // The short flag glued to its value (`-v~/…`), and the long forms.
    assert!(hit("-v~/.config/kronn:/x", &work));
    assert!(hit("-v$HOME/.config:/x", &work));
    assert!(hit("-v./link-to-data:/x", &work));
    assert!(hit("--volume=~/.config/kronn:/x", &work));
    assert!(hit("--volume=./link-to-data:/x", &work));
    assert!(hit(
        "--mount=type=bind,source=~/.config/kronn,target=/x",
        &work
    ));
    assert!(hit("--mount=type=bind,src=./link-to-data,dst=/x", &work));
    assert!(!hit("-v~/project:/x", &work));
    assert!(!hit("--volume=~/project:/x", &work));
    // What stays allowed.
    assert!(!hit("~/project:/x", &work));
    assert!(!hit("$HOME/worktree:/x", &work));
    assert!(!hit("./src:/x", &work));
    assert!(!hit("alpine:3", &work));
    assert!(!hit("$UNDEFINED_KRONN_TEST_VAR/x:/x", &work));
}

// ── the real sandbox ────────────────────────────────────────────────────────
// Applied for real where the host allows it (macOS locally, Linux in CI); a
// host that cannot apply a sandbox, or that is inside another one (macOS
// refuses a nested Seatbelt), skips with a line on stderr, and fails instead
// under KRONN_TEST_REAL_SANDBOX=1 (KT-2274).

fn real_confinement(protected: Vec<PathBuf>) -> Option<LevelConfinement> {
    match Mechanism::usable_on_host() {
        Ok(mechanism) => Some(LevelConfinement::with(mechanism, protected)),
        Err(reason) => {
            skip_without_real_sandbox(&format!("no sandbox can be applied here ({reason})"));
            None
        }
    }
}

/// `clonefile(argv[1], argv[2])` (macOS), exit 0 when it cloned.
const CLONE: &str = "import ctypes, sys; libc = ctypes.CDLL(None, use_errno=True); \
                     sys.exit(libc.clonefile(sys.argv[1].encode(), sys.argv[2].encode(), 0) != 0)";

async fn succeeds(confinement: Option<&LevelConfinement>, program: &str, args: &[&str]) -> bool {
    run(confinement, program, args).await.0
}

/// Printed inside the sandbox before the command: its absence means the
/// launcher failed to start or set up, which is never a denial (KT-2274).
const STARTED: &str = "kronn-sandbox-started\n";

/// Whether `program args` succeeded, and its stdout. Under a confinement, a
/// launcher that never reached the command fails the test with its stderr.
pub(crate) async fn run(
    confinement: Option<&LevelConfinement>,
    program: &str,
    args: &[&str],
) -> (bool, String) {
    let cwd = std::env::temp_dir();
    let Some(confinement) = confinement else {
        let mut command = crate::core::cmd::async_cmd(program, ChildRoute::QuickExec);
        command
            .args(args)
            .current_dir(&cwd)
            .stdin(std::process::Stdio::null());
        return match command.output().await {
            Ok(out) => (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
            ),
            Err(_) => (false, String::new()),
        };
    };
    let script = format!("printf '{}'; exec \"$@\"", STARTED.replace('\n', "\\n"));
    let mut wrapped = vec!["-c", &script, "sh", program];
    wrapped.extend_from_slice(args);
    let probe = probe("sh", &wrapped, &cwd);
    let mut command = confinement.command(&probe, ChildRoute::QuickExec).unwrap();
    command.stdin(std::process::Stdio::null());
    let out = command
        .output()
        .await
        .unwrap_or_else(|error| panic!("the sandbox launcher did not start: {error}"));
    let stdout = String::from_utf8_lossy(&out.stdout);
    match stdout.strip_prefix(STARTED) {
        Some(rest) => (out.status.success(), rest.to_string()),
        None => panic!(
            "the sandbox never started `{program}` ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ),
    }
}

/// A file outside any protected directory, for the controls inside a sandbox.
fn harmless_file() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let file = real_path(dir.path()).join("README");
    std::fs::write(&file, "hello").unwrap();
    (dir, file)
}

/// A data dir shaped like Kronn's, with the files a command must not read.
fn fake_data_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "encryption_key",
        "kronn.db",
        "recovery.key",
        "human-admin-secret",
        "config.toml",
        "trust-proof.json",
    ] {
        std::fs::write(dir.path().join(name), "secret").unwrap();
    }
    std::fs::create_dir(dir.path().join("backups")).unwrap();
    std::fs::write(dir.path().join("backups/kronn.db.bak"), "secret").unwrap();
    dir
}

#[tokio::test]
#[serial]
async fn a_level_approved_line_cannot_read_the_encryption_key_or_the_database() {
    let data = fake_data_dir();
    let Some(confinement) = real_confinement(protected_from(vec![data.path().to_path_buf()]))
    else {
        return;
    };
    let (_dir, harmless) = harmless_file();
    assert!(
        succeeds(Some(&confinement), "cat", &[&harmless.to_string_lossy()]).await,
        "control: a file outside the data dir is read inside the sandbox"
    );
    for name in [
        "encryption_key",
        "kronn.db",
        "recovery.key",
        "human-admin-secret",
        "config.toml",
        "trust-proof.json",
        "backups/kronn.db.bak",
    ] {
        let file = data.path().join(name);
        let file = file.to_string_lossy();
        assert!(
            succeeds(None, "cat", &[&file]).await,
            "control: {name} is readable without the sandbox"
        );
        assert!(
            !succeeds(Some(&confinement), "cat", &[&file]).await,
            "{name} was read from inside the sandbox"
        );
    }
}

/// Bubblewrap only: the data dir is not reachable through the host's `/proc`
/// (`/proc/<our pid>/root/...` crosses a mount namespace for the same uid).
/// Self-skips where bubblewrap is not usable.
#[cfg(target_os = "linux")] // walks around the tmpfs through /proc, which Windows lacks
#[tokio::test]
#[serial]
async fn a_level_approved_line_cannot_walk_around_the_tmpfs_through_proc() {
    let data = fake_data_dir();
    if let Err(reason) = Mechanism::usable_on_host() {
        let missing = format!("no bubblewrap can be applied here ({reason})");
        return skip_without_real_sandbox(&missing);
    }
    let confinement = LevelConfinement::with(
        Mechanism::Bubblewrap,
        protected_from(vec![data.path().to_path_buf()]),
    );
    let through_proc = format!(
        "/proc/{}/root{}/encryption_key",
        std::process::id(),
        data.path().display()
    );
    assert!(
        succeeds(None, "cat", &[&through_proc]).await,
        "control: the key is readable through /proc without the sandbox"
    );
    // Control: the sandbox's own /proc walks to a file outside the data dir.
    let (_dir, harmless) = harmless_file();
    let own_proc = format!("/proc/self/root{}", harmless.display());
    assert!(
        succeeds(Some(&confinement), "cat", &[&own_proc]).await,
        "control: {own_proc} is read inside the sandbox"
    );
    assert!(
        !succeeds(Some(&confinement), "cat", &[&through_proc]).await,
        "the key was read through /proc from inside the sandbox"
    );
}

#[tokio::test]
#[serial]
async fn a_level_approved_line_cannot_write_into_the_data_dir() {
    let data = fake_data_dir();
    let Some(confinement) = real_confinement(protected_from(vec![data.path().to_path_buf()]))
    else {
        return;
    };
    let elsewhere = tempfile::tempdir().unwrap();
    let written = real_path(elsewhere.path()).join("written");
    let control = format!("echo x > '{}'", written.display());
    assert!(
        succeeds(Some(&confinement), "bash", &["-c", &control]).await,
        "control: a file outside the data dir is written inside the sandbox"
    );
    assert!(
        written.exists(),
        "control: the write outside reached the disk"
    );
    // Seatbelt denies the write; bwrap lets it land in its tmpfs, which dies
    // with the command: either way the real data dir is untouched.
    let kept_out = |wrote: bool| !wrote || confinement.mechanism() == Mechanism::Bubblewrap;
    let target = data.path().join("planted");
    let script = format!("echo x > '{}'", target.display());
    assert!(kept_out(
        succeeds(Some(&confinement), "bash", &["-c", &script]).await
    ));
    assert!(!target.exists(), "the sandbox let a command plant a file");
    let overwrite = format!(
        "echo x > '{}'",
        data.path().join("encryption_key").display()
    );
    assert!(kept_out(
        succeeds(Some(&confinement), "bash", &["-c", &overwrite]).await
    ));
    assert_eq!(
        std::fs::read_to_string(data.path().join("encryption_key")).unwrap(),
        "secret"
    );
}

#[tokio::test]
#[serial]
async fn a_level_approved_line_reaches_the_network_and_the_kronn_api_port_but_not_the_key() {
    // A listener stands for the Kronn API: the agents' MCP bridge and the
    // owner's Quick Exec scripts go through it, so the sandbox leaves it open
    // (the human-only routes are guarded by the TOTP proof, not the network).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let data = fake_data_dir();
    let Some(confinement) = real_confinement(protected_from(vec![data.path().to_path_buf()]))
    else {
        return;
    };
    let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
    assert!(
        succeeds(None, "bash", &["-c", &connect]).await,
        "control: the port answers outside the sandbox"
    );
    assert!(
        succeeds(Some(&confinement), "bash", &["-c", &connect]).await,
        "the sandbox cut the network or the Kronn API port"
    );
    let key = data.path().join("encryption_key");
    assert!(
        !succeeds(Some(&confinement), "cat", &[&key.to_string_lossy()]).await,
        "the encryption key was read from inside the sandbox"
    );
    drop(listener);
}

#[tokio::test]
#[serial]
async fn the_sandbox_leaves_the_rest_of_the_machine_to_the_command() {
    let data = fake_data_dir();
    let Some(confinement) = real_confinement(protected_from(vec![data.path().to_path_buf()]))
    else {
        return;
    };
    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("README"), "hello").unwrap();
    let file = project.path().join("README");
    assert!(succeeds(Some(&confinement), "cat", &[&file.to_string_lossy()]).await);
    let out = project.path().join("out");
    let script = format!("echo x > '{}'", out.display());
    assert!(succeeds(Some(&confinement), "bash", &["-c", &script]).await);
    assert!(out.exists(), "other repositories stay writable");
}

#[test]
fn a_host_without_a_sandbox_reports_the_protection_unavailable_and_runs_unconfined() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "a_host_without_a_sandbox_reports_the_protection_unavailable_and_runs_unconfined",
        || {
            set_protect_vault(true);
            set_test_unavailable(Some("`bwrap` is not installed"));
            match vault_protection() {
                VaultProtection::Unavailable(reason) => {
                    assert!(reason.contains("bwrap"), "{reason}")
                }
                other => panic!("{other:?}"),
            }
            let missing = vault_protection().missing().unwrap();
            assert!(
                missing.contains("Kronn vault protection is unavailable on this machine"),
                "{missing}"
            );
            assert!(
                missing.contains("no sandbox-exec or bubblewrap"),
                "{missing}"
            );
            // The level is not refused: the command simply has no sandbox to run under.
            assert!(confinement().is_none());
            set_test_unavailable(None);
            assert!(vault_protection().is_active());
            assert!(confinement().is_some());
        },
    );
}

#[test]
fn the_setting_turns_the_protection_off_and_it_is_on_by_default() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "the_setting_turns_the_protection_off_and_it_is_on_by_default",
        || {
            set_test_unavailable(None);
            assert!(protect_vault_setting(), "on by default");
            assert!(vault_protection().is_active());
            set_protect_vault(false);
            assert_eq!(vault_protection(), VaultProtection::Disabled);
            assert!(
                confinement().is_none(),
                "off: level-granted commands run unconfined, as the owner chose"
            );
            assert!(vault_protection()
                .missing()
                .unwrap()
                .contains("protect_vault_from_agents"));
            set_protect_vault(true);
            assert!(confinement().is_some());
        },
    );
}

#[test]
fn only_macos_and_linux_have_a_mechanism() {
    // Any other host (Windows) has none, and is refused like a missing bwrap.
    assert_eq!(
        Mechanism::of_host().is_some(),
        cfg!(any(target_os = "macos", target_os = "linux"))
    );
}

// ── KT-2295: the container and VM runtimes ─────────────────────────────────

/// A home shaped like a developer's Mac: a docker config with three contexts
/// (a Unix socket, a TCP daemon, a broken file) and a socket reached through a
/// symlink.
#[cfg(unix)] // creates symlinks through std::os::unix
fn runtime_host() -> (tempfile::TempDir, RuntimeHost) {
    let base = tempfile::tempdir().unwrap();
    let home = real_path(base.path()).join("home");
    let config = home.join(".docker");
    for (name, meta) in [
        (
            "colima",
            r#"{"Name":"colima","Endpoints":{"docker":{"Host":"unix:///ctx/colima/docker.sock"}}}"#,
        ),
        (
            "remote",
            r#"{"Name":"remote","Endpoints":{"docker":{"Host":"tcp://10.0.0.2:2376"}}}"#,
        ),
        ("broken", "{not json"),
    ] {
        let dir = config.join("contexts/meta").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("meta.json"), meta).unwrap();
    }
    std::fs::create_dir_all(home.join("sockets")).unwrap();
    std::fs::write(home.join("sockets/real.sock"), "").unwrap();
    std::os::unix::fs::symlink(home.join("sockets/real.sock"), home.join("linked.sock")).unwrap();
    let host = RuntimeHost {
        docker_host: Some(format!("unix://{}", home.join("linked.sock").display()).into()),
        container_host: Some("tcp://127.0.0.1:8888".into()),
        docker_config: Some(config),
        tmp_dir: Some(PathBuf::from("/tmpdir")),
        xdg_runtime_dir: Some(PathBuf::from("/run/user/1000")),
        xdg_data_home: None,
        home: Some(home),
        ..Default::default()
    };
    (base, host)
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn the_runtime_channels_hold_every_runtime_socket_and_vm_key_as_given_and_resolved() {
    let (_base, host) = runtime_host();
    let home = host.home.clone().unwrap();
    let channels = runtime_channels_of(&host);
    let has_file = |path: &Path| channels.files.contains(&path.to_path_buf());
    let has_dir = |path: &Path| channels.dirs.contains(&path.to_path_buf());

    // DOCKER_HOST as given and as resolved; a TCP endpoint names no path.
    assert!(has_file(&home.join("linked.sock")), "{channels:?}");
    assert!(has_file(&home.join("sockets/real.sock")), "{channels:?}");
    // The docker contexts: the Unix one only.
    assert!(
        has_file(Path::new("/ctx/colima/docker.sock")),
        "{channels:?}"
    );
    assert!(!format!("{channels:?}").contains("10.0.0.2"));
    assert!(!format!("{channels:?}").contains("8888"));
    // The system daemons, at their fixed paths.
    assert!(has_file(Path::new("/var/run/docker.sock")));
    assert!(has_dir(Path::new("/run/containerd")));
    assert!(has_dir(Path::new("/run/podman")));
    // The runtimes of the home, and the VMs' ssh keys.
    for dir in [
        ".orbstack/run",
        ".orbstack/ssh",
        ".docker/run",
        ".colima",
        ".lima",
        ".rd",
        ".local/share/containers/podman/machine",
    ] {
        assert!(has_dir(&home.join(dir)), "{dir}: {channels:?}");
    }
    assert!(has_file(&home.join(".ssh/podman-machine-default")));
    // The podman machine sockets of the temp dir, rootless Docker and Podman.
    assert!(has_dir(Path::new("/tmpdir/podman")));
    assert!(has_file(Path::new("/run/user/1000/docker.sock")));
    assert!(has_dir(Path::new("/run/user/1000/podman")));

    // No home, no variables: the fixed paths alone.
    let bare = runtime_channels_of(&RuntimeHost::default());
    assert!(bare.files.contains(&PathBuf::from("/var/run/docker.sock")));
    let system = |path: &PathBuf| {
        SYSTEM_RUNTIME_DIRS
            .iter()
            .any(|dir| path == Path::new(dir) || *path == real_path(Path::new(dir)))
    };
    assert!(bare.dirs.iter().all(system), "{bare:?}");
}

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn the_seatbelt_rules_deny_the_connect_the_file_and_a_rename_above_each_channel() {
    let runtimes = RuntimeChannels {
        files: vec![PathBuf::from("/h/.orb/run/docker.sock")],
        dirs: vec![PathBuf::from("/h/.lima")],
        ..Default::default()
    };
    let rules = seatbelt_runtime_rules(&runtimes).unwrap();
    assert_eq!(
        rules,
        "(deny network-outbound\n  \
         (remote unix-socket (path-literal \"/h/.orb/run/docker.sock\"))\n  \
         (remote unix-socket (subpath \"/h/.lima\"))\n)\n\
         (deny file-read* file-write*\n  (literal \"/h/.orb/run/docker.sock\")\n  \
         (subpath \"/h/.lima\")\n)\n\
         (deny file-write-unlink file-clone\n  (literal \"/h\")\n  (literal \"/h/.orb\")\n  \
         (literal \"/h/.orb/run\")\n)\n"
    );
    assert_eq!(
        seatbelt_runtime_rules(&RuntimeChannels::default()).unwrap(),
        ""
    );

    // After the data directory's deny: the last matching rule wins.
    let profile = seatbelt_profile_closing(&[PathBuf::from("/data")], &runtimes).unwrap();
    assert!(profile.starts_with(&seatbelt_profile(&[PathBuf::from("/data")]).unwrap()));
    assert!(profile.ends_with(&rules));
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn bubblewrap_masks_each_existing_socket_and_runtime_dir_resolved() {
    let base = tempfile::tempdir().unwrap();
    let root = real_path(base.path());
    let socket = root.join("docker.sock");
    std::fs::write(&socket, "").unwrap();
    let link = root.join("linked.sock");
    std::os::unix::fs::symlink(&socket, &link).unwrap();
    let lima = root.join("lima");
    std::fs::create_dir_all(lima.join("default/sock")).unwrap();
    let runtimes = RuntimeChannels {
        files: vec![
            link,
            lima.join("default/sock/docker.sock"),
            root.join("missing.sock"),
        ],
        dirs: vec![lima.clone(), root.join("missing-dir")],
        ..Default::default()
    };
    let socket_text = socket.to_string_lossy().into_owned();
    let lima_text = lima.to_string_lossy().into_owned();
    assert_eq!(
        bubblewrap_runtime_args(&runtimes).unwrap(),
        [
            "--tmpfs",
            lima_text.as_str(),
            "--ro-bind",
            "/dev/null",
            socket_text.as_str(),
        ]
    );

    // After the data directory's tmpfs, before the namespace flags.
    let data = tempfile::tempdir().unwrap();
    let args = bubblewrap_args_closing(&[data.path().to_path_buf()], &runtimes).unwrap();
    let at = |needle: &str| args.iter().position(|a| a == needle).unwrap();
    let data_text = real_path(data.path()).to_string_lossy().into_owned();
    assert!(at(&data_text) < at(&lima_text));
    assert!(at(&socket_text) < at("--share-net"));
    assert_eq!(args.last().map(String::as_str), Some("--"));
    let plain = bubblewrap_args(&[data.path().to_path_buf()]).unwrap();
    assert!(!plain.contains(&socket_text) && !plain.contains(&lima_text));
}

/// An agent launch keeps the runtimes (out of this rule's scope): its wrap is
/// byte for byte what it was. What a level grants closes them.
#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
#[serial]
fn an_agent_launch_keeps_its_wrap_and_what_a_level_grants_closes_the_runtimes() {
    set_test_unavailable(None);
    set_protect_vault(true);
    let args = ["pr".to_string()];
    for mechanism in [Mechanism::Seatbelt, Mechanism::Bubblewrap] {
        let agent = LevelConfinement::with(mechanism, vec![PathBuf::from("/d")]);
        let (_, wrapped) = agent.wrap("gh", &args).unwrap();
        let unchanged = match mechanism {
            Mechanism::Seatbelt => vec![
                "-p".to_string(),
                seatbelt_profile(&[PathBuf::from("/d")]).unwrap(),
            ],
            Mechanism::Bubblewrap => bubblewrap_args(&[PathBuf::from("/d")]).unwrap(),
        };
        assert_eq!(wrapped[..unchanged.len()], unchanged[..]);
        assert_eq!(&wrapped[unchanged.len()..], ["gh", "pr"]);
    }

    let agent = confinement().expect("a sandbox in tests");
    assert!(agent.runtimes().is_empty());
    assert!(agent
        .hiding_also(vec![PathBuf::from("/x")])
        .runtimes()
        .is_empty());
    let level = level_confinement().expect("a sandbox in tests");
    assert_eq!(level.runtimes(), &runtime_channels());
    assert!(level
        .runtimes()
        .files
        .contains(&PathBuf::from("/var/run/docker.sock")));
    assert_eq!(level.protected(), agent.protected());
    let (_, wrapped) = LevelConfinement::with(Mechanism::Seatbelt, vec![])
        .closing_runtimes(runtime_channels())
        .wrap("gh", &args)
        .unwrap();
    assert!(wrapped[1].contains("(remote unix-socket (path-literal \"/var/run/docker.sock\"))"));
}

/// KT-2295 review — `unix:` in any case, Podman's `unix:/path`, normalized;
/// never a relative path, a NUL, `/`, or an existing directory. A line break is
/// kept (KT-2273): the writers refuse or mask it, never leave the socket open.
#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn a_unix_endpoint_names_an_absolute_socket_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let dir = real_path(dir.path());
    let socket = |value: &str| unix_socket_of(value);
    let some = |path: &str| Some(PathBuf::from(path));
    assert_eq!(
        socket("unix:///var/run/docker.sock"),
        some("/var/run/docker.sock")
    );
    assert_eq!(socket(" UNIX:///x/d.sock "), some("/x/d.sock"));
    assert_eq!(
        socket("unix:/run/user/1000/podman/podman.sock"),
        some("/run/user/1000/podman/podman.sock")
    );
    assert_eq!(socket("Unix:/a/missing/../b.sock"), some("/a/b.sock"));
    assert_eq!(socket("unix:///a\nb.sock"), some("/a\nb.sock"));
    for refused in [
        "unix://rel/docker.sock",
        "unix:rel.sock",
        "unix://",
        "unix:///",
        "unix:///../..",
        "unix:///a\0b.sock",
        "tcp://localhost:2375",
        "ssh://core@127.0.0.1:22/run/podman.sock",
        "npipe:////./pipe/docker_engine",
        "uni",
    ] {
        assert_eq!(socket(refused), None, "{refused:?}");
    }
    // A planted endpoint naming a folder (the home) closes nothing.
    assert_eq!(socket(&format!("unix://{}", dir.display())), None);
    assert_eq!(
        socket(&format!("unix://{}/d.sock", dir.display())),
        Some(dir.join("d.sock"))
    );
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_path_with_dot_dot_under_a_missing_folder_is_closed_normalized() {
    let base = tempfile::tempdir().unwrap();
    let root = real_path(base.path());
    let given = root.join("missing").join("..").join("d.sock");
    let all = protected_from(vec![given.clone()]);
    assert!(all.contains(&given), "{all:?}");
    assert!(all.contains(&root.join("d.sock")), "{all:?}");
}

/// A home with every runtime the review listed, defaults and the places the
/// environment moves them to, both kept.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn the_runtime_channels_keep_defaults_and_overrides_and_every_listed_runtime() {
    let base = tempfile::tempdir().unwrap();
    let root = real_path(base.path());
    let home = root.join("home");
    let write = |path: &Path, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    let context = |config: &Path, name: &str, socket: &str| {
        write(
            &config.join("contexts/meta").join(name).join("meta.json"),
            &format!(r#"{{"Endpoints":{{"docker":{{"Host":"unix://{socket}"}}}}}}"#),
        );
    };
    context(&home.join(".docker"), "a", "/ctx/default.sock");
    context(&root.join("moved-docker"), "b", "/ctx/moved.sock");
    // A link in a socket folder to a socket elsewhere, to a future one, to a folder.
    write(&root.join("elsewhere/real.sock"), "");
    std::fs::create_dir_all(home.join(".docker/run")).unwrap();
    std::fs::create_dir_all(home.join(".orbstack/run")).unwrap();
    std::fs::create_dir_all(home.join(".rd")).unwrap();
    std::fs::create_dir_all(root.join("bindir")).unwrap();
    std::fs::create_dir_all(root.join("kube")).unwrap();
    std::os::unix::fs::symlink(
        root.join("elsewhere/real.sock"),
        home.join(".docker/run/docker.sock"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        root.join("future.sock"),
        home.join(".orbstack/run/docker.sock"),
    )
    .unwrap();
    std::os::unix::fs::symlink(root.join("bindir"), home.join(".rd/bin")).unwrap();
    // Podman: a named machine's key, and its connections.
    write(
        &home.join(".config/containers/podman/machine/applehv/dev.json"),
        &format!(
            r#"{{"SSH":{{"IdentityPath":"{}"}}}}"#,
            root.join("keys/dev").display()
        ),
    );
    write(
        &home.join(".config/containers/podman-connections.json"),
        &format!(
            r#"{{"Connection":{{"Connections":{{"dev":{{"URI":"ssh://core@127.0.0.1:5000/run/podman.sock","Identity":"{}"}},"local":{{"URI":"unix:/p/podman.sock"}}}}}}}}"#,
            root.join("keys/conn").display()
        ),
    );
    let host = RuntimeHost {
        docker_host: Some(format!("unix://{}", home.display()).into()),
        docker_config: Some(root.join("moved-docker")),
        xdg_config_home: Some(root.join("xdg-config")),
        xdg_data_home: Some(root.join("xdg-data")),
        colima_home: Some(root.join("colima-home")),
        lima_home: Some(home.clone()),
        kubeconfig: vec![
            root.join("kube/a.yaml"),
            PathBuf::from("/"),
            root.join("kube"),
        ],
        user: Some("alice".into()),
        user_run_dir: Some(PathBuf::from("/run/user/501")),
        home: Some(home.clone()),
        ..Default::default()
    };
    let channels = runtime_channels_of(&host);
    let has_file = |path: &Path| channels.files.contains(&path.to_path_buf());
    let has_dir = |path: &Path| channels.dirs.contains(&path.to_path_buf());

    // A planted DOCKER_HOST naming the home, and LIMA_HOME on it, close nothing there.
    assert!(!has_file(&home) && !has_dir(&home), "{channels:?}");
    // The docker contexts of ~/.docker and of DOCKER_CONFIG, both read-only.
    for socket in ["/ctx/default.sock", "/ctx/moved.sock"] {
        assert!(has_file(Path::new(socket)), "{socket}: {channels:?}");
    }
    for contexts in [
        home.join(".docker/contexts"),
        root.join("moved-docker/contexts"),
    ] {
        assert!(channels.read_only.contains(&contexts), "{channels:?}");
    }
    // Podman's configs too: a renamed machine file would free its key.
    for containers in [
        home.join(".config/containers"),
        root.join("xdg-config/containers"),
    ] {
        assert!(channels.read_only.contains(&containers), "{channels:?}");
    }
    // Colima under ~/.config and XDG_CONFIG_HOME, COLIMA_HOME, the data homes.
    for dir in [
        home.join(".config/colima"),
        root.join("xdg-config/colima"),
        root.join("colima-home"),
        home.join(".local/share/containers/podman/machine"),
        root.join("xdg-data/containers/podman/machine"),
        home.join("Library/Group Containers/group.com.docker"),
        home.join("Library/Group Containers/HUAQ24HBR6.dev.orbstack"),
        home.join(".kube"),
        home.join(".minikube"),
        PathBuf::from("/tmp/podman"),
        PathBuf::from("/Applications/Finch/lima/data"),
        PathBuf::from("/var/snap/microk8s/current/credentials"),
        PathBuf::from("/run/docker"),
        PathBuf::from("/tmp/.vbox-alice-ipc"),
        PathBuf::from("/tmp/.vbox-home-ipc"),
        PathBuf::from("/run/user/501/containerd-rootless"),
        PathBuf::from("/run/user/501/libvirt"),
    ] {
        assert!(has_dir(&dir), "{}: {channels:?}", dir.display());
    }
    for file in [
        root.join("kube/a.yaml"),
        root.join("elsewhere/real.sock"),
        root.join("future.sock"),
        root.join("keys/dev"),
        home.join(".ssh/dev"),
        root.join("keys/conn"),
        PathBuf::from("/p/podman.sock"),
        PathBuf::from("/run/user/501/docker.sock"),
        PathBuf::from("/var/run/multipass_socket"),
        PathBuf::from("/var/snap/multipass/common/multipass_socket"),
        PathBuf::from("/var/snap/lxd/common/lxd/unix.socket"),
        PathBuf::from("/var/lib/lxd/unix.socket"),
        PathBuf::from("/var/lib/incus/unix.socket"),
        PathBuf::from("/var/run/libvirt/libvirt-sock"),
    ] {
        assert!(has_file(&file), "{}: {channels:?}", file.display());
    }
    // A link to a folder is not a socket, nor a KUBECONFIG folder a file; `/`
    // is never listed.
    assert!(!has_file(&root.join("bindir")), "{channels:?}");
    assert!(!has_file(&root.join("kube")), "{channels:?}");
    assert!(
        !channels.all().contains(&PathBuf::from("/")),
        "{channels:?}"
    );
}

/// A docker config or podman machine folder that a command may have filled to
/// hang, exhaust or blind the scan closes whole instead.
#[cfg(unix)] // FIFOs and symlinks
#[test]
fn a_runtime_config_that_is_not_a_small_plain_file_closes_its_whole_folder() {
    let make_fifo = |path: &Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success());
    };
    let channels_of = |home: &Path| {
        runtime_channels_of(&RuntimeHost {
            home: Some(home.to_path_buf()),
            ..Default::default()
        })
    };
    let meta = |home: &Path, name: &str| {
        home.join(".docker/contexts/meta")
            .join(name)
            .join("meta.json")
    };
    let fresh = || {
        let base = tempfile::tempdir().unwrap();
        let home = real_path(base.path()).join("home");
        std::fs::create_dir_all(home.join(".docker/contexts/meta")).unwrap();
        (base, home)
    };
    // A folder this process cannot list (unless it runs as root, which lists
    // anything: the case is then skipped).
    let unreadable = |dir: &Path| {
        std::fs::create_dir_all(dir.join("ctx")).unwrap();
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        std::fs::read_dir(dir).is_err()
    };
    let file_instead = |dir: &Path| {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
        std::fs::write(dir, "").unwrap();
        true
    };
    // `chmod -R u+rwx` without a child process: walks directories, never through a link.
    fn readable_again(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => readable_again(&entry.path()),
                Ok(kind) if kind.is_file() => {
                    let _ = std::fs::set_permissions(
                        entry.path(),
                        std::fs::Permissions::from_mode(0o700),
                    );
                }
                _ => {}
            }
        }
    }
    type Plant<'a> = Box<dyn Fn(&Path) + 'a>;
    let cases: Vec<(&str, Plant<'_>)> = vec![
        ("fifo", Box::new(|home: &Path| make_fifo(&meta(home, "x")))),
        (
            "link",
            Box::new(|home: &Path| {
                std::fs::create_dir_all(meta(home, "x").parent().unwrap()).unwrap();
                std::os::unix::fs::symlink("/dev/zero", meta(home, "x")).unwrap();
            }),
        ),
        (
            "link to a plain file",
            Box::new(|home: &Path| {
                let elsewhere = home.join("elsewhere.json");
                std::fs::write(
                    &elsewhere,
                    r#"{"Endpoints":{"docker":{"Host":"tcp://h:1"}}}"#,
                )
                .unwrap();
                std::fs::create_dir_all(meta(home, "x").parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(&elsewhere, meta(home, "x")).unwrap();
            }),
        ),
        (
            "oversize",
            Box::new(|home: &Path| {
                std::fs::create_dir_all(meta(home, "x").parent().unwrap()).unwrap();
                std::fs::write(meta(home, "x"), vec![b' '; 64 * 1024 + 1]).unwrap();
            }),
        ),
        (
            "overflow",
            Box::new(|home: &Path| {
                for at in 0..=RUNTIME_SCAN_ENTRIES_MAX {
                    std::fs::create_dir(home.join(".docker/contexts/meta").join(at.to_string()))
                        .unwrap();
                }
            }),
        ),
    ];
    for (name, plant) in cases {
        let (_base, home) = fresh();
        plant(&home);
        let channels = channels_of(&home);
        assert!(
            channels.dirs.contains(&home.join(".docker")),
            "{name}: {channels:?}"
        );
    }
    type Blind<'a> = Box<dyn Fn(&Path) -> bool + 'a>;
    let contexts = |home: &Path| home.join(".docker/contexts/meta");
    let machines = |home: &Path| home.join(".config/containers/podman/machine");
    let connections = |home: &Path| home.join(".config/containers/podman-connections.json");
    let write_connections = |home: &Path, text: String| {
        std::fs::create_dir_all(connections(home).parent().unwrap()).unwrap();
        std::fs::write(connections(home), text).unwrap();
        true
    };
    let docker_closed =
        |home: &Path, channels: &RuntimeChannels| channels.dirs.contains(&home.join(".docker"));
    let podman_closed = |home: &Path, channels: &RuntimeChannels| {
        channels.dirs.contains(&home.join(".config/containers"))
            && channels.dirs.contains(&home.join(".ssh"))
    };
    let blinds: Vec<(&str, Blind<'_>, bool)> = vec![
        (
            "contexts unreadable",
            Box::new(|home: &Path| unreadable(&contexts(home))),
            true,
        ),
        (
            "contexts a file",
            Box::new(|home: &Path| file_instead(&contexts(home))),
            true,
        ),
        (
            "machines unreadable",
            Box::new(|home: &Path| unreadable(&machines(home))),
            false,
        ),
        (
            "machines a file",
            Box::new(|home: &Path| file_instead(&machines(home))),
            false,
        ),
        (
            "connections past the cap",
            Box::new(|home: &Path| {
                let all: Vec<String> = (0..=RUNTIME_SCAN_ENTRIES_MAX)
                    .map(|at| format!("\"{at:04}\":{{}}"))
                    .collect();
                let text = format!(
                    r#"{{"Connection":{{"Connections":{{{}}}}}}}"#,
                    all.join(",")
                );
                write_connections(home, text)
            }),
            false,
        ),
        (
            "connections unparsable",
            Box::new(|home: &Path| write_connections(home, "{\"Connection\":".to_string())),
            false,
        ),
    ];
    for (name, blind, docker) in blinds {
        let (_base, home) = fresh();
        if !blind(&home) {
            readable_again(&home);
            eprintln!("skipped {name}: this process reads any folder");
            continue;
        }
        let channels = channels_of(&home);
        readable_again(&home);
        let closed = if docker {
            docker_closed(&home, &channels)
        } else {
            podman_closed(&home, &channels)
        };
        assert!(closed, "{name}: {channels:?}");
    }
    // An empty connections file, or one at the cap, hides nothing.
    for text in [
        String::new(),
        format!(
            r#"{{"Connection":{{"Connections":{{{}}}}}}}"#,
            (0..RUNTIME_SCAN_ENTRIES_MAX)
                .map(|at| format!("\"{at:04}\":{{}}"))
                .collect::<Vec<_>>()
                .join(",")
        ),
    ] {
        let (_base, home) = fresh();
        write_connections(&home, text);
        let channels = channels_of(&home);
        assert!(!podman_closed(&home, &channels), "{channels:?}");
    }
    // A stray file, or a context without meta.json, is not a context: nothing closes.
    let (_base, home) = fresh();
    std::fs::write(home.join(".docker/contexts/meta/.DS_Store"), "").unwrap();
    std::fs::create_dir_all(home.join(".docker/contexts/meta/empty")).unwrap();
    let ok = meta(&home, "ok");
    std::fs::create_dir_all(ok.parent().unwrap()).unwrap();
    std::fs::write(&ok, r#"{"Endpoints":{"docker":{"Host":"tcp://h:2375"}}}"#).unwrap();
    assert!(!channels_of(&home).dirs.contains(&home.join(".docker")));

    // KT-2273 — a machine named with a line break names its key as it is: the
    // Seatbelt writer refuses the launch rather than leave the key open.
    let (_base, home) = fresh();
    let odd = home.join(".config/containers/podman/machine/qemu/a\nb.json");
    std::fs::create_dir_all(odd.parent().unwrap()).unwrap();
    std::fs::write(&odd, "{}").unwrap();
    let channels = channels_of(&home);
    let key = home.join(".ssh/a\nb");
    assert!(channels.files.contains(&key), "{channels:?}");
    assert!(seatbelt_runtime_rules(&channels).is_err());
    assert!(!channels.dirs.contains(&home.join(".ssh")), "{channels:?}");

    // Podman's machine configs: the same, with its keys' folder closed too.
    let (_base, home) = fresh();
    make_fifo(&home.join(".config/containers/podman/machine/applehv/evil.json"));
    let channels = channels_of(&home);
    assert!(
        channels.dirs.contains(&home.join(".config/containers")),
        "{channels:?}"
    );
    assert!(channels.dirs.contains(&home.join(".ssh")), "{channels:?}");
}

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn the_docker_contexts_are_read_only_to_what_a_level_grants() {
    let runtimes = RuntimeChannels {
        read_only: vec![PathBuf::from("/h/.docker/contexts")],
        ..Default::default()
    };
    // No socket listed: no empty network deny, which would close everything.
    assert_eq!(
        seatbelt_runtime_rules(&runtimes).unwrap(),
        "(deny file-write*\n  (subpath \"/h/.docker/contexts\")\n)\n\
         (deny file-write-unlink file-clone\n  (literal \"/h\")\n  (literal \"/h/.docker\")\n)\n"
    );
    let base = tempfile::tempdir().unwrap();
    let contexts = real_path(base.path()).join("contexts");
    let docker = real_path(base.path()).join("docker");
    std::fs::create_dir_all(&contexts).unwrap();
    std::fs::create_dir_all(&docker).unwrap();
    let args = bubblewrap_runtime_args(&RuntimeChannels {
        dirs: vec![docker.clone()],
        read_only: vec![contexts.clone(), real_path(base.path()).join("missing")],
        ..Default::default()
    })
    .unwrap();
    let (contexts, docker) = (contexts.to_string_lossy(), docker.to_string_lossy());
    assert_eq!(
        args,
        ["--ro-bind", &*contexts, &*contexts, "--tmpfs", &*docker],
        "bound read-only first, so a mask over its folder stays on top"
    );
}

/// The real sandbox of this host: a socket of the runtime list cannot be
/// connected to, by its path, through a link or a hard link, nor reached by
/// renaming a directory above it, and a VM key cannot be read; the same socket
/// answers outside the sandbox, and an unrelated one inside it.
#[cfg(unix)] // Unix sockets
#[tokio::test]
#[serial]
async fn a_level_approved_line_cannot_connect_to_a_runtime_socket() {
    use std::os::unix::net::UnixListener;
    let base = tempfile::tempdir().unwrap();
    let root = real_path(base.path());
    let run = root.join("orb").join("run");
    std::fs::create_dir_all(&run).unwrap();
    let listener = UnixListener::bind(run.join("d.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
        }
    });
    std::fs::create_dir_all(root.join("free")).unwrap();
    let free = UnixListener::bind(root.join("free/f.sock")).unwrap();
    std::thread::spawn(move || {
        for stream in free.incoming() {
            drop(stream);
        }
    });
    let link = root.join("l.sock");
    std::os::unix::fs::symlink(run.join("d.sock"), &link).unwrap();
    let (key_alone, key_in_dir) = (root.join("keys/vm-key"), root.join("orb/ssh/vm-key"));
    for key in [&key_alone, &key_in_dir] {
        std::fs::create_dir_all(key.parent().unwrap()).unwrap();
        std::fs::write(key, "VM-KEY").unwrap();
    }
    let connect = "import socket, sys; socket.socket(socket.AF_UNIX).connect(sys.argv[1])";
    let target = |path: &Path| path.to_string_lossy().into_owned();
    let (sock, linked) = (target(&run.join("d.sock")), target(&link));
    if !succeeds(None, "python3", &["-I", "-c", connect, &sock]).await {
        return skip_without_real_sandbox("no python3 to connect with");
    }
    assert!(succeeds(None, "python3", &["-I", "-c", connect, &linked]).await);
    let Some(vault) = real_confinement(Vec::new()) else {
        return;
    };
    assert!(
        succeeds(Some(&vault), "python3", &["-I", "-c", connect, &sock]).await,
        "control: an agent launch's sandbox leaves the socket open"
    );
    let hard_connect = "import os, socket, sys; os.link(sys.argv[1], sys.argv[2]); \
                        socket.socket(socket.AF_UNIX).connect(sys.argv[2])";
    let hard_read = "import os, sys; os.link(sys.argv[1], sys.argv[2]); open(sys.argv[2]).read()";
    let (hard_sock, hard_key) = (root.join("hard.sock"), root.join("hard.key"));
    for (runtimes, key, above) in [
        (
            RuntimeChannels {
                files: protected_from(vec![link.clone(), key_alone.clone()]),
                ..Default::default()
            },
            &key_alone,
            root.join("keys"),
        ),
        (
            RuntimeChannels {
                dirs: protected_from(vec![root.join("orb")]),
                ..Default::default()
            },
            &key_in_dir,
            root.clone(),
        ),
    ] {
        let level = vault.clone().closing_runtimes(runtimes.clone());
        // Controls: the profile runs, an unrelated socket answers, and a file
        // is created in a folder above the closed ones.
        let free = target(&root.join("free/f.sock"));
        assert!(
            succeeds(Some(&level), "python3", &["-I", "-c", connect, &free]).await,
            "control: an unrelated socket answers ({runtimes:?})"
        );
        let create = format!("echo x > '{0}/created' && rm '{0}/created'", root.display());
        assert!(
            succeeds(Some(&level), "bash", &["-c", &create]).await,
            "{create}"
        );
        for path in [&sock, &linked] {
            assert!(
                !succeeds(Some(&level), "python3", &["-I", "-c", connect, path]).await,
                "{path} answered inside the sandbox ({runtimes:?})"
            );
        }
        assert!(
            !succeeds(Some(&level), "cat", &[&target(key)]).await,
            "the VM key was read"
        );
        let linked_sock = succeeds(
            Some(&level),
            "python3",
            &["-I", "-c", hard_connect, &sock, &target(&hard_sock)],
        )
        .await;
        let linked_key = succeeds(
            Some(&level),
            "python3",
            &["-I", "-c", hard_read, &target(key), &target(&hard_key)],
        )
        .await;
        let _ = std::fs::remove_file(&hard_sock);
        let _ = std::fs::remove_file(&hard_key);
        assert!(
            !linked_sock,
            "a hard link reached the socket ({runtimes:?})"
        );
        assert!(!linked_key, "a hard link read the VM key ({runtimes:?})");
        // Seatbelt matches paths, so a renamed parent would escape it; a bwrap
        // mount moves with its parent instead.
        if level.mechanism() == Mechanism::Seatbelt {
            let moved = root.join("moved");
            let rename = format!("mv '{}' '{}'", root.join("orb").display(), moved.display());
            assert!(!succeeds(Some(&level), "bash", &["-c", &rename]).await);
            assert!(!moved.exists(), "a parent of the socket was renamed away");
            let other = root.join("other");
            std::fs::create_dir_all(&other).unwrap();
            let swap = "import ctypes, sys; libc = ctypes.CDLL(None, use_errno=True); \
                        sys.exit(libc.renamex_np(*[a.encode() for a in sys.argv[1:]], 2) != 0)";
            let orb = target(&root.join("orb"));
            assert!(
                !succeeds(
                    Some(&level),
                    "python3",
                    &["-I", "-c", swap, &orb, &target(&other)]
                )
                .await,
                "RENAME_SWAP moved a parent of the socket"
            );
            // An APFS clone copies a folder whole: neither the key nor a
            // folder above it is cloned out; a socket is never cloned at all.
            let clone_out = real_path(&std::env::temp_dir())
                .join(format!("kt2311-clone-{}", std::process::id()));
            std::fs::write(root.join("plain"), "x").unwrap();
            assert!(
                succeeds(
                    Some(&level),
                    "python3",
                    &[
                        "-I",
                        "-c",
                        CLONE,
                        &target(&root.join("plain")),
                        &target(&clone_out)
                    ],
                )
                .await,
                "control: a plain file is cloned"
            );
            std::fs::remove_file(&clone_out).unwrap();
            for source in [target(key), target(&above), sock.clone()] {
                let cloned = succeeds(
                    Some(&level),
                    "python3",
                    &["-I", "-c", CLONE, &source, &target(&clone_out)],
                )
                .await;
                let _ = std::fs::remove_dir_all(&clone_out);
                let _ = std::fs::remove_file(&clone_out);
                assert!(!cloned, "{source} was cloned out ({runtimes:?})");
            }
            // Only the unlink is denied: a command still sets up its home.
            let setup = format!(
                "cd '{}' && chmod 700 . && touch . && mkdir -p new/sub && echo x > f && rm f",
                root.display()
            );
            assert!(
                succeeds(Some(&level), "bash", &["-c", &setup]).await,
                "{setup}"
            );
        }
    }
}

/// KT-2295 review — a benign command runs under the real `level_confinement()`
/// of this host, with its whole runtime list, and writes in `TMPDIR`.
#[cfg(unix)] // applies the level sandbox: sandbox-exec or bwrap
#[tokio::test]
#[serial]
async fn a_benign_command_runs_under_this_host_s_level_sandbox() {
    if let Err(reason) = Mechanism::usable_on_host() {
        return skip_without_real_sandbox(&format!("no sandbox can be applied here ({reason})"));
    }
    set_test_unavailable(None);
    set_protect_vault(true);
    let level = level_confinement().expect("a sandbox on this host");
    assert!(!level.runtimes().is_empty());
    let script = "f=$(mktemp) && echo ok > \"$f\" && grep -q ok \"$f\" && rm \"$f\" \
                  && d=\"${TMPDIR:-/tmp}/kt2295-smoke-$$\" && mkdir -p \"$d/sub\" && rm -r \"$d\" \
                  && ls / > /dev/null";
    assert!(succeeds(Some(&level), "bash", &["-c", script]).await);
}

/// Answers each connection on `path` the way a Docker daemon answers `/_ping`.
#[cfg(unix)] // a unix socket server
fn serve_ping(path: &Path) {
    use std::io::{Read, Write};
    let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let (mut request, mut chunk) = (Vec::new(), [0u8; 512]);
            while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(read) if read > 0 => request.extend_from_slice(&chunk[..read]),
                    _ => break,
                }
            }
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK");
        }
    });
}

/// Whether `GET /_ping` through the Unix socket `socket` answers `OK`.
#[cfg(unix)] // unix sockets
async fn pings(confinement: Option<&LevelConfinement>, socket: &Path) -> bool {
    let socket = socket.to_string_lossy();
    let args = [
        "-sS",
        "--fail",
        "--noproxy",
        "*",
        "--max-time",
        "10",
        "--unix-socket",
        &socket,
        "http://localhost/_ping",
    ];
    let (ok, body) = run(confinement, "curl", &args).await;
    ok && body.trim() == "OK"
}

/// KT-2295 — the ticket's channel: `curl --unix-socket` pings a Docker daemon
/// outside, never under this host's `level_confinement()`, where an unrelated
/// socket still answers. A stand-in daemon named by `DOCKER_HOST` everywhere,
/// and the host's live `/var/run/docker.sock` when it answers (GitHub's runners).
/// In a process of its own whose live `DOCKER_HOST` names the stand-in: the
/// host's own value would shadow a withheld one.
#[cfg(unix)] // unix sockets under sandbox-exec or bwrap
#[test]
fn a_level_approved_line_cannot_ping_the_docker_daemon() {
    let base = tempfile::tempdir().unwrap();
    let host = format!(
        "unix://{}",
        real_path(base.path()).join("docker.sock").display()
    );
    crate::core::test_mode::in_own_process_with(
        module_path!(),
        "a_level_approved_line_cannot_ping_the_docker_daemon",
        &[("DOCKER_HOST", std::ffi::OsStr::new(&host))],
        || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the test's runtime")
                .block_on(no_level_line_pings_the_docker_daemon())
        },
    );
}

#[cfg(unix)] // unix sockets
async fn no_level_line_pings_the_docker_daemon() {
    if let Err(reason) = Mechanism::usable_on_host() {
        return skip_without_real_sandbox(&format!("no sandbox can be applied here ({reason})"));
    }
    if !succeeds(None, "curl", &["--version"]).await {
        return skip_without_real_sandbox("no curl to ping the daemon with");
    }
    set_test_unavailable(None);
    set_protect_vault(true);
    let host = crate::core::child_env::var("DOCKER_HOST").expect("the stand-in's DOCKER_HOST");
    let stand_in = PathBuf::from(host.strip_prefix("unix://").expect("a unix socket"));
    let free = stand_in.with_file_name("free.sock");
    serve_ping(&free);
    serve_ping(&stand_in);
    let level = level_confinement().expect("a sandbox on this host");
    let mut daemons = vec![stand_in];
    let live = PathBuf::from("/var/run/docker.sock");
    if pings(None, &live).await {
        daemons.push(live);
    }
    for socket in daemons {
        assert!(
            level.runtimes().files.contains(&socket),
            "the level does not close {}: {:?}",
            socket.display(),
            level.runtimes()
        );
        assert!(
            pings(None, &socket).await,
            "control: {} answers outside the sandbox",
            socket.display()
        );
        assert!(
            pings(Some(&level), &free).await,
            "control: an unrelated socket answers inside the sandbox"
        );
        assert!(
            !pings(Some(&level), &socket).await,
            "{} answered inside the sandbox",
            socket.display()
        );
    }
}

/// The real sandbox: the docker contexts are read, never written.
#[cfg(unix)] // applies the level sandbox: sandbox-exec or bwrap
#[tokio::test]
#[serial]
async fn a_level_approved_line_reads_the_docker_contexts_but_cannot_write_them() {
    let base = tempfile::tempdir().unwrap();
    let contexts = real_path(base.path()).join("contexts");
    std::fs::create_dir_all(contexts.join("meta/a")).unwrap();
    std::fs::write(contexts.join("meta/a/meta.json"), "{}").unwrap();
    let Some(vault) = real_confinement(Vec::new()) else {
        return;
    };
    let level = vault.closing_runtimes(RuntimeChannels {
        read_only: protected_from(vec![contexts.clone()]),
        ..Default::default()
    });
    let meta = contexts
        .join("meta/a/meta.json")
        .to_string_lossy()
        .into_owned();
    assert!(
        succeeds(Some(&level), "cat", &[&meta]).await,
        "control: read"
    );
    let plant = format!("mkdir '{}'", contexts.join("meta/planted").display());
    assert!(!succeeds(Some(&level), "bash", &["-c", &plant]).await);
    assert!(!contexts.join("meta/planted").exists());
}

/// KT-2311 — each folder above a hidden one gets an unlink deny, once, as written
/// and as resolved, and `/` never does.
#[cfg(unix)] // a symlinked parent
#[test]
fn the_folders_above_a_hidden_one_get_an_unlink_deny_once_each_and_never_the_root() {
    let hidden = ["/h/a/data", "/h/a/keys", "/h/b/x"].map(PathBuf::from);
    assert_eq!(
        ancestors_of(&hidden),
        ["/h", "/h/a", "/h/b"].map(PathBuf::from).to_vec()
    );
    let rules = seatbelt_hide_rules(&hidden).unwrap();
    assert!(
        rules.ends_with(
            "(deny file-write-unlink file-clone\n  (literal \"/h\")\n  (literal \"/h/a\")\n  (literal \"/h/b\")\n)\n"
        ),
        "{rules}"
    );
    let base = tempfile::tempdir().unwrap();
    let real = real_path(base.path()).join("real");
    std::fs::create_dir_all(real.join("data")).unwrap();
    let link = real_path(base.path()).join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let above = ancestors_of(&[link.join("data")]);
    assert!(above.contains(&link), "as written: {above:?}");
    assert!(above.contains(&real), "as resolved: {above:?}");
    assert!(!above.contains(&PathBuf::from("/")), "{above:?}");
}

/// KT-2311 — the agent launch, Codex and lane profiles all carry the rule.
#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn every_seatbelt_profile_that_hides_a_folder_denies_an_unlink_above_it() {
    let hidden = vec![PathBuf::from("/h/a/data")];
    let above = "(deny file-write-unlink file-clone\n  (literal \"/h\")\n  (literal \"/h/a\")\n)\n";
    let layout = tempfile::tempdir().unwrap();
    let policy = crate::core::task_worker_sandbox::SandboxPolicy {
        write_roots: vec![layout.path().to_path_buf()],
        temp_dir: layout.path().join("tmp"),
        docker_socket: None,
        hidden: hidden.clone(),
        read_only: vec![layout.path().join(".git")],
        read_only_git_under: vec![layout.path().to_path_buf()],
    };
    let lane = crate::core::task_worker_sandbox::confine(
        Mechanism::Seatbelt,
        &policy,
        &probe("true", &[], layout.path()),
    )
    .unwrap();
    for (name, profile) in [
        ("agent launch", seatbelt_profile(&hidden).unwrap()),
        (
            "codex",
            crate::core::vault_guard::codex_seatbelt_profile(
                crate::core::vault_guard::CodexMode::WorkspaceWrite,
                &crate::core::vault_guard::LaunchRoots::default(),
                &hidden,
            )
            .unwrap(),
        ),
        ("lane", lane.args[1].clone()),
    ] {
        assert!(profile.contains(above), "{name}: {profile}");
    }
}

/// KT-2311 — on a real sandbox, renaming a folder above a hidden one is refused
/// (Seatbelt) or leaves it hidden (bubblewrap), while an agent launch still
/// writes beside it, in its project under the same parent, and in TMPDIR.
#[cfg(unix)] // applies the level sandbox: sandbox-exec or bwrap
#[tokio::test]
#[serial]
async fn a_hidden_folder_cannot_be_reached_by_renaming_a_folder_above_it() {
    let base = tempfile::tempdir().unwrap();
    let home = real_path(base.path()).join("home");
    let data = home.join("data").join("kronn");
    let project = home.join("proj");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(data.join("encryption_key"), "SECRET").unwrap();
    let tmp = real_path(&std::env::temp_dir());
    assert!(
        ancestors_of(std::slice::from_ref(&data)).contains(&tmp),
        "TMPDIR shares the hidden folder's parents"
    );
    let Some(vault) = real_confinement(protected_from(vec![data.clone()])) else {
        return;
    };
    let key = data.join("encryption_key");
    assert!(!succeeds(Some(&vault), "cat", &[&key.to_string_lossy()]).await);
    for parent in [home.join("data"), home.clone()] {
        let moved = parent.with_file_name("moved");
        let inside = moved.join(key.strip_prefix(&parent).unwrap());
        let escape = format!(
            "mv '{}' '{}'; cat '{}'",
            parent.display(),
            moved.display(),
            inside.display()
        );
        let read = succeeds(Some(&vault), "bash", &["-c", &escape]).await;
        let renamed = moved.exists();
        if renamed {
            std::fs::rename(&moved, &parent).unwrap();
        }
        assert!(
            !read,
            "the key was read after renaming {}",
            parent.display()
        );
        if vault.mechanism() == Mechanism::Seatbelt {
            assert!(!renamed, "{} was renamed away", parent.display());
        }
    }
    let swap = "import ctypes, sys; libc = ctypes.CDLL(None, use_errno=True); \
                sys.exit(libc.renamex_np(*[a.encode() for a in sys.argv[1:]], 2) != 0)";
    if vault.mechanism() == Mechanism::Seatbelt
        && succeeds(None, "python3", &["-I", "-c", "import ctypes"]).await
    {
        let (data_dir, project_dir) = (
            home.join("data").to_string_lossy().into_owned(),
            project.to_string_lossy().into_owned(),
        );
        // Either order: the deny holds whichever argument the folder is.
        for (first, second) in [(&data_dir, &project_dir), (&project_dir, &data_dir)] {
            let swapped =
                succeeds(Some(&vault), "python3", &["-I", "-c", swap, first, second]).await;
            if swapped {
                assert!(succeeds(None, "python3", &["-I", "-c", swap, first, second]).await);
            }
            assert!(!swapped, "RENAME_SWAP moved a folder above the hidden one");
        }
        // An APFS clone copies a folder whole, the hidden one inside it.
        let clone_out = tmp.join(format!("kt2311-clone-{}", std::process::id()));
        let free = home.join("free");
        std::fs::write(&free, "x").unwrap();
        let (free, out) = (
            free.to_string_lossy().into_owned(),
            clone_out.to_string_lossy().into_owned(),
        );
        assert!(
            succeeds(Some(&vault), "python3", &["-I", "-c", CLONE, &free, &out]).await,
            "control: a plain file is cloned"
        );
        std::fs::remove_file(&clone_out).unwrap();
        for source in [key.clone(), home.join("data"), home.clone()] {
            let source = source.to_string_lossy().into_owned();
            let cloned =
                succeeds(Some(&vault), "python3", &["-I", "-c", CLONE, &source, &out]).await;
            let _ = std::fs::remove_dir_all(&clone_out);
            let _ = std::fs::remove_file(&clone_out);
            assert!(!cloned, "{source} was cloned out");
        }
    }
    // APFS is case-insensitive by default: a folder above is not renamed by
    // another spelling either.
    let upper = home.join("DATA");
    if vault.mechanism() == Mechanism::Seatbelt && upper.exists() {
        let moved = home.join("moved-case");
        let escape = format!("mv '{}' '{}'", upper.display(), moved.display());
        let renamed = succeeds(Some(&vault), "bash", &["-c", &escape]).await;
        if moved.exists() {
            std::fs::rename(&moved, home.join("data")).unwrap();
        }
        assert!(
            !renamed,
            "a case variant renamed a folder above the hidden one"
        );
    }
    // The run artifacts root an agent launch closes (`close_artifacts`): its
    // folders above are not renamed nor cloned either (KT-2311).
    let artifacts = home.join("Library/Caches/com.kronn.kronn/kronn-run-artifacts");
    std::fs::create_dir_all(artifacts.join("other-run")).unwrap();
    std::fs::write(artifacts.join("other-run/report.txt"), "SECRET").unwrap();
    let roots = crate::core::vault_guard::LaunchRoots {
        artifacts: Some(crate::core::artifacts_reach::ArtifactsReach::new(
            artifacts.clone(),
            &[],
        )),
        ..Default::default()
    };
    let agent = |line: String| {
        let (launcher, args, _) = crate::core::vault_guard::wrap_launch(
            Some(&vault),
            crate::core::vault_guard::LaunchSandbox::None,
            &roots,
            "bash".to_string(),
            vec!["-c".to_string(), line],
        )
        .unwrap();
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            succeeds(None, &launcher, &args).await
        }
    };
    let report = artifacts.join("other-run/report.txt");
    assert!(!agent(format!("cat '{}'", report.display())).await);
    assert!(
        agent(format!(
            "echo x > '{0}' && rm '{0}'",
            home.join("Library/Caches/beside").display()
        ))
        .await,
        "control: the agent writes beside the root"
    );
    let cache = artifacts.parent().unwrap().to_path_buf();
    let moved = cache.with_file_name("moved");
    let escape = format!(
        "mv '{}' '{}'; cat '{}'",
        cache.display(),
        moved.display(),
        moved
            .join("kronn-run-artifacts/other-run/report.txt")
            .display()
    );
    let read = agent(escape).await;
    let renamed = moved.exists();
    if renamed {
        std::fs::rename(&moved, &cache).unwrap();
    }
    assert!(
        !read,
        "another run's artifacts were read after renaming the cache"
    );
    if vault.mechanism() == Mechanism::Seatbelt {
        assert!(!renamed, "the artifacts root's parent was renamed away");
        let out = tmp.join(format!("kt2311-artifacts-{}", std::process::id()));
        let clone = format!(
            "python3 -I -c '{CLONE}' '{}' '{}'",
            cache.display(),
            out.display()
        );
        let cloned = agent(clone).await;
        let _ = std::fs::remove_dir_all(&out);
        assert!(!cloned, "the artifacts root's parent was cloned out");
    }
    // Only the unlink is denied: the folders above still take a chmod, a touch
    // and a `mkdir -p` through them.
    let beside = format!(
        "cd '{}' && echo x > data/beside && echo x > new && mv new renamed && rm renamed \
         && mkdir dir && rmdir dir && chmod 700 . data && touch . data && mkdir -p data/new/sub",
        home.display()
    );
    assert!(
        succeeds(Some(&vault), "bash", &["-c", &beside]).await,
        "{beside}"
    );
    let in_project = format!(
        "cd '{}' && echo x > f && mkdir d && mv f d/g && mv d d2 && rm -r d2",
        project.display()
    );
    assert!(
        succeeds(Some(&vault), "bash", &["-c", &in_project]).await,
        "{in_project}"
    );
    let scratch = tmp.join(format!("kt2311-{}", std::process::id()));
    let in_tmp = format!(
        "echo x > '{0}' && rm '{0}' && mkdir -p '{0}/sub' && rm -r '{0}'",
        scratch.display()
    );
    assert!(
        succeeds(Some(&vault), "bash", &["-c", &in_tmp]).await,
        "{in_tmp}"
    );
}

// KT-2273 (landing review 2) — a variable naming a runtime channel is read as
// bytes: a value that is not UTF-8, or one holding a line break, reaches the
// writers, which refuse the launch, instead of being dropped with its channel.
#[cfg(unix)] // builds values that are not UTF-8 through std::os::unix::ffi
#[test]
fn a_runtime_variable_the_sandbox_cannot_spell_refuses_the_launch() {
    use std::os::unix::ffi::OsStrExt;
    let cases: [(&str, &[u8], &[u8]); 5] = [
        (
            "DOCKER_CONFIG",
            b"/opt/donn\xe9es/.docker",
            b"/opt/donn\xe9es/.docker/contexts",
        ),
        (
            "KUBECONFIG",
            b"/srv/donn\xe9es/kube.yaml",
            b"/srv/donn\xe9es/kube.yaml",
        ),
        (
            "DOCKER_HOST",
            b"unix:///srv/donn\xe9es/docker.sock",
            b"/srv/donn\xe9es/docker.sock",
        ),
        ("XDG_RUNTIME_DIR", b"/run/a\nb", b"/run/a\nb/docker.sock"),
        ("USER", b"a\nb", b"/tmp/.vbox-a\nb-ipc"),
    ];
    for (name, value, named) in cases {
        let host = RuntimeHost::of_variables(|asked| {
            (asked == name).then(|| std::ffi::OsStr::from_bytes(value).to_owned())
        });
        let channels = runtime_channels_of(&host);
        let named = Path::new(std::ffi::OsStr::from_bytes(named));
        assert!(
            channels
                .files
                .iter()
                .chain(&channels.dirs)
                .chain(&channels.read_only)
                .any(|path| path == named),
            "{name}: {channels:?}"
        );
        assert!(seatbelt_runtime_rules(&channels).is_err(), "{name}");
        assert!(
            LevelConfinement::with(Mechanism::Seatbelt, vec![PathBuf::from("/data")])
                .closing_runtimes(channels)
                .wrap("gh", &[])
                .is_err(),
            "{name}"
        );
    }
}

// KT-2273 (landing review 2) — a backup directory that is not UTF-8 is protected,
// so the writers refuse it, never skipped.
#[cfg(unix)] // builds a value that is not UTF-8 through std::os::unix::ffi
#[test]
fn a_backup_dir_that_is_not_utf8_is_kept_for_the_writers_to_refuse() {
    use std::os::unix::ffi::OsStrExt;
    let odd = std::ffi::OsStr::from_bytes(b"/srv/sauvegard\xe9es").to_owned();
    let dir = backup_dir_of(Some(odd.clone())).expect("kept");
    assert_eq!(dir, PathBuf::from(&odd));
    assert!(
        LevelConfinement::with(Mechanism::Seatbelt, protected_from(vec![dir]))
            .wrap("gh", &[])
            .is_err()
    );
    assert_eq!(backup_dir_of(Some(" ".into())), None);
    assert_eq!(backup_dir_of(None), None);
}
