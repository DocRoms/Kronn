//! Layer 3 of the Kronn backend: a crate of its own so that no single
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

pub use kronn_l2::acp;
pub mod agents {
    pub use kronn_l2::agents::*;
    pub use kronn_rooms::agents::room_reach;
}
pub mod api {
    pub use kronn_agent_tools::api::{
        agent_run, agent_tools, discussion_scope_request, model_inventory, planning_tickets,
        review_request, skills,
    };
    pub use kronn_artifacts::api::{artifact_portability, export_keep, signal_catalog};
    pub use kronn_audit_runs::api::audit;
    pub use kronn_cards::api::discussion_questions;
    pub use kronn_discussions::api::{disc_source, discussion_scope, discussions, trust};
    pub use kronn_plugins::api::*; // kronn-l2's api and the plugin modules
    pub use kronn_projects::api::projects;
    pub use kronn_rooms::api::{
        disc_helpers, disc_introspection, disc_invite, disc_prompts, disc_turns,
    };
    pub mod health;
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
    pub use kronn_rooms::core::pull_request_ci; // kronn-l2's core and the plugin modules
}
pub mod db {
    pub use kronn_artifacts::db::{
        discussion_actions, kronn_action_engine, live_page_action_trusts, live_page_actions,
        live_page_approvals,
    };
    pub use kronn_cards::db::{discussion_questions, message_ingest};
    pub use kronn_documents::db::audit_validation;
    pub use kronn_plugins::db::*; // kronn-l2's db and the MCP tool pins
}
pub use kronn_l2::debug_without_secrets;
pub use kronn_l2::delivery;
pub use kronn_l2::http_transport;
pub use kronn_l2::models;
pub use kronn_l2::state;
pub use kronn_l2::workflows;

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;
pub use crate::workflows::WorkflowEngine;

// Tests of lower modules that need this layer.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(all(test, feature = "full-tests"))]
    mod agents__runner__acp_resume_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__agent_tools__quick_prompt_turn_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__agent_tools__room_post_tests;
    #[cfg(test)]
    mod api__discussions__briefing_completion_tests;
    #[cfg(all(test, unix, feature = "full-tests"))]
    // runs a POSIX sh script in place of the claude CLI
    mod api__discussions__companion_privacy_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__child_env__child_env_test;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__kronn_state__tests;
    #[cfg(test)]
    mod core__lane_git__lane_git_test;
    #[cfg(all(test, feature = "full-tests"))]
    mod core__scanner__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__audit_runs__tests;
    #[cfg(test)]
    mod db__orchestration__tests__items;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__concurrency__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__readiness__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__runner__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__task_board_step__tests;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/l3".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
