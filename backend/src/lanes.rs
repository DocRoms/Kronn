//! The warm worker lane (KT-1250, KT-1727): the first feature crate of the
//! Kronn backend. Layer crates hold the shared base; a feature crate holds one
//! feature, above the layers it uses and below the ones that use it. Modules
//! keep their `crate::<top>::<name>` paths (docs/architecture/backend-crates.md).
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

pub use kronn_agents::{
    acp, agents, db, debug_without_secrets, delivery, http_transport, models, state, workflows,
};
pub mod api {
    pub use kronn_agents::api::*;
    pub mod agent_workspace_tools;
}
pub mod core {
    pub use kronn_agents::core::*;
    pub mod integration_seed;
    pub mod integration_seed_relocate;
    pub mod task_worker_dep_fetch;
    pub mod task_worker_lane_seeds;
    pub mod task_worker_lane_warm;
    pub mod task_worker_seed_align;
    pub mod task_worker_seed_portable;
    pub mod task_worker_warm_plan;
    pub mod task_worker_warm_skip;
    pub mod warm_beacon;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

// Tests of lower modules that need this crate.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(test)]
    mod core__disk_usage__disk_usage_test;
    #[cfg(test)]
    mod core__task_worker_sandbox__tests;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/lanes".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
