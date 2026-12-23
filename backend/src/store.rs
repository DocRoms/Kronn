//! Database connections, migrations and resource storage.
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

pub mod core {
    pub use kronn_models::core::*;
    #[cfg(test)]
    pub use kronn_repository::core::audit_run_state;
    pub use kronn_secrets::core::*;
    pub mod db_time;
    pub mod github_remote;
    pub mod plugin_launch;
    pub mod registry;
    pub mod session_budget;
    pub mod stored_redaction;
}

pub mod db;
pub use crate::db::Database;
pub use kronn_models::{models, AppConfig};
#[cfg(test)]
pub use kronn_repository::workflows;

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
