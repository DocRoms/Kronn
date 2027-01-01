//! The runs of a project audit: a feature crate above kronn-l2.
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

pub use kronn_l2::{
    acp, debug_without_secrets, delivery, http_transport, models, state, workflows,
};
pub mod agents {
    pub use kronn_l2::agents::*;
    pub use kronn_rooms::agents::room_reach;
}
pub mod api {
    pub use kronn_agent_tools::api::{agent_tools, discussion_scope_request, skills};
    pub use kronn_artifacts::api::{artifact_portability, export_keep, signal_catalog};
    pub use kronn_cards::api::discussion_questions;
    pub use kronn_discussions::api::{disc_source, discussion_scope, discussions, trust};
    pub use kronn_plugins::api::*;
    pub use kronn_projects::api::projects;
    pub use kronn_rooms::api::{
        disc_helpers, disc_introspection, disc_invite, disc_prompts, disc_turns,
    };
    pub mod audit;
}
pub mod core {
    pub use kronn_agent_tools::core::bridge_admit;
    pub use kronn_artifacts::core::default_todo;
    pub use kronn_documents::core::{
        anti_hallu_step, audit_steps, discussion_cancel, docs_write, document_sections,
        project_stack, redact_artifacts, validated_docs,
    };
    pub use kronn_plugins::core::*;
    pub use kronn_projects::core::{document_optimization, template_manifest};
}
pub mod db {
    pub use kronn_artifacts::db::{
        discussion_actions, kronn_action_engine, live_page_action_trusts, live_page_actions,
        live_page_approvals,
    };
    pub use kronn_cards::db::{discussion_questions, message_ingest};
    pub use kronn_documents::db::audit_validation;
    pub use kronn_plugins::db::*;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;
pub use crate::workflows::WorkflowEngine;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/audit-runs".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
