//! The project audit (KT-2135): its detectors and the facts it checks, the
//! tech-debt index and its tasks, the cross-agent audit and the validation of
//! an audit (KT-2269), and the docs it writes with their provenance. A feature
//! crate above kronn-l1 and below kronn-l2; modules keep their
//! `crate::<top>::<name>` paths (docs/architecture/backend-crates.md).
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
    acp, agents, debug_without_secrets, delivery, http_transport, models, state, workflows,
};
pub mod api {
    pub use kronn_agents::api::*;
    pub mod ai_docs;
}
pub mod core {
    pub use kronn_agents::core::*;
    pub mod audit_baseline;
    pub mod audit_detectors;
    pub mod audit_ecosystems;
    pub mod audit_state;
    pub mod audit_validation;
    pub mod brief_conventions;
    pub mod briefing_docs;
    pub mod ci_facts;
    pub mod commit_facts;
    pub mod cross_audit;
    pub mod cross_audit_decision;
    pub mod doc_commands;
    pub mod doc_provenance;
    pub mod docs_folder;
    pub mod docs_merge;
    pub mod docs_write_filter;
    pub mod generated_paths;
    pub mod legacy_docs;
    pub mod project_rules;
    pub mod repo_facts;
    pub mod resolution_proof;
    pub mod secret_facts;
    pub mod stack_consistency;
    pub mod td_decisions;
    pub mod td_index;
    pub mod td_review;
    pub mod td_tasks;
    pub mod yaml_lite;
}
pub mod db {
    pub use kronn_agents::db::*;
    pub mod audit_cross;
    pub mod audit_run_cost;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

// Tests of `core::docs_write_filter` kept in their wrapper when it moved up from kronn-l1.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(all(test, feature = "full-tests"))]
    mod core__docs_write_filter__upstream_test;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/audit".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
