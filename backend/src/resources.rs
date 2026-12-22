//! The reusable definitions of Kronn and their storage: skills, profiles,
//! directives, the resources of a repository and their references, and the rows
//! of workflows, Quick Prompts, APIs and Execs, live pages and trust settings.
//! What launches or runs them is above. A feature crate between kronn-git and
//! kronn-l1 (docs/architecture/backend-crates.md). Modules keep their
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

pub use kronn_git::{acp, agents, api, debug_without_secrets, delivery, models};
pub mod core {
    pub use kronn_git::core::*;
    pub mod directives;
    pub mod native_files;
    pub mod profiles;
    pub mod repository_resources;
    pub mod repository_skills;
    pub mod resource_refs;
    pub mod resource_snapshot;
    pub mod skill_migration;
    pub mod skill_versions;
    pub mod skills;
}
pub mod db {
    pub use kronn_git::db::*;
    pub mod discussion_scope_grants;
    pub mod live_pages;
    pub mod project_skill_references;
    pub mod quick_apis;
    pub mod quick_execs;
    pub mod quick_prompts;
    pub mod resource_identities;
    pub mod shared_runs;
    pub mod trust;
    pub mod workflows;
}
pub mod workflows {
    pub use kronn_git::workflows::*;
    pub mod refs;
    pub mod run_artifacts;
    pub mod run_scope;
    pub mod step_output_format;
    pub mod template;
}

pub use crate::db::Database;

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/resources".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

// This crate's test build is a unit-test binary for the crates below it.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }
