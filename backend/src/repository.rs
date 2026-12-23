//! Repository scans, citations and provenance.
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
pub mod agents {

    pub mod tool_trace;
}
pub mod core {
    pub use kronn_models::core::*;
    pub mod adr;
    pub mod audit_documents;
    pub mod audit_mcp_filter;
    pub mod audit_run_state;
    pub mod checksums;
    pub mod citation_drift;
    pub mod dependency_lockfiles;
    pub mod dependency_updates;
    pub mod doc_relevance;
    pub mod docs_location;
    pub mod docs_migration;
    pub mod docs_sidecar;
    pub mod kronn_state;
    pub mod linked_repo_docs;
    pub mod mcp_secret_refs;
    pub mod root_agent_files;
    pub mod run_provenance;
    pub mod scanner;
    pub mod td_sheet;
    pub mod version_sources;
}
pub mod workflows {

    pub mod trigger;
}
pub mod models {
    pub use kronn_models::models::*;
    pub mod drift;
    pub use drift::*;
    pub mod projects {
        pub use super::drift::*;
        pub use kronn_models::models::projects::*;
    }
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
