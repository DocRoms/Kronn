//! Discussion messages, sessions, planning and execution variables.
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

pub use kronn_models::{models, AppConfig};
pub use kronn_runtime::agents;
pub mod core {
    pub use kronn_runtime::core::audit_documents;
    pub use kronn_store::core::*;
    pub mod execution_variables;
    pub mod peer_names;
}
pub mod db {
    pub use kronn_store::db::*;
    pub mod acp_runtime_sessions;
    pub mod agent_dispatch;
    pub mod audit_documents;
    pub use kronn_runtime::db::audit_runs;
    pub mod cli_telemetry;
    pub mod contacts;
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
pub use crate::db::Database;

pub use kronn_host::BACKEND_DIR;
pub use kronn_models::debug_without_secrets;

// The host must recognize this unit-test binary even when built as a dependency.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }

/// Tests of modules of a lower crate that need this one.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(feature = "full-tests")]
    mod db__assistant_conversations__tests;
    #[cfg(feature = "full-tests")]
    mod db__migrations__conversation_tests;
}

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
