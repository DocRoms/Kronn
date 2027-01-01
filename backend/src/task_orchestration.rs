//! The execution of planned tasks by workers, and their publication: a feature crate above kronn-l1.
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
    pub use kronn_lanes::api::agent_workspace_tools;
    pub use kronn_workflow_steps::api::{live_pages, step_artifacts};
    pub mod delivery_publication;
    pub mod disc_git;
    pub mod disk;
    pub mod orchestration;
    pub mod planning;
    pub mod publication;
    pub mod worker_time_limit;
}
pub mod core {
    pub use kronn_audit::core::*;
    pub use kronn_l1::core::*;
    pub use kronn_lanes::core::{
        integration_seed, task_worker_lane_warm, task_worker_seed_align, task_worker_seed_portable,
        task_worker_warm_plan, task_worker_warm_skip, warm_beacon,
    };
    pub use kronn_lanes::core::{task_worker_dep_fetch, task_worker_lane_seeds};
    pub use kronn_pinned_config::core::project_profile;
    pub use kronn_portability::core::{
        binding_bundle, connection_import, connection_names, export_graph, export_report,
        page_actions, repository_bundles, skill_bundle,
    };
    pub use kronn_task_journal::core::orchestration_messages;
    pub use kronn_workflow_steps::core::{
        approved_scripts, argv_roles, inline_code, quick_exec_rules,
    };
    pub mod agent_fallback;
    pub mod backup_files;
    pub mod connection_fallback;
    pub mod db_reclaim;
    pub mod endpoint_reachability;
    pub mod run_retention;
    pub mod upstream_mirror;
    pub mod workflow_discussions;
}
pub mod db {
    pub use kronn_agent_jobs::db::agent_jobs;
    pub use kronn_audit::db::{audit_cross, audit_run_cost};
    pub use kronn_l1::db::*;
    pub use kronn_portability::db::repository_bundles;
    pub use kronn_task_journal::db::{
        cli_worker_bindings, discussion_ceiling_requests, discussion_scope, orchestration,
        worker_offers, worker_processes,
    };
    pub use kronn_workflow_steps::db::{step_shadow_merges, step_shadows};
    pub mod run_retention;
}
pub use kronn_l1::debug_without_secrets;
pub use kronn_l1::delivery;
pub use kronn_l1::http_transport;
pub use kronn_l1::models;
pub use kronn_l1::state;
pub mod workflows {
    pub use kronn_l1::workflows::*;
    pub use kronn_pinned_config::workflows::{quick_api_hydrate, quick_prompt_hydrate, run_pins};
    pub use kronn_workflow_steps::workflows::{
        batch_apicall_step, cancellation, connection_pairs, decide_step, exec_step, gate_step,
        json_data_step, notify_step, publish_page_step, shadow, shadow_artifact, shadow_merge,
        shadow_summary, step_agents, transform_data_step, workspace,
    };
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/orchestration".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
