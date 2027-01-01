//! Portability (KT-2206): what an export carries, the objects its scripts cite
//! by id, the skill and binding bundles it writes, and the repository bundles
//! and connections an import binds (KT-2269). A feature crate, like
//! kronn-lanes and kronn-audit: above the layers it uses and below the ones
//! that use it. Modules keep their `crate::<top>::<name>` paths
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

pub use kronn_resources::{acp, agents, api, debug_without_secrets, delivery, models, workflows};
pub mod core {
    pub use kronn_resources::core::*;
    pub mod binding_bundle;
    pub mod connection_import;
    pub mod connection_names;
    pub mod export_graph;
    pub mod export_report;
    pub mod page_actions;
    pub mod repository_bundles;
    pub mod skill_bundle;
}
pub mod db {
    pub use kronn_resources::db::*;
    pub mod bundle_children;
    pub mod repository_bundles;
}

pub use crate::db::Database;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/portability".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
