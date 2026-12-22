//! Helpers of the sandbox tests, shared with the tests of the warm lane
//! (`kronn-lanes`) that run its first build through this runner. Those that need
//! a real lane are in `core::task_worker_env::sandbox_test_support`.
use super::*;
use std::sync::Mutex;
use std::time::Duration;

/// The macOS launcher the tests expect at the process level.
pub const SEATBELT_LAUNCHER: &str = SANDBOX_EXEC;

/// Records what reaches the process level; never starts anything.
pub struct Recorder {
    calls: Mutex<Vec<ProbeCommand>>,
}

impl Recorder {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
        })
    }

    pub fn calls(&self) -> Vec<ProbeCommand> {
        self.calls.lock().unwrap().clone()
    }
}

impl ProbeRunner for Recorder {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.calls.lock().unwrap().push(probe.clone());
        ProbeOutcome {
            success: true,
            detail: String::new(),
        }
    }
}

pub struct Layout {
    _dir: tempfile::TempDir,
    pub worktree: PathBuf,
}

pub fn layout() -> Layout {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap();
    let worktree = repo
        .join(".kronn")
        .join("worktrees")
        .join("task-kt-1255-sandbox");
    std::fs::create_dir_all(worktree.join("backend")).unwrap();
    Layout {
        _dir: dir,
        worktree,
    }
}

pub fn probe(program: &str, args: &[&str], cwd: &Path) -> ProbeCommand {
    ProbeCommand {
        program: program.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(120),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    }
}

/// Whether this process may apply the host's sandbox at all: it cannot from
/// inside another sandbox (macOS refuses a nested Seatbelt).
pub fn sandbox_can_be_applied(mechanism: Mechanism) -> bool {
    let command = match mechanism {
        Mechanism::Seatbelt => probe(
            SANDBOX_EXEC,
            &["-p", "(version 1)(allow default)", "/usr/bin/true"],
            Path::new("/"),
        ),
        Mechanism::Bubblewrap => probe(BWRAP, &["--ro-bind", "/", "/", "true"], Path::new("/")),
    };
    ProcessProbeRunner.run(&command).success
}

/// The mechanism of this host when the OS sandbox can actually be applied
/// from this process; `None` (the test self-skips, or fails under
/// `KRONN_TEST_REAL_SANDBOX=1`) otherwise.
pub fn live_mechanism() -> Option<Mechanism> {
    let mechanism = Mechanism::of_host().filter(|m| sandbox_can_be_applied(*m));
    if mechanism.is_none() {
        let missing = "the OS sandbox cannot be applied from this process";
        crate::core::cmd::skip_without_real_sandbox(missing);
    }
    mechanism
}

/// A directory outside the lane and outside every temp directory. A lane under
/// bwrap has a private `/tmp`: a main checkout it reads (its hooks) lives here.
pub fn outside_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(".kronn-sandbox-test-")
        .tempdir_in(crate::BACKEND_DIR)
        .unwrap()
}

/// The Linux launcher the tests expect at the process level.
pub const BUBBLEWRAP_LAUNCHER: &str = BWRAP;

/// The host check of the shipped runner ([`Mechanism::usable_on_host`]) with its
/// mechanism and its launcher given.
pub fn usable_through(mechanism: Mechanism, launcher: &str) -> Result<Mechanism, String> {
    Mechanism::usable_from(Some(mechanism), |m| m.check_launcher(launcher))
}

/// The private check of a launcher, for a confinement built with it.
pub fn check_launcher(mechanism: Mechanism, launcher: &str) -> Result<(), String> {
    mechanism.check_launcher(launcher)
}

/// The directories `policy` really grants.
pub fn writable_of(policy: &SandboxPolicy) -> Vec<PathBuf> {
    policy.writable()
}

/// Creates the policy's temp dir, or says why the command is refused.
pub fn temp_dir_of(policy: &SandboxPolicy) -> Result<(), String> {
    create_temp_dir(policy)
}
