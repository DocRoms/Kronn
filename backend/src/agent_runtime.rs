//! How Kronn launches an agent and what connects it: the runner and the ACP
//! adapters, the model catalogue, the MCP configuration and the bridge token of
//! a launch, the HTTP models, and the state the server shares. A feature crate
//! between kronn-resources and kronn-l1
//! (docs/architecture/backend-crates.md). Modules keep their
//! `crate::<top>::<name>` paths.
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
pub mod http_transport;
pub use kronn_resources::{debug_without_secrets, delivery, models};
pub mod state;
pub mod agents {
    pub use kronn_resources::agents::*;
    pub mod acp_start;
    pub mod chat_codec;
    pub mod claude_sign_in;
    pub mod generation_settings;
    pub mod ollama_memory;
    pub mod runner;
    pub mod tools;
}
pub mod api {
    pub use kronn_resources::api::*;
    pub mod lite_llm;
    pub mod nvidia;
    pub mod ollama_health;
    #[cfg(any(test, feature = "test-support"))]
    pub mod other_projects_fixture;
}
pub mod core {
    pub use kronn_resources::core::*;
    pub mod access_launch;
    pub mod api_access_text;
    pub mod bridge_origin;
    pub mod bridge_token;
    pub mod comfyui_references;
    pub mod context_files;
    pub mod mcp_scanner;
    pub mod model_catalog;
    pub mod net_expose;
    pub mod ollama_registry;
    pub mod peer_links;
}
pub mod db {
    pub use kronn_resources::db::*;
    pub mod lite_llm_model_failures;
    pub mod model_catalog;
}
pub mod workflows {
    pub use kronn_resources::workflows::*;
    pub mod step_outcome;
    pub mod step_room;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;

/// Tests of modules of a lower crate that need this one.
#[cfg(test)]
#[allow(non_snake_case)] // <module path>__<test module>
mod uptests {
    #[cfg(test)]
    mod core__task_worker_env__bridge_test;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/agents".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
