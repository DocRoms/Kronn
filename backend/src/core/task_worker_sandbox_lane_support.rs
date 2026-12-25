//! The helpers of the sandbox tests that need a real lane, with the ones of
//! `core::task_worker_sandbox::test_support` that do not.
use super::{FrontendDeps, Provisioned, WorkerLane};
pub use crate::core::task_worker_sandbox::test_support::*;
use crate::core::task_worker_sandbox::{Mechanism, SandboxPolicy, SandboxedProbeRunner};
use std::sync::Arc;

pub(crate) fn policy_of(layout: &Layout) -> SandboxPolicy {
    SandboxPolicy::for_worktree::<WorkerLane>(&layout.worktree).unwrap()
}

pub fn provisioned() -> Provisioned {
    Provisioned {
        frontend_deps: FrontendDeps::NotApplicable,
        dependency_layers: Vec::new(),
        cargo_home_ready: false,
        shared_cargo_home: None,
        warnings: Vec::new(),
    }
}

/// A runner whose host mechanism is `mechanism` driven through `launcher`, the
/// way the shipped runner drives the host's own through
/// [`Mechanism::usable_on_host`].
pub fn runner_with_launcher(
    layout: &Layout,
    mechanism: Mechanism,
    launcher: &'static str,
    inner: Arc<Recorder>,
) -> SandboxedProbeRunner {
    SandboxedProbeRunner::with_mechanism_check(
        Ok(policy_of(layout)),
        Arc::new(move || usable_through(mechanism, launcher)),
        inner,
    )
}
