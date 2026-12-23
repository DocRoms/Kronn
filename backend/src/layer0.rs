//! Layer 0 of the Kronn backend: a crate of its own so that no single
//! compilation holds the whole backend. Modules keep their `crate::<top>::<name>`
//! paths in every layer; a layer sees its own modules and the ones below.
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

pub use kronn_models::acp;
pub use kronn_runtime::agents;
pub mod api;
pub mod core;
pub mod db {
    pub use kronn_store::db::*;
    pub mod acp_runtime_sessions;
    pub mod agent_dispatch;
    #[cfg(all(test, feature = "full-tests"))]
    mod assistant_conversations_tests;
    pub mod audit_documents;
    pub use kronn_runtime::db::audit_runs;
    pub mod cli_telemetry;
    pub mod contacts;
    #[cfg(all(test, feature = "full-tests"))]
    mod conversation_migration_tests;
    pub mod delivery_summaries;
    pub mod disc_source;
    pub mod discussion_mcp;
    pub mod discussion_monitor;
    pub mod discussion_sessions;
    pub mod discussion_workspaces;
    pub mod discussions;
    pub mod execution_variable_snapshots;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "message_usage_test.rs"]
    mod message_usage_test;
    pub mod planning;
    pub mod planning_proposals;
    pub mod proposal_ingest;
    pub mod review_ledger;
    pub mod run_outcome;
    pub mod run_state;
    pub mod step_artifacts;
    pub mod task_boards;
    pub mod task_reference;
    pub mod worker_deliveries;
    pub mod worker_reviews;
    pub mod workflow_run_pins;
    pub mod workflow_step_rooms;
    pub mod workflow_watch_state;
}
pub use kronn_runtime::delivery;
pub use kronn_runtime::models;
pub mod workflows {
    pub use kronn_config::workflows::project_scope;
    pub use kronn_repository::workflows::trigger;
    pub use kronn_runtime::workflows::api_call_step;
    pub use kronn_runtime::workflows::authoring_doctrine;
    pub use kronn_runtime::workflows::doctrine_warnings;
    pub use kronn_runtime::workflows::gate_checkpoint;
    pub use kronn_runtime::workflows::guard_counters;
    pub use kronn_runtime::workflows::safety;
    pub use kronn_secrets::workflows::api_call_ratelimit;
    pub use kronn_secrets::workflows::api_call_security;
    pub use kronn_secrets::workflows::tracker;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use kronn_redact::debug_without_secrets;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/l0".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// The host must recognize this unit-test binary even when built as a dependency.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }

#[cfg(test)]
mod isolation {
    #[test]
    fn unit_tests_use_the_process_scratch_directory() {
        crate::core::test_mode::assert_test_directory(
            module_path!(),
            "unit_tests_use_the_process_scratch_directory",
        );
    }
}
