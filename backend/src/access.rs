//! What an agent may reach and what holds it there: the access rule, the trust
//! levels, the OS sandboxes, the directories and credentials hidden from an
//! agent. A feature crate used by the Git operations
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

pub use kronn_models::{acp, debug_without_secrets, models};
pub mod agents {
    pub mod read_only_repos;
}
pub mod core {
    pub use kronn_host::core::*;
    pub use kronn_models::core::{host_paths, saved_language};
    pub mod access;
    pub mod agent_route;
    pub mod artifacts_reach;
    pub mod audit_docs;
    pub mod closing_projects;
    pub mod home_credentials;
    pub mod process_probe;
    pub mod run_dirs;
    pub mod task_worker_sandbox;
    pub mod trust;
    pub mod trust_sandbox;
    pub mod vault_guard;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/access".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
