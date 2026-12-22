//! Git as Kronn uses it, and the lane a task worker runs in: worktrees, the
//! guard in front of an agent's git, commit rules and hooks, the Git routes, the
//! lane's environment, and the documentation citations a merge re-anchors. A
//! feature crate between kronn-access and kronn-l1
//! (docs/architecture/backend-crates.md). Modules keep their
//! `crate::<top>::<name>` paths.
// Test fixtures may start processes directly; production code cannot (clippy.toml).
#![cfg_attr(test, allow(clippy::disallowed_methods))]
// Without `full-tests` (the macOS portability job) most unit-test modules are
// configured out, so test-only helpers that remain `cfg(test)` go unused.
// Built with `test-support`, the helpers of this crate's tests are compiled
// without the tests that use them.
#![cfg_attr(
    feature = "test-support",
    allow(dead_code, unused_imports, clippy::new_without_default)
)]
#![cfg_attr(
    all(test, not(feature = "full-tests"), not(feature = "test-support")),
    allow(dead_code, unused_imports)
)]

pub use kronn_access::{acp, agents, db, debug_without_secrets, delivery, models, workflows};
pub mod api {
    pub use kronn_access::api::*;
    pub mod git_ops;
}
pub mod core {
    pub use kronn_access::core::*;
    pub mod agent_user_config;
    pub mod commit_hooks;
    pub mod commit_policy;
    pub mod docs_citations;
    pub mod git_guard;
    pub mod task_worker_env;
    pub mod task_worker_lane_settings;
    pub mod worktree;
}

/// Tests of modules of a lower crate that need this one.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(test)]
    mod core__task_worker_sandbox__lane_test;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/git".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
