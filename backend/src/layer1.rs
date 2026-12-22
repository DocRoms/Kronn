//! Layer 1 of the Kronn backend: a crate of its own so that no single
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

pub mod acp;
pub mod agents {
    pub use kronn_access::agents::*;
    pub mod acp_start;
    pub mod chat_codec;
    pub mod generation_settings;
    pub mod ollama_memory;
    pub mod runner;
    pub mod tools;
}
pub mod api {
    pub use kronn_git::api::*;
    pub mod comfyui;
    pub mod discover;
    pub mod discussion_important;
    pub mod lite_llm;
    pub mod nvidia;
    pub mod ollama_health;
    #[cfg(any(test, feature = "test-support"))]
    pub mod other_projects_fixture;
}
pub mod core {
    pub use kronn_resources::core::*;
    pub mod access_launch;
    pub mod api_access;
    pub mod bridge_origin;
    pub mod bridge_token;
    pub mod comfyui_references;
    pub mod context_files;
    pub mod mcp_scanner;
    pub mod model_catalog;
    pub mod net_expose;
    pub mod ollama_registry;
    pub mod operator_secret;
    pub mod peer_links;
    pub mod prompt_limit;
    pub mod quick_exec;
    pub mod skill_guide;
    pub mod uplink_state;
}
pub mod db {
    pub use kronn_resources::db::*;
    pub mod batch_launch;
    pub mod default_contents;
    pub mod discussion_effort;
    pub mod discussion_important;
    pub mod discussion_launch_settings;
    pub mod human_credentials;
    pub mod lite_llm_model_failures;
    pub mod model_catalog;
}
pub use kronn_l0::debug_without_secrets;
pub use kronn_l0::delivery;
pub mod http_transport;
pub use kronn_l0::models;
pub mod state;
pub mod workflows {
    pub use kronn_resources::workflows::*;
    pub mod api_auth_failure;
    pub mod api_call_binary;
    pub mod api_call_executor;
    pub mod run_artifacts;
    pub mod step_room;
    pub mod steps;
    pub mod triage;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

// Tests of lower modules that need this layer.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(all(test, feature = "full-tests"))]
    mod agents__read_only_repos__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod agents__run_progress__tests;
    #[cfg(test)]
    mod agents__wsl__tests;
    #[cfg(test)]
    mod core__checksums__tests;
    #[cfg(test)]
    mod core__task_worker_sandbox__exec_test;
    #[cfg(test)]
    mod core__trust__tests;
    #[cfg(test)]
    mod core__vault_guard__tests;
    #[cfg(all(test, feature = "full-tests"))]
    mod db__resource_changes__tests;
    #[cfg(test)]
    mod db__trust__trust_tests;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/l1".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
