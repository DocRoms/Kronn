//! Agent detection, run monitoring and workflow checks.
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

pub mod agents;
pub mod delivery;
pub use kronn_models::AppConfig;
pub mod core {
    #[cfg(test)]
    pub use kronn_config::core::config;
    pub use kronn_repository::core::*;
    pub use kronn_store::core::*;
    pub mod agent_orphans;
    pub mod agent_skill;
    pub mod dispatch_reaper;
    pub mod quota_text;
    pub mod resume_bundle;
    pub mod rtk_detect;
    pub mod rtk_state;
    pub mod run_eta;
    pub mod versions;
}
pub mod workflows {

    pub mod api_call_step;
    pub mod authoring_doctrine;
    pub mod doctrine_warnings;
    pub mod gate_checkpoint;
    pub mod guard_counters;
    pub mod safety;
}

pub mod db {
    pub use kronn_store::db::*;
    pub mod audit_runs;
}
pub use kronn_store::Database;
pub mod models {
    pub use kronn_repository::models::*;
    pub mod launch_refusal;
}

pub use kronn_host::BACKEND_DIR;
pub use kronn_models::debug_without_secrets;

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
