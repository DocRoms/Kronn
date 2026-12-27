use super::test_support::*;
use super::*;

/// The text of the `(allow <operation> …)` forms of `profile`.
fn allow_forms<'a>(profile: &'a str, operation: &str) -> Vec<&'a str> {
    let opener = format!("(allow {operation}");
    profile
        .match_indices(&opener)
        .map(|(start, _)| {
            let rest = &profile[start..];
            let mut depth = 0usize;
            for (offset, ch) in rest.char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            return &rest[..=offset];
                        }
                    }
                    _ => {}
                }
            }
            rest
        })
        .collect()
}

#[test]
fn the_seatbelt_profile_denies_by_default_and_writes_only_the_roots() {
    let roots = vec![
        PathBuf::from("/lane/worktree"),
        PathBuf::from("/lane/target"),
    ];
    let profile = seatbelt_profile(&roots).unwrap();

    assert!(
        profile.lines().any(|line| line == "(deny default)"),
        "deny by default:\n{profile}"
    );
    assert!(
        !profile.contains("(allow default)"),
        "never allow-by-default:\n{profile}"
    );
    let writes = allow_forms(&profile, "file-write*");
    assert_eq!(writes.len(), 1, "{profile}");
    assert!(writes[0].contains("(subpath \"/lane/worktree\")"));
    assert!(writes[0].contains("(subpath \"/lane/target\")"));
    assert!(
        !profile.contains("(subpath \"/Users"),
        "no host path: {profile}"
    );
    // Writes are never allowed by any other form (e.g. a bare file-write*).
    assert_eq!(profile.matches("(allow file-write").count(), 1, "{profile}");
}

#[test]
fn the_seatbelt_profile_denies_every_outbound_connection_and_only_binds_locally() {
    let profile = seatbelt_profile(&[PathBuf::from("/lane/worktree")]).unwrap();

    // Nothing may allow an outbound connection — loopback, any port, a Unix
    // socket, or the whole network family.
    assert!(!profile.contains("network-outbound"), "{profile}");
    assert!(!profile.contains("(allow network*"), "{profile}");
    assert!(!profile.contains("(allow network-bind)"), "{profile}");
    assert!(!profile.contains("(remote "), "{profile}");
    // Binding (and accepting on) loopback is the one network allowance.
    let network: Vec<&str> = profile
        .lines()
        .filter(|line| line.starts_with("(allow network"))
        .collect();
    assert_eq!(
        network,
        [
            "(allow network-bind (local ip \"localhost:*\"))",
            "(allow network-inbound (local ip \"localhost:*\"))",
        ],
        "{profile}"
    );
}

#[test]
fn the_seatbelt_profile_denies_mach_lookup_but_the_listed_services() {
    let profile = seatbelt_profile(&[PathBuf::from("/lane/worktree")]).unwrap();

    let lookups = allow_forms(&profile, "mach-lookup");
    assert_eq!(lookups.len(), 1, "one lookup allowance:\n{profile}");
    // Every entry is a named service of the list: no wildcard, no regex, no
    // bare `(allow mach-lookup)`.
    let listed: Vec<String> = SEATBELT_MACH_SERVICES
        .iter()
        .map(|service| format!("(global-name \"{service}\")"))
        .collect();
    let body = lookups[0].trim_start_matches("(allow mach-lookup");
    let mut remaining = body.to_string();
    for entry in &listed {
        assert!(remaining.contains(entry.as_str()), "{entry} in {profile}");
        remaining = remaining.replace(entry.as_str(), "");
    }
    assert_eq!(
        remaining.trim().trim_end_matches(')').trim(),
        "",
        "only listed services:\n{profile}"
    );
    // The channels that start something outside the sandbox are not on it.
    for service in SEATBELT_MACH_SERVICES {
        for escape in ["launchd", "xpc", "launchservices", "lsd", "cfprefsd"] {
            assert!(!service.contains(escape), "{service}");
        }
    }
    // No other IPC family is opened.
    for operation in ["ipc-posix", "ipc-sysv", "iokit", "mach-register", "mach*"] {
        assert!(
            !profile.contains(&format!("(allow {operation}")),
            "{operation}:\n{profile}"
        );
    }
    assert!(profile.contains("(allow signal (target same-sandbox))"));
}

/// The text of the `(deny …)` forms of `profile`.
fn deny_forms(profile: &str) -> Vec<&str> {
    profile
        .match_indices("(deny ")
        .map(|(start, _)| {
            let rest = &profile[start..];
            let mut depth = 0usize;
            for (offset, ch) in rest.char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            return &rest[..=offset];
                        }
                    }
                    _ => {}
                }
            }
            rest
        })
        .collect()
}

/// KT-1255 review: the profile used to write `^/dev/tty`, grant `pseudo-tty`
/// and allow any `file-ioctl` on a terminal, so a build script that kept the
/// backend's controlling terminal could `TIOCSTI` keystrokes into the
/// operator's shell.
#[test]
fn the_seatbelt_profile_cannot_write_or_ioctl_a_terminal() {
    let profile = seatbelt_profile(&[PathBuf::from("/lane/worktree")]).unwrap();

    // No tty node on any write allowance, no pty grant.
    let writes = allow_forms(&profile, "file-write*");
    assert_eq!(writes.len(), 1, "{profile}");
    assert!(!writes[0].contains("/dev/tty"), "{}", writes[0]);
    assert!(!writes[0].contains("/dev/pty"), "{}", writes[0]);
    assert!(!writes[0].contains("/dev/console"), "{}", writes[0]);
    assert!(!profile.contains("pseudo-tty"), "{profile}");
    // The device nodes a build writes to are the only ones allowed.
    for node in ["/dev/null", "/dev/zero", "/dev/dtracehelper"] {
        assert!(
            writes[0].contains(&format!("(literal \"{node}\")")),
            "{node}: {}",
            writes[0]
        );
    }

    // A closing deny, the last rule, covers read, write and ioctl on every
    // terminal vnode and tty node by name.
    let denies: Vec<&str> = deny_forms(&profile)
        .into_iter()
        .filter(|form| *form != "(deny default)")
        .collect();
    assert_eq!(denies.len(), 1, "{profile}");
    let deny = denies[0];
    for operation in ["file-read-data", "file-write*", "file-ioctl"] {
        assert!(deny.contains(operation), "{operation} in {deny}");
    }
    for filter in [
        "(vnode-type TTY)",
        "(literal \"/dev/tty\")",
        "(regex #\"^/dev/tty\")",
        "(regex #\"^/dev/pty\")",
        "(literal \"/dev/ptmx\")",
        "(literal \"/dev/console\")",
    ] {
        assert!(deny.contains(filter), "{filter} in {deny}");
    }
    let last_rule = profile
        .lines()
        .rfind(|line| line.starts_with('('))
        .expect("a last rule");
    assert!(
        last_rule.starts_with("(deny file-read-data"),
        "the tty deny must be the final rule (the last match wins):\n{profile}"
    );
}

#[cfg(target_os = "macos")] // runs /usr/bin/sandbox-exec, which only macOS has
#[test]
fn the_seatbelt_profile_is_valid_sbpl() {
    let profile = seatbelt_profile(&[
        PathBuf::from("/lane/worktree"),
        PathBuf::from("/lane/target"),
    ])
    .unwrap();
    let output = std::process::Command::new(SANDBOX_EXEC)
        .args(["-p", &profile, "/usr/bin/true"])
        .output()
        .expect("sandbox-exec starts");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // A well-formed profile either runs, or is only refused at the very last
    // step (`sandbox_apply`) when this process is itself sandboxed. A syntax
    // error or an unknown operation fails earlier, with another message.
    assert!(
        output.status.success() || stderr.contains("sandbox_apply: Operation not permitted"),
        "the profile does not parse: {stderr}\n{profile}"
    );
}

#[test]
fn a_seatbelt_literal_cannot_be_broken_out_of() {
    let literal = seatbelt_literal(Path::new("/a\"b)(allow default)\\c")).unwrap();
    assert_eq!(literal, "\"/a\\\"b)(allow default)\\\\c\"");
}

#[test]
fn bubblewrap_binds_the_whole_filesystem_read_only_and_only_the_roots_writable() {
    let args = bubblewrap_args(&[PathBuf::from("/lane/worktree")]).unwrap();
    assert_eq!(&args[..3], ["--ro-bind", "/", "/"]);
    let bind = args.iter().position(|arg| arg == "--bind").unwrap();
    assert_eq!(
        &args[bind + 1..bind + 3],
        ["/lane/worktree", "/lane/worktree"]
    );
    assert_eq!(args.iter().filter(|arg| *arg == "--bind").count(), 1);
    assert_eq!(args.last().unwrap(), "--");
}

#[test]
fn bubblewrap_unshares_net_pid_and_ipc_and_hides_the_hosts_service_sockets() {
    let args = bubblewrap_args(&[PathBuf::from("/lane/worktree")]).unwrap();
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    for flag in ["--unshare-net", "--unshare-pid", "--unshare-ipc"] {
        assert!(has(flag), "{flag} in {args:?}");
    }
    assert!(has("--die-with-parent") && has("--new-session"));
    // A private /dev, never the host's (its /dev/shm is host shared memory).
    assert!(!has("--dev-bind"), "{args:?}");
    let pair = |flag: &str, value: &str| {
        args.windows(2)
            .any(|window| window[0] == flag && window[1] == value)
    };
    assert!(pair("--dev", "/dev"), "{args:?}");
    // A PID namespace needs its own /proc, or the host's pids stay visible.
    assert!(pair("--proc", "/proc"), "{args:?}");
    // /run (systemd user bus, docker.sock) and /tmp (ssh-agent, X11) are
    // emptied before the roots are bound back on top.
    let run = args.windows(2).position(|w| w == ["--tmpfs", "/run"]);
    let tmp = args.windows(2).position(|w| w == ["--tmpfs", "/tmp"]);
    let bind = args.iter().position(|arg| arg == "--bind").unwrap();
    assert!(run.is_some() && tmp.is_some(), "{args:?}");
    assert!(tmp.unwrap() < bind && run.unwrap() < bind, "{args:?}");
    // Nothing global is bound writable.
    for (index, arg) in args.iter().enumerate() {
        if arg == "--bind" {
            assert_eq!(args[index + 1], "/lane/worktree");
        }
    }
}

#[test]
fn an_underivable_policy_refuses_the_command() {
    let inner = Recorder::new();
    let runner = SandboxedProbeRunner::new(
        Err("no such worktree".into()),
        Some(Mechanism::Seatbelt),
        inner.clone(),
    );

    let outcome = runner.run(&probe("cargo", &["fetch"], Path::new("/")));

    assert!(!outcome.success);
    assert!(outcome.detail.contains("no such worktree"), "{outcome:?}");
    assert!(inner.calls().is_empty());
}

#[test]
fn a_host_without_any_mechanism_has_no_usable_one() {
    let refusal = Mechanism::usable_from(None, |_| Ok(())).unwrap_err();
    assert!(refusal.contains("no sandbox"), "{refusal}");
    assert!(refusal.contains("never run unconfined"), "{refusal}");
    // The check is never asked about a mechanism that does not exist, and a
    // usable one is returned as is.
    assert_eq!(
        Mechanism::usable_from(Some(Mechanism::Seatbelt), |_| Ok(())),
        Ok(Mechanism::Seatbelt)
    );
}

// ── No controlling terminal ──────────────────────────────────────────────

/// Helper of `a_probe_runs_in_a_session_of_its_own`, re-run by that test as a
/// child process: it reports its own session and process ids.
#[cfg(unix)] // relies on POSIX process groups and signals
#[test]
fn report_session_ids_for_the_session_test() {
    if std::env::var_os("KRONN_REPORT_SESSION").is_none() {
        return;
    }
    // SAFETY: `getsid(0)` and `getpid` take no pointer.
    let (sid, pid) = unsafe { (libc::getsid(0), libc::getpid()) };
    println!("reported sid={sid} pid={pid}");
}

/// KT-1255 review: a probe that only led its own process *group* kept the
/// backend's session, hence its controlling terminal, and `TIOCSTI` could type
/// into the operator's shell. `SandboxedProbeRunner` delegates to this runner,
/// so every confined probe starts through `setsid`.
#[cfg(unix)] // relies on POSIX process groups and signals
#[test]
fn a_probe_runs_in_a_session_of_its_own() {
    let module = module_path!()
        .split_once("::")
        .map(|(_, path)| path)
        .unwrap();
    let test_name = format!("{module}::report_session_ids_for_the_session_test");
    let exe = std::env::current_exe().unwrap();
    let mut command = probe(
        exe.to_str().unwrap(),
        &["--exact", &test_name, "--nocapture", "--test-threads=1"],
        &std::env::temp_dir(),
    );
    command.env = vec![("KRONN_REPORT_SESSION".into(), "1".into())];

    let outcome = ProcessProbeRunner.run(&command);
    assert!(outcome.success, "{outcome:?}");
    let field = |name: &str| -> i64 {
        let marker = format!("{name}=");
        let start = outcome
            .detail
            .find(&marker)
            .unwrap_or_else(|| panic!("no {name} in {:?}", outcome.detail))
            + marker.len();
        outcome.detail[start..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap()
    };
    let (sid, pid) = (field("sid"), field("pid"));
    // SAFETY: `getsid(0)` takes no pointer.
    let our_sid = unsafe { libc::getsid(0) } as i64;
    assert_eq!(sid, pid, "the probe leads its own session: {outcome:?}");
    assert_ne!(sid, our_sid, "the probe left the backend's session");
}

// ── KT-1433: a project's validations may reach the Docker socket ─────────

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn the_seatbelt_profile_opens_the_docker_socket_alone_and_only_when_given() {
    assert!(!seatbelt_profile(&[PathBuf::from("/lane/worktree")])
        .unwrap()
        .contains("network-outbound"));
    let profile = seatbelt_profile_with(
        &[PathBuf::from("/lane/worktree")],
        Some(Path::new("/Users/me/.orbstack/run/docker.sock")),
    )
    .unwrap();
    let outbound: Vec<&str> = profile
        .lines()
        .skip_while(|line| !line.starts_with("(allow network-outbound"))
        .take_while(|line| *line != ")")
        .collect();
    assert_eq!(
        outbound,
        [
            "(allow network-outbound",
            "  (remote unix-socket (path-literal \"/Users/me/.orbstack/run/docker.sock\"))",
        ],
        "{profile}"
    );
    assert!(
        !profile.contains("(remote ip"),
        "no TCP endpoint is opened: {profile}"
    );
    assert!(
        profile.trim_end().ends_with("(regex #\"^/dev/pty\"))"),
        "the terminal denial stays the last rule: {profile}"
    );
}

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
fn bubblewrap_binds_the_docker_socket_back_after_emptying_run() {
    let args = bubblewrap_args_with(
        &[PathBuf::from("/lane/worktree")],
        Some(Path::new("/run/docker.sock")),
    )
    .unwrap();
    let run = args.iter().position(|arg| arg == "/run").unwrap();
    let bind = args
        .windows(3)
        .position(|w| w == ["--bind", "/run/docker.sock", "/run/docker.sock"])
        .expect("the socket is bound");
    assert!(bind > run, "bound after /run is emptied: {args:?}");
    assert!(args.contains(&"--unshare-net".to_string()), "{args:?}");
    assert!(!bubblewrap_args(&[PathBuf::from("/lane/worktree")])
        .unwrap()
        .contains(&"/run/docker.sock".to_string()));
}

#[test]
fn the_docker_socket_comes_from_docker_host_then_the_context_then_known_paths() {
    let home = Path::new("/Users/me");
    let none = || None;
    let exists = |_: &Path| false;
    assert_eq!(
        docker_socket_from(Some("unix:///custom/d.sock"), none, Some(home), exists).unwrap(),
        PathBuf::from("/custom/d.sock")
    );
    assert!(
        docker_socket_from(Some("tcp://10.0.0.2:2376"), none, Some(home), exists)
            .unwrap_err()
            .contains("not a local Unix socket")
    );
    assert_eq!(
        docker_socket_from(
            None,
            || Some("unix:///Users/me/.orbstack/run/docker.sock".into()),
            Some(home),
            exists
        )
        .unwrap(),
        PathBuf::from("/Users/me/.orbstack/run/docker.sock")
    );
    assert_eq!(
        docker_socket_from(None, none, Some(home), |p: &Path| p
            .ends_with(".colima/default/docker.sock"))
        .unwrap(),
        PathBuf::from("/Users/me/.colima/default/docker.sock")
    );
    assert!(docker_socket_from(None, none, Some(home), exists)
        .unwrap_err()
        .contains("no Docker socket"));
}

/// KT-2131 fifth review — a link on the way (not only the last step), and a
/// write root nested in another, are never granted nor created through.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_root_or_temp_dir_reached_through_a_link_on_the_way_is_never_granted() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let worktree = base.join("worktrees/task-x");
    let victim = base.join("victim");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::create_dir_all(victim.join("b")).unwrap();
    std::os::unix::fs::symlink(&victim, worktree.join(".kronn")).unwrap();
    std::os::unix::fs::symlink(&victim, worktree.join("a")).unwrap();
    let policy = |temp: PathBuf| SandboxPolicy {
        write_roots: vec![worktree.clone(), worktree.join("a/b")],
        temp_dir: temp,
        docker_socket: None,
        hidden: Vec::new(),
        read_only: Vec::new(),
        read_only_git_under: Vec::new(),
    };

    let through = policy(worktree.join(".kronn/tmp"));
    let granted = through.writable();
    assert!(granted.contains(&worktree), "{granted:?}");
    for leaked in [victim.join("tmp"), victim.join("b")] {
        assert!(!granted.contains(&leaked), "{leaked:?} in {granted:?}");
    }
    assert!(create_temp_dir(&through).is_err());
    assert!(std::fs::symlink_metadata(victim.join("tmp")).is_err());

    // A dangling link on the way leads nowhere Kronn creates.
    std::fs::remove_file(worktree.join(".kronn")).unwrap();
    std::os::unix::fs::symlink(victim.join("new"), worktree.join(".kronn")).unwrap();
    let dangling = SandboxPolicy {
        write_roots: vec![worktree.clone()],
        ..policy(worktree.join(".kronn/tmp"))
    };
    assert!(!dangling.writable().contains(&worktree.join(".kronn/tmp")));
    assert!(create_temp_dir(&dangling).is_err());
    assert!(std::fs::symlink_metadata(victim.join("new")).is_err());
}

#[test]
fn a_runtime_channel_inside_a_folder_bound_back_keeps_its_mask() {
    for dir in ["/run/kt-1771", "/tmp/kt-1771"] {
        let runtimes = crate::core::trust_sandbox::RuntimeChannels {
            files: vec![format!("{dir}/tree/docker.sock").into()],
            dirs: vec![format!("{dir}/tree/podman").into()],
            ..Default::default()
        };
        let kept = |root: &str| {
            let kept = lane_runtime_channels(&runtimes, None, &[format!("{dir}/{root}").into()]);
            (kept.files.len(), kept.dirs.len())
        };
        assert_eq!(kept("tree"), (1, 1), "{dir}");
        assert_eq!(kept("elsewhere"), (0, 0), "{dir}");
    }
}

#[cfg(unix)] // bubblewrap and its `/run` paths: Windows has neither
#[test]
fn a_read_only_worktree_in_an_emptied_folder_is_shown_under_the_masks() {
    let tree = PathBuf::from("/run/kt-1771/tree");
    let secret = tempfile::tempdir().unwrap();
    let secret = real_path(secret.path());
    let mut policy = SandboxPolicy {
        write_roots: vec!["/run/kt-1771/target".into()],
        temp_dir: "/run/kt-1771/target/tmp".into(),
        docker_socket: None,
        hidden: vec![secret.clone()],
        read_only: Vec::new(),
        read_only_git_under: vec![tree.clone()],
    };
    let at = |args: &[String], kind: &str, path: &str| {
        args.windows(3).position(|w| w == [kind, path, path])
    };
    let path = tree.to_str().unwrap();
    let args = bubblewrap_args_showing(&policy, &policy.write_roots).unwrap();
    let shown = at(&args, "--ro-bind", path).expect("the worktree is there, read-only");
    assert_eq!(at(&args, "--bind", path), None);
    assert!(at(&args, "--bind", "/run/kt-1771/target").is_some());
    assert!(tmpfs_of(&args, Path::new("/run")).unwrap() < shown);
    assert!(shown < tmpfs_of(&args, &secret).unwrap());

    // A worktree the command may write keeps its one writable bind.
    policy.write_roots.push(tree.clone());
    let args = bubblewrap_args_showing(&policy, &policy.write_roots).unwrap();
    assert_eq!(at(&args, "--ro-bind", path), None);
    assert!(at(&args, "--bind", path).is_some());

    // Never the emptied folder itself, nor a tree the host already shows.
    for tree in ["/run", "/srv/kt-1771"] {
        policy.write_roots.truncate(1);
        policy.read_only_git_under = vec![tree.into()];
        let args = bubblewrap_args_showing(&policy, &policy.write_roots).unwrap();
        assert_eq!(at(&args, "--ro-bind", tree), None);
    }
}

// ── KT-2311: the Linux lane masks the host's runtimes ────────────────────

fn mask_of(args: &[String], path: &Path) -> Option<usize> {
    let path = path.to_string_lossy();
    args.windows(3)
        .position(|w| w[0] == "--ro-bind" && w[1] == "/dev/null" && w[2] == path)
}

fn tmpfs_of(args: &[String], path: &Path) -> Option<usize> {
    let path = path.to_string_lossy();
    args.windows(2)
        .position(|w| w[0] == "--tmpfs" && w[1] == path)
}

#[test]
fn a_lane_masks_every_runtime_channel_but_the_socket_it_was_given() {
    use crate::core::trust_sandbox::RuntimeChannels;
    let base = tempfile::tempdir().unwrap();
    let root = real_path(base.path());
    // The lane's own root: Linux puts the temp dir under `/tmp`, which a lane
    // empties unless one of its roots binds it back.
    let roots = [root.clone()];
    let run = root.join("orb").join("run");
    let colima = root.join("colima");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::create_dir_all(&colima).unwrap();
    let (given, other, key) = (
        root.join("docker.sock"),
        root.join("other.sock"),
        root.join("podman-machine-default"),
    );
    for file in [&given, &other, &key, &run.join("docker.sock")] {
        std::fs::write(file, "").unwrap();
    }
    let runtimes = RuntimeChannels {
        files: vec![given.clone(), other.clone(), key.clone()],
        dirs: vec![colima.clone()],
        ..Default::default()
    };
    let args = bubblewrap_args_masking(&roots, Some(&given), &[], &runtimes).unwrap();
    let net = args.iter().position(|arg| arg == "--unshare-net").unwrap();
    for at in [
        mask_of(&args, &other),
        mask_of(&args, &key),
        tmpfs_of(&args, &colima),
    ] {
        assert!(at.is_some_and(|at| at < net), "{args:?}");
    }
    assert!(
        mask_of(&args, &given).is_none(),
        "the given socket stays: {args:?}"
    );
    let bare = bubblewrap_args_masking(&roots, None, &[], &runtimes).unwrap();
    assert!(mask_of(&bare, &given).is_some(), "{bare:?}");

    // A socket given inside a masked directory is bound back on top of it.
    let inside = run.join("docker.sock");
    let runtimes = RuntimeChannels {
        files: vec![inside.clone()],
        dirs: vec![run.clone()],
        ..Default::default()
    };
    let args = bubblewrap_args_masking(&roots, Some(&inside), &[], &runtimes).unwrap();
    let text = inside.to_string_lossy().into_owned();
    let bind = args
        .windows(3)
        .position(|w| w == ["--bind", text.as_str(), text.as_str()])
        .expect("the socket is bound");
    assert!(
        tmpfs_of(&args, &run).is_some_and(|at| at < bind),
        "{args:?}"
    );
}

#[test]
fn a_lane_masks_nothing_again_under_run_and_never_the_socket_it_was_given() {
    use crate::core::trust_sandbox::RuntimeChannels;
    let given = PathBuf::from("/h/u/.docker/run/docker.sock");
    let runtimes = RuntimeChannels {
        files: vec![
            PathBuf::from("/run/docker.sock"),
            given.clone(),
            PathBuf::from("/h/u/.ssh/podman-machine-default"),
            PathBuf::from("/tmp/.vbox-u-ipc/ipcd"),
            PathBuf::from("/tmp/wt/lane/run/d.sock"),
        ],
        dirs: vec![
            PathBuf::from("/run/podman"),
            PathBuf::from("/h/u/.colima"),
            PathBuf::from("/tmp/podman"),
        ],
        ..Default::default()
    };
    // `/tmp` is emptied too, but a writable root under it is bound back.
    assert_eq!(
        lane_runtime_channels(&runtimes, Some(&given), &[PathBuf::from("/tmp/wt/lane")]),
        RuntimeChannels {
            files: vec![
                PathBuf::from("/h/u/.ssh/podman-machine-default"),
                PathBuf::from("/tmp/wt/lane/run/d.sock"),
            ],
            dirs: vec![PathBuf::from("/h/u/.colima")],
            ..Default::default()
        }
    );
}

/// The lane reads this host's channels: a `DOCKER_HOST` socket is masked unless
/// it is the one the validation was given.
#[test]
#[serial_test::serial]
fn a_lane_masks_this_host_s_runtime_channels() {
    let base = tempfile::tempdir().unwrap();
    let socket = real_path(base.path()).join("d.sock");
    std::fs::write(&socket, "").unwrap();
    let previous = crate::core::child_env::var("DOCKER_HOST").ok();
    crate::core::child_env::set_var("DOCKER_HOST", format!("unix://{}", socket.display()));
    // Inside a writable root: under `/tmp` (Linux), the lane binds it back.
    let root = [real_path(base.path())];
    let masked = bubblewrap_args_hiding(&root, None, &[]).unwrap();
    let given = bubblewrap_args_hiding(&root, Some(&socket), &[]).unwrap();
    match previous {
        Some(value) => crate::core::child_env::set_var("DOCKER_HOST", value),
        None => crate::core::child_env::remove_var("DOCKER_HOST"),
    }
    assert!(mask_of(&masked, &socket).is_some(), "{masked:?}");
    assert!(mask_of(&given, &socket).is_none(), "{given:?}");
}

/// KT-2311 — the launcher probe hides no folder, so the block above a hidden one
/// is run on its own: exactly the block a launch carries, over a path where
/// nothing is, or one operation of it alone.
#[test]
fn the_ancestor_block_probe_is_the_block_a_launch_carries() {
    use crate::core::trust_sandbox::{seatbelt_ancestor_rules, ANCESTOR_OPERATIONS};
    let path = PathBuf::from(ANCESTOR_PROBE_PATH);
    assert!(!path.exists());
    let profile = ancestor_probe_profile(ANCESTOR_OPERATIONS).unwrap();
    assert_eq!(
        profile,
        format!(
            "(version 1)\n(allow default)\n{}",
            seatbelt_ancestor_rules(&[path]).unwrap()
        )
    );
    assert!(
        profile.contains("(deny file-write-unlink file-clone\n"),
        "{profile}"
    );
    let alone = ancestor_probe_profile(&["file-clone"]).unwrap();
    assert!(alone.contains("(deny file-clone\n"), "{alone}");
    assert!(!alone.contains("file-write-unlink"), "{alone}");
}

/// A macOS that does not know an operation of the block gets one error naming
/// it; one that accepts the block, nothing. This host's accepts it.
#[test]
fn a_refused_ancestor_block_names_the_operation_this_macos_does_not_know() {
    assert_eq!(ancestor_rules_refusal(|_| Ok(())), None);
    let refusal = ancestor_rules_refusal(|profile| {
        if profile.contains("file-clone") {
            Err("unbound variable: file-clone".to_string())
        } else {
            Ok(())
        }
    })
    .expect("refused");
    assert!(refusal.contains("operation(s) file-clone,"), "{refusal}");
    assert!(!refusal.contains("file-write-unlink"), "{refusal}");
    assert!(
        refusal.contains("unbound variable: file-clone"),
        "{refusal}"
    );
    // Refused only together: the block is named whole.
    let whole = ancestor_rules_refusal(|profile| {
        if profile.contains("file-write-unlink file-clone") {
            Err("refused".to_string())
        } else {
            Ok(())
        }
    })
    .expect("refused");
    assert!(
        whole.contains("`(deny file-write-unlink file-clone …)`"),
        "{whole}"
    );
    if Mechanism::usable_on_host() == Ok(Mechanism::Seatbelt) {
        let real = ancestor_rules_refusal(|profile| {
            let args = [
                "-p".to_string(),
                profile.to_string(),
                "/usr/bin/true".to_string(),
            ];
            run_launcher(Mechanism::Seatbelt.launcher(), &args)
        });
        assert_eq!(real, None);
    }
}
