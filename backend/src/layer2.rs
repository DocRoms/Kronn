//! Layer 2 of the Kronn backend: a crate of its own so that no single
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
    pub use kronn_federation::api::{contacts, federation, ws};
    pub use kronn_l1::api::*;
    pub use kronn_lanes::api::agent_workspace_tools;
    pub use kronn_orchestration::api::{
        delivery_publication, disc_git, disk, orchestration, planning, publication,
        worker_time_limit,
    };
    pub use kronn_workflow_steps::api::{live_pages, step_artifacts};
    pub use kronn_workflows::api::{
        activity, agent_api, copy_update, export_file, mcp_remote, quick_apis, quick_execs,
        quick_prompts, run_relaunch, workflow_changes, workflow_revisions, workflows,
    };
    pub mod assistant_conversations;
    pub mod contact_grants;
    pub mod ollama;
}
pub mod core {
    pub use kronn_audit::core::*;
    pub use kronn_federation::core::ws_client;
    pub use kronn_l1::core::*;
    pub use kronn_lanes::core::{
        integration_seed, task_worker_lane_warm, task_worker_seed_align, task_worker_seed_portable,
        task_worker_warm_plan, task_worker_warm_skip, warm_beacon,
    };
    pub use kronn_lanes::core::{task_worker_dep_fetch, task_worker_lane_seeds};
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
    pub use kronn_workflows::core::run_notify;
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
    pub mod compare;
}
pub use kronn_l1::debug_without_secrets;
pub use kronn_l1::delivery;
pub use kronn_l1::http_transport;
pub use kronn_l1::models;
pub use kronn_l1::state;
pub use kronn_workflows::workflows;

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;
pub use crate::workflows::WorkflowEngine;

// Tests of lower modules that need this layer.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(all(test, feature = "full-tests"))]
    mod api__discover__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod api__git_ops__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__agent_dispatch__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__discussion_workspaces__tests;
    mod db__orchestration__status_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__planning__tests;
    #[cfg(test)]
    mod db__schema_check__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod models__workflows__step_deserialization_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__api_call_binary__broker_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__authoring_doctrine__tests;
    #[cfg(test)]
    mod workflows__autocode_issue_template__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__decide_step__engine_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__doctrine_warnings__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__exec_step__engine_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__publish_page_step__engine_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__quick_prompt_hydrate__exec_tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflows__steps__provenance_tests;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/l2".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
