//! Plugins (KT-2135): the MCP servers and API connections API, the
//! portability of a plugin selection, the checks of connection tokens and the
//! L0 scan of MCP servers and skills (KT-2269). A feature crate above kronn-l2
//! and below kronn-l3; modules keep their `crate::<top>::<name>` paths
//! (docs/architecture/backend-crates.md).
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
    acp, agents, debug_without_secrets, delivery, http_transport, models, state, workflows,
};
pub mod api {
    pub use kronn_l2::api::*;
    pub mod external_api_connections;
    pub mod mcps;
    pub mod plugin_portability;
    pub mod security_scan;
}
pub mod core {
    pub use kronn_l2::core::*;
    pub mod cli_access_probe;
    pub mod host_mcp_discovery;
    pub mod l0_scan;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "mcp_scanner_test.rs"]
    pub mod mcp_scanner_test;
    pub mod plugin_reach;
    pub mod token_checks;
}
pub mod db {
    pub use kronn_l2::db::*;
    pub mod mcp_tools_pins;
}

pub use crate::db::Database;
pub use crate::models::AppConfig;
pub use crate::state::*;
pub use crate::workflows::WorkflowEngine;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/plugins".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
