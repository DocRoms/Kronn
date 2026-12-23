//! The rules a project's documentation follows: a feature crate above kronn-l1 and kronn-audit.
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

pub use kronn_l1::{
    acp, agents, debug_without_secrets, delivery, http_transport, models, state, workflows,
};
pub mod api {
    pub use kronn_audit::api::ai_docs;
    pub use kronn_l1::api::*;
}
pub mod core {
    pub use kronn_audit::core::*;
    pub use kronn_l1::core::*;
    pub mod anti_hallu_step;
    pub mod audit_steps;
    pub mod discussion_cancel;
    pub mod docs_write;
    pub mod document_sections;
    pub mod project_stack;
    pub mod redact_artifacts;
    pub mod validated_docs;
}
pub mod db {
    pub use kronn_audit::db::{audit_cross, audit_run_cost};
    pub use kronn_l1::db::*;
    pub mod audit_validation;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/documents".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
