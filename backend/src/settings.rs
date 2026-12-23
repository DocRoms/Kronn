//! Configuration, key storage and project toolchains.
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

pub use kronn_models::{models, AppConfig};
pub mod core {
    #[cfg(test)]
    pub use kronn_repository::core::citation_drift;
    pub use kronn_store::core::*;
    pub mod config;
    pub mod config_salvage;
    pub mod contribution;
    pub mod credential_store;
    pub mod disk_usage;
    pub mod github_connection;
    pub mod keystore;
    pub mod project_toolchains;
    pub mod seed_prune;
    pub mod task_worker_root_marks;
}
pub mod workflows {

    pub mod project_scope;
}

pub mod db {
    pub use kronn_store::db::*;
}
pub use kronn_store::Database;

pub use kronn_host::BACKEND_DIR;
pub use kronn_models::debug_without_secrets;

// The host must recognize this unit-test binary even when built as a dependency.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }

/// Tests of modules of a lower crate that need this one.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    mod core__config_copies__writer_tests;
    #[cfg(feature = "full-tests")]
    mod db__external_api_connections__config_tests;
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
