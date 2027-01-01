//! The steps of a workflow run, their workspace and the shadow runs: a feature crate above kronn-l1.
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
    pub use kronn_l1::agents::*;
}
pub mod api {
    pub use kronn_l1::api::*;
    pub mod live_pages;
    pub mod step_artifacts;
}
pub mod core {
    pub use kronn_l1::core::*;
    pub use kronn_pinned_config::core::project_profile;
    pub use kronn_portability::core::{
        binding_bundle, connection_import, connection_names, export_graph, export_report,
        page_actions, repository_bundles, skill_bundle,
    };
    pub mod approved_scripts;
    pub mod argv_roles;
    pub mod inline_code;
    pub mod quick_exec_rules;
}
pub mod db {
    pub use kronn_l1::db::*;
    pub use kronn_portability::db::repository_bundles;
    pub mod step_shadow_merges;
    pub mod step_shadows;
}
pub use kronn_l1::debug_without_secrets;
pub use kronn_l1::delivery;
pub use kronn_l1::http_transport;
pub use kronn_l1::models;
pub use kronn_l1::state;
pub mod workflows {
    pub use kronn_l1::workflows::*;
    pub use kronn_pinned_config::workflows::{quick_api_hydrate, quick_prompt_hydrate, run_pins};
    pub mod batch_apicall_step;
    pub mod cancellation;
    pub mod connection_pairs;
    pub mod decide_step;
    pub mod exec_step;
    pub mod gate_step;
    pub mod json_data_step;
    pub mod notify_step;
    pub mod publish_page_step;
    pub mod shadow;
    pub mod shadow_artifact;
    pub mod shadow_merge;
    pub mod shadow_summary;
    pub mod step_agents;
    pub mod transform_data_step;
    pub mod workspace;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/workflow-steps".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
