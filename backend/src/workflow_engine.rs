//! The workflow engine and the endpoints of workflows and quick items: a feature crate above kronn-l1.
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

pub mod acp {
    pub use kronn_l1::acp::*;
}
pub mod agents {
    pub use kronn_agent_jobs::agents::media_codec;
    pub use kronn_l1::agents::*;
}
pub mod api {
    pub use kronn_agent_jobs::api::{
        agent_jobs, asset_export, media, media_batch, media_models, media_offer, media_recipe,
        media_reference_settings, media_request_guard, media_workflows, page_files, shared_runs,
    };
    pub use kronn_audit::api::ai_docs;
    pub use kronn_l1::api::*;
    pub use kronn_orchestration::api::{
        delivery_publication, disc_git, disk, orchestration, planning, publication,
        worker_time_limit,
    };
    pub use kronn_workflow_steps::api::{live_pages, step_artifacts};
    pub mod activity;
    pub mod agent_api;
    pub mod copy_update;
    pub mod export_file;
    pub mod mcp_remote;
    pub mod quick_apis;
    pub mod quick_execs;
    pub mod quick_prompts;
    mod quick_save;
    pub mod run_relaunch;
    pub mod workflow_changes;
    pub mod workflow_revisions;
    pub mod workflows;
}
pub mod core {
    pub use kronn_audit::core::*;
    pub use kronn_l1::core::*;
    pub use kronn_orchestration::core::{
        agent_fallback, backup_files, connection_fallback, db_reclaim, endpoint_reachability,
        run_retention, upstream_mirror, workflow_discussions,
    };
    pub use kronn_pinned_config::core::project_profile;
    pub use kronn_portability::core::{
        binding_bundle, connection_import, connection_names, export_graph, export_report,
        page_actions, repository_bundles, skill_bundle,
    };
    pub use kronn_task_journal::core::orchestration_messages;
    pub use kronn_workflow_steps::core::{
        approved_scripts, argv_roles, inline_code, quick_exec_rules,
    };
    pub mod run_notify;
}
pub mod db {
    pub use kronn_agent_jobs::db::agent_jobs;
    pub use kronn_audit::db::{audit_cross, audit_run_cost};
    pub use kronn_l1::db::*;
    pub use kronn_orchestration::db::run_retention;
    pub use kronn_portability::db::{bundle_children, repository_bundles};
    pub use kronn_task_journal::db::{
        cli_worker_bindings, discussion_ceiling_requests, discussion_scope, orchestration,
        worker_offers, worker_processes,
    };
    pub use kronn_workflow_steps::db::{step_shadow_merges, step_shadows};
}
pub use kronn_l1::debug_without_secrets;
pub use kronn_l1::delivery;
pub use kronn_l1::http_transport;
pub use kronn_l1::models;
pub use kronn_l1::state;
pub mod workflows;

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;
pub use crate::workflows::WorkflowEngine;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/workflows".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
