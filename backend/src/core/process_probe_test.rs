use super::*;

/// KT-1736 — the warm-up's first build failed with a reason that was the last 300
/// bytes of cargo's output (`… -c aes-xts-enc.S warning: build failed`): the
/// compiler's own message, printed far above, was lost. The first error lines of
/// the output are kept beside the tail.
#[cfg(unix)] // runs a shell script through sh
#[test]
fn a_failed_probe_keeps_its_first_error_lines_beside_the_tail() {
    let dir = tempfile::tempdir().unwrap();
    let script = "echo 'warning: unused import: `std::error::Error`' >&2; \
                  echo 'warning: aws-lc-sys@0.44.0: clang: error: unable to make temporary file' >&2; \
                  i=0; while [ $i -lt 200 ]; do echo \"   Compiling filler-$i v0.1.0 with a long enough line\" >&2; i=$((i+1)); done; \
                  echo 'warning: build failed, waiting for other jobs to finish...' >&2; exit 101";
    let outcome = ProcessProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    assert!(!outcome.success, "{outcome:?}");
    assert!(outcome.detail.contains("101"), "{outcome:?}");
    assert!(
        outcome
            .detail
            .contains("clang: error: unable to make temporary file"),
        "the compiler's message is kept: {outcome:?}"
    );
    assert!(
        !outcome.detail.contains("unused import"),
        "a warning that merely names `error` is not an error line: {outcome:?}"
    );
    assert!(
        outcome.detail.contains("build failed"),
        "the tail is still there: {outcome:?}"
    );
}

#[test]
fn an_error_line_is_told_from_a_line_that_names_the_word() {
    for error in [
        "error: failed to run custom build command for `aws-lc-sys v0.44.0`",
        "error[E0432]: unresolved import",
        "warning: aws-lc-sys@0.44.0: clang: error: no such file",
        "fatal error: 'openssl/base.h' file not found",
        "  error occurred in cc-rs: command did not execute successfully",
        "thread 'main' panicked at build.rs:3:5:",
    ] {
        assert!(is_error_line(error), "{error}");
    }
    for fine in [
        "warning: unused import: `std::error::Error`",
        "   Compiling thiserror v2.0.0",
        "warning: failed to parse serde attribute",
    ] {
        assert!(!is_error_line(fine), "{fine}");
    }
}

#[test]
fn a_long_error_line_keeps_its_start_and_its_end() {
    let line = format!(
        "error occurred: \"cc\" {} \"-c\" \"aes-xts-enc.S\"",
        "-O0 ".repeat(400)
    );
    let clipped = clip_error_line(&line);
    assert!(
        clipped.chars().count() <= PROBE_ERROR_LINE_CHARS + 3,
        "{clipped}"
    );
    assert!(clipped.starts_with("error occurred"), "{clipped}");
    assert!(clipped.ends_with("\"-c\" \"aes-xts-enc.S\""), "{clipped}");
}

#[test]
fn the_failure_reason_does_not_repeat_what_the_tail_already_shows() {
    let first = vec!["error: boom".to_string(), "error: other".to_string()];
    assert_eq!(
        failure_detail(&first, "error: boom then the end"),
        "first errors: error: other | last output: error: boom then the end"
    );
    assert_eq!(failure_detail(&[], "just a tail"), "just a tail");
    assert_eq!(
        failure_detail(&["error: boom".to_string()], "error: boom"),
        "error: boom"
    );
}

/// KT-1727 second review — a process a seed build left in the background is
/// ended with it, before Kronn checks what the build wrote.
#[cfg(unix)] // process groups and signals (libc::kill)
#[test]
fn a_session_ending_runner_ends_what_the_command_left_running() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; exit 0",
        pid_file.display()
    );
    let outcome = SessionEndingProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    assert!(outcome.success, "{outcome:?}");
    let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only probes the pid.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive();
    if survived {
        // SAFETY: the pid is the `sleep` this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!survived, "the background child outlived the command");
}

/// KT-2226 — a child that made a session of its own escapes the session ending
/// and keeps the probe's output pipes open. Waiting for their end held the lane
/// warm-up for hours with no process of its own left: the probe returns once its
/// own command exited, whatever still holds its pipes.
#[cfg(unix)] // setsid and signals (libc::kill)
#[test]
fn a_probe_returns_although_an_escaped_child_keeps_its_pipes_open() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    // The escaped child keeps the inherited stdout and stderr: no redirection.
    // The probe itself fails with an error line, which must reach its reason
    // although its pipes never end.
    let script = format!(
        "python3 -c 'import os,sys,time; os.setsid(); open(sys.argv[1], \"w\").write(str(os.getpid())); time.sleep(60)' '{0}' & \
         while [ ! -s '{0}' ]; do sleep 0.05; done; \
         echo 'error[E0425]: cannot find value `lane` in this scope' >&2; \
         echo 'warning: build failed, waiting for other jobs to finish' >&2; exit 3",
        pid_file.display()
    );
    let started = std::time::Instant::now();
    let outcome = SessionEndingProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    let took = started.elapsed();
    if let Some(pid) = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|pid| pid.trim().parse::<libc::pid_t>().ok())
    {
        // SAFETY: the pid is the python this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(
        took < PROBE_DRAIN_GRACE + Duration::from_secs(5),
        "the probe waited {took:?} for pipes an escaped child holds"
    );
    assert!(!outcome.success, "{outcome:?}");
    assert!(
        outcome.detail.starts_with("exited with")
            && outcome
                .detail
                .contains("error[E0425]: cannot find value `lane` in this scope")
            && outcome.detail.contains("waiting for other jobs to finish"),
        "the output read before the grace ended is kept: {}",
        outcome.detail
    );
}

/// KT-1727 third review — a child that moved to a process group of its own is
/// still a member of the build's session: it is ended too.
#[cfg(all(unix, any(target_os = "macos", target_os = "linux")))] // signals; sessions via libproc or /proc
#[test]
fn a_session_ending_runner_ends_a_child_that_left_the_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        "python3 -c 'import os,sys,time; os.setpgid(0, 0); open(sys.argv[1], \"w\").write(str(os.getpid())); time.sleep(30)' '{0}' >/dev/null 2>&1 & \
         while [ ! -s '{0}' ]; do sleep 0.05; done; exit 0",
        pid_file.display()
    );
    let outcome = SessionEndingProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    assert!(outcome.success, "{outcome:?}");
    let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only probes the pid.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive();
    if survived {
        // SAFETY: the pid is the python this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(
        !survived,
        "a child in another process group outlived the command"
    );
}
