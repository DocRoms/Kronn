//! The journal of task executions, their workers and offers: a feature crate above kronn-l1.
//! Modules keep their `crate::<top>::<name>` paths.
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

pub mod acp {
    pub use kronn_l1::acp::*;
}
pub mod agents {
    pub use kronn_l1::agents::*;
}
pub mod api {
    pub use kronn_l1::api::*;
    pub use kronn_lanes::api::agent_workspace_tools;
}
pub mod core {
    pub use kronn_l1::core::*;
    pub use kronn_lanes::core::{
        integration_seed, task_worker_lane_warm, task_worker_seed_align, task_worker_seed_portable,
        task_worker_warm_plan, task_worker_warm_skip, warm_beacon,
    };
    pub use kronn_lanes::core::{task_worker_dep_fetch, task_worker_lane_seeds};
    pub use kronn_pinned_config::core::project_profile;
    pub mod orchestration_messages;
}
pub mod db {
    pub use kronn_l1::db::*;
    pub mod cli_worker_bindings;
    pub mod discussion_ceiling_requests;
    pub mod discussion_scope;
    pub mod orchestration;
    pub mod worker_offers;
    pub mod worker_processes;
}
pub use kronn_l1::debug_without_secrets;
pub use kronn_l1::delivery;
pub use kronn_l1::http_transport;
pub use kronn_l1::models;
pub use kronn_l1::state;
pub mod workflows {
    pub use kronn_l1::workflows::*;
    pub use kronn_pinned_config::workflows::{quick_api_hydrate, quick_prompt_hydrate, run_pins};
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/task-journal".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
