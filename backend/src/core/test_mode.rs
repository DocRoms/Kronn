//! Whether this process is a unit-test binary of the backend.
//!
//! A crate's own unit tests are built with `cfg(test)`; the crates below it
//! are then plain libraries built with the `test-support` feature, and so are
//! they in an integration binary or a server built beside the tests. What a
//! unit test must see (a scratch data directory, short waits, per-thread
//! settings) is therefore decided when the process runs, not when it is built.

/// Submitted by the test build of every crate above this one.
#[cfg(feature = "test-support")]
pub struct UnitTestBinary;
#[cfg(feature = "test-support")]
inventory::collect!(UnitTestBinary);

/// Keep the resource when the probe succeeds, so a test can use its actual
/// bind as the probe. Only Seatbelt's EPERM permits skipping (KT-2042).
#[cfg(all(unix, any(test, feature = "test-support")))]
#[track_caller]
pub fn probe<T>(operation: &str, result: std::io::Result<T>) -> Option<T> {
    match result {
        Ok(resource) => Some(resource),
        #[cfg(target_os = "macos")]
        Err(error) if error.raw_os_error() == Some(libc::EPERM) => {
            eprintln!("skipped: the validation sandbox refuses {operation} (EPERM)");
            None
        }
        Err(error) => panic!("{operation}: {error}"),
    }
}

/// Check the same lookup the power-lease tests need. A sysctl size query
/// succeeds even when pgrep cannot reach sysmond. Keep a known child alive
/// until pgrep exits so a missing match is always a failure.
#[cfg(all(target_os = "macos", any(test, feature = "test-support")))]
pub fn can_observe_child() -> bool {
    use std::process::Stdio;
    let mut child = crate::core::cmd::sync_tool_cmd("/bin/cat")
        .stdin(Stdio::piped())
        .spawn()
        .expect("start the child for the process table probe");
    let result = crate::core::cmd::sync_tool_cmd("pgrep")
        .args(["-x", "-P", &std::process::id().to_string(), "cat"])
        .env("LC_ALL", "C")
        .output();
    // wait closes cat's stdin. Reap it even when pgrep failed to start.
    assert!(child.wait().unwrap().success());
    let Some(output) = probe("process table", result) else {
        return false;
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(3)
        && (stderr.contains("sysmond service not found")
            || stderr.contains("Operation not permitted"))
    {
        eprintln!("skipped: pgrep cannot read the process table: {stderr}");
        return false;
    }
    let pids = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && pids.lines().any(|pid| pid.parse() == Ok(child.id())),
        "pgrep missed the known child ({}) {stderr}",
        output.status
    );
    true
}

/// Writes `content` as an executable at `path` from a child process that
/// starts nothing: the way a test writes a program it then runs. A descriptor
/// this process opened for writing is copied into the child of any concurrent
/// spawn until that child execs, and executing the file meanwhile fails with
/// ETXTBSY (KT-2360). On non-Unix hosts a script fixture is a regular file.
#[cfg(any(test, feature = "test-support"))]
pub fn write_executable(path: &std::path::Path, content: impl AsRef<[u8]>) {
    write_executable_with_mode(path, content, 0o755);
}

#[cfg(all(not(unix), any(test, feature = "test-support")))]
pub fn write_executable_with_mode(path: &std::path::Path, content: impl AsRef<[u8]>, _mode: u32) {
    std::fs::write(path, content).expect("write the fixture");
}

/// Keep a fixture's requested permissions, including owner-only scripts.
#[cfg(all(unix, any(test, feature = "test-support")))]
#[allow(clippy::disallowed_methods)] // starts the writer process
pub fn write_executable_with_mode(path: &std::path::Path, content: impl AsRef<[u8]>, mode: u32) {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let mut writer = std::process::Command::new("/bin/sh")
        .args(["-c", "exec /bin/cat > \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("start the fixture writer");
    let sent = writer
        .stdin
        .take()
        .expect("the writer's stdin")
        .write_all(content.as_ref());
    let written = writer.wait().expect("the fixture writer ends");
    sent.expect("write the fixture");
    assert!(written.success(), "the fixture writer failed: {written}");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod fixture");
}

/// True in a unit-test binary of any backend crate; false in the server and
/// in an integration binary, whatever they were built beside.
pub fn on() -> bool {
    #[cfg(test)]
    {
        true
    }
    #[cfg(all(not(test), feature = "test-support"))]
    {
        inventory::iter::<UnitTestBinary>
            .into_iter()
            .next()
            .is_some()
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        false
    }
}

/// Marks the copy of a test binary that [`in_own_process`] started.
#[cfg(any(test, feature = "test-support"))]
const OWN_PROCESS_ENV: &str = "KRONN_TEST_OWN_PROCESS";

/// Whether this process is a copy [`in_own_process`] started for one test.
#[cfg(any(test, feature = "test-support"))]
pub fn alone_in_process() -> bool {
    crate::core::child_env::var_os(OWN_PROCESS_ENV).is_some()
}

/// Whether this process runs one test only: a copy [`in_own_process`] started,
/// or any test under nextest, which gives each test a process of its own.
#[cfg(any(test, feature = "test-support"))]
pub fn one_test_in_process() -> bool {
    alone_in_process() || crate::core::child_env::var_os("NEXTEST").is_some()
}

/// Runs `body` in a copy of this test binary that runs this test alone, for a
/// test that changes process-wide state other tests read: `cargo test` runs a
/// binary's tests side by side in one process (KT-2350). `module` is the
/// caller's `module_path!()`, `test` its function name.
#[cfg(any(test, feature = "test-support"))]
pub fn in_own_process(module: &str, test: &str, body: impl FnOnce()) {
    in_own_process_with(module, test, &[], body);
}

/// [`in_own_process`] for an async test, run on a current-thread runtime as
/// `#[tokio::test]` does.
#[cfg(any(test, feature = "test-support"))]
pub fn in_own_process_async<F: std::future::Future<Output = ()>>(
    module: &str,
    test: &str,
    body: impl FnOnce() -> F,
) {
    in_own_process(module, test, || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the test's runtime")
            .block_on(body())
    });
}

/// [`in_own_process`] with `envs` set for the copy.
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::disallowed_methods)] // a test starts its own binary again
pub fn in_own_process_with(
    module: &str,
    test: &str,
    envs: &[(&str, &std::ffi::OsStr)],
    body: impl FnOnce(),
) {
    if alone_in_process() {
        return body();
    }
    // The harness names a test by its module path without the crate.
    let module = module.split_once("::").map_or(module, |(_, rest)| rest);
    let name = format!("{module}::{test}");
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .args(["--exact", &name, "--nocapture", "--test-threads=1"])
        .env(OWN_PROCESS_ENV, "1");
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command.output().expect("the test in its own process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{name} in its own process:\nstdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A source of the repository, `path` from `backend/`, read when the test runs.
/// `include_str!` of a file of another crate would rebuild the crate that holds
/// the test at each change of that file.
#[cfg(any(test, feature = "test-support"))]
pub fn repository_source(path: &str) -> &'static str {
    let file = std::path::Path::new(crate::BACKEND_DIR).join(path);
    std::fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("{}: {error}", file.display()))
        .leak()
}

/// Exercise the caller's linked host in a clean process without a data-dir override.
#[cfg(any(test, feature = "test-support"))]
pub fn assert_test_directory(module: &str, test: &str) {
    in_own_process(module, test, || {
        assert!(on(), "the host did not recognize this unit-test binary");
        crate::core::process_env::remove_var("KRONN_DATA_DIR");
        let scratch = crate::core::data_dir::test_data_dir();
        assert_eq!(crate::core::data_dir::config_dir().unwrap(), scratch);
        assert!(scratch.starts_with(std::env::temp_dir()));
    });
}

/// Backdate a fixture file or directory. Windows requires a handle that can
/// write timestamps and the backup semantics flag to open a directory.
#[cfg(any(test, feature = "test-support"))]
#[track_caller]
pub fn set_fixture_mtime(path: impl AsRef<std::path::Path>, when: std::time::SystemTime) {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        std::fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .unwrap()
    };
    #[cfg(not(windows))]
    let file = std::fs::File::open(path).unwrap();
    file.set_modified(when).unwrap();
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    #[test]
    fn a_script_fixture_preserves_bytes_and_replaces_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a tool's script");
        let bytes = vec![0x80; 128 * 1024];
        super::write_executable(&file, &bytes);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        super::write_executable(&file, "short");
        assert_eq!(fs::read(&file).unwrap(), b"short");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = || fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(), 0o755);
            super::write_executable_with_mode(&file, "private", 0o700);
            assert_eq!(mode(), 0o700);
        }
    }

    #[test]
    fn fixture_times_apply_to_both_files_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("entry");
        fs::write(&file, "fixture").unwrap();
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        for path in [file.as_path(), dir.path()] {
            super::set_fixture_mtime(path, time);
            assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), time);
        }
        assert_eq!(fs::read_to_string(file).unwrap(), "fixture");
    }

    #[cfg(unix)] // the socket probe distinguishes POSIX EPERM from EACCES
    #[test]
    #[should_panic(expected = "test probe")]
    fn the_sandbox_probe_does_not_skip_other_permission_errors() {
        super::probe::<()>(
            "test probe",
            Err(std::io::Error::from_raw_os_error(libc::EACCES)),
        );
    }

    /// Only manifests count. A previous branch may have left bindings
    /// under a crate directory whose manifest has since been removed.
    #[test]
    fn both_workspace_lists_cover_every_backend_manifest_once() {
        let backend = Path::new(crate::BACKEND_DIR);
        let mut expected = std::collections::BTreeSet::from([".".to_string()]);
        for entry in fs::read_dir(backend.join("crates")).unwrap() {
            let entry = entry.unwrap();
            if entry.path().join("Cargo.toml").is_file() {
                expected.insert(format!("crates/{}", entry.file_name().to_str().unwrap()));
            }
        }
        let text = fs::read_to_string(backend.join("Cargo.toml")).unwrap();
        let manifest: toml::Value = toml::from_str(&text).unwrap();
        for list in ["members", "default-members"] {
            let mut actual = std::collections::BTreeSet::new();
            for entry in manifest["workspace"][list].as_array().unwrap() {
                let path = entry.as_str().unwrap();
                assert!(actual.insert(path), "{list} repeats {path}");
            }
            for path in &expected {
                assert!(actual.contains(path.as_str()), "{list} omits {path}");
            }
            for path in actual {
                assert!(
                    expected.iter().any(|entry| entry == path),
                    "{list} lists absent {path}"
                );
            }
        }
    }

    // A missing submission would silently give a whole crate's tests the
    // operator's data directory. Read the manifests at runtime so an edit
    // in any of the higher crates does not recompile the host.
    #[test]
    fn every_unit_test_binary_registers_with_the_host() {
        let backend = Path::new(crate::BACKEND_DIR);
        let mut manifests = vec![backend.join("Cargo.toml")];
        for entry in fs::read_dir(backend.join("crates")).unwrap() {
            let path = entry.unwrap().path().join("Cargo.toml");
            if path.is_file() {
                manifests.push(path);
            }
        }
        manifests.sort();
        for path in manifests {
            let manifest: toml::Value =
                toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            let name = manifest["package"]["name"].as_str().unwrap();
            match name {
                // Own unit tests see cfg(test) in on() directly.
                "kronn-host" => continue,
                // Sits below host, without access to the data directory.
                "kronn-redact" => continue,
                _ => {}
            }
            let lib = manifest["lib"]["path"].as_str().unwrap();
            let root = path.parent().unwrap().join(lib);
            let source = fs::read_to_string(&root).unwrap();
            let mut previous = "";
            let mut test_only = false;
            let mut registered = false;
            for line in source.lines().map(str::trim) {
                if line.is_empty() || line.starts_with("//") {
                    continue;
                }
                test_only |= line == "#![cfg(test)]";
                if line == "inventory::submit! { crate::core::test_mode::UnitTestBinary }" {
                    registered = test_only || previous == "#[cfg(test)]";
                    break;
                }
                previous = line;
            }
            assert!(
                registered,
                "{name} must submit UnitTestBinary under cfg(test) in {}",
                root.display()
            );
        }
    }
}
