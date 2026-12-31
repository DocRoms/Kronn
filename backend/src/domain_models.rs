//! Domain models and shared value types.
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
    pub mod secret_files;
}
pub mod agents {
    pub mod activity;
    pub mod media_capabilities;
    pub mod run_progress;
}
pub mod api {
    pub mod agent_workspace_structure;
    pub mod attachment;
}
pub mod core {
    pub use kronn_host::core::*;
    pub use kronn_redact::core::baseline;
    pub use kronn_redact::core::export_keep;
    pub use kronn_redact::core::redact;
    /// [`kronn_redact::core::export_secrets`], read on the models of this crate.
    pub mod export_secrets {
        use crate::models::{QuickApi, QuickExec, QuickPrompt, Workflow};
        pub use kronn_redact::core::export_secrets::*;

        /// A definition about to be written to a repository, of these models.
        pub type RepositoryResource<'a> = kronn_redact::core::export_secrets::RepositoryResource<
            'a,
            Workflow,
            QuickPrompt,
            QuickApi,
            QuickExec,
        >;

        macro_rules! resource {
            ($ty:ty, $kind:ty) => {
                impl Resource<$kind> for $ty {
                    fn id(&self) -> &str {
                        &self.id
                    }
                    fn name(&self) -> &str {
                        &self.name
                    }
                }
            };
        }
        resource!(Workflow, kind::Workflow);
        resource!(QuickPrompt, kind::QuickPrompt);
        resource!(QuickApi, kind::QuickApi);
        resource!(QuickExec, kind::QuickExec);
    }
    pub mod anti_halluc;
    pub mod comfyui;
    pub mod comfyui_graph;
    pub mod comfyui_klein;
    pub mod host_paths;
    pub mod launch_context;
    pub mod lint_types;
    pub mod message_file_links;
    pub mod pricing;
    pub mod room_lang;
    pub mod saved_language;
    #[cfg(all(test, feature = "full-tests"))]
    #[path = "ts_rs_bindings_test.rs"]
    mod ts_rs_bindings_test;
    pub mod ui_captures;
}
pub mod db {
    pub mod message_usage;
}
pub mod models;
pub use crate::models::AppConfig;
pub use kronn_host::BACKEND_DIR;
pub use kronn_redact::debug_without_secrets;

// The host must recognize this unit-test binary even when built as a dependency.
#[cfg(test)]
inventory::submit! { crate::core::test_mode::UnitTestBinary }

#[cfg(test)]
mod isolation {
    #[test]
    fn unit_tests_use_the_process_scratch_directory() {
        crate::core::test_mode::assert_test_directory(
            module_path!(),
            "unit_tests_use_the_process_scratch_directory",
        );
    }
}
