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

pub use kronn_git::{acp, api, debug_without_secrets};
pub use kronn_runtime::{delivery, models};
pub mod agents {
    pub use kronn_git::agents::read_only_repos;
    pub use kronn_runtime::agents::*;
}
pub mod core {
    pub mod asset_store;
    pub use kronn_conversation_store::core::execution_variables;
    pub use kronn_conversation_store::core::peer_names;
    pub use kronn_git::core::*;
    pub use kronn_runtime::core::agent_orphans;
    pub use kronn_runtime::core::agent_skill;
    pub use kronn_runtime::core::dispatch_reaper;
    pub use kronn_runtime::core::quota_text;
    pub use kronn_runtime::core::resume_bundle;
    pub use kronn_runtime::core::rtk_detect;
    pub use kronn_runtime::core::rtk_state;
    pub use kronn_runtime::core::run_eta;
    pub use kronn_runtime::core::versions;
    pub mod bundle_folder;
    #[cfg(test)]
    mod bundle_folder_test;
    pub mod bundle_readme;
    pub mod data_format;
    pub mod directives;
    pub mod instruction_save;
    pub mod native_files;
    pub mod page_files;
    pub mod page_outside;
    pub mod page_split;
    pub mod profiles;
    pub mod repository_layout;
    #[cfg(test)]
    mod repository_layout_test;
    pub mod repository_readme;
    pub mod repository_resources;
    pub mod repository_skills;
    pub mod resource_refs;
    pub mod resource_snapshot;
    pub mod skill_migration;
    pub mod skill_versions;
    pub mod skills;
    pub mod workflow_folder;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflow_folder_test;
}
pub mod db {
    pub use kronn_conversation_store::db::*;
    pub mod assets;
    pub mod data_export;
    pub mod data_import;
    pub mod discussion_scope_grants;
    pub mod export_readmes;
    pub mod live_pages;
    pub mod page_files;
    pub mod page_history;
    pub mod page_split;
    pub mod project_skill_references;
    pub mod quick_apis;
    pub mod quick_execs;
    pub mod quick_prompts;
    pub mod resource_identities;
    pub mod shared_files;
    pub mod shared_runs;
    pub mod trust;
    pub mod workflow_edits;
    pub mod workflow_revisions;
    #[cfg(all(test, feature = "full-tests"))]
    mod workflow_revisions_test;
    pub mod workflows;
}
pub mod workflows {
    pub use kronn_git::workflows::*;
    pub use kronn_runtime::workflows::*;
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
