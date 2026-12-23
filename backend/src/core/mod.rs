pub mod adr;
pub mod agent_orphans;
pub mod agent_skill;
pub mod anti_halluc;
pub mod atomic_file;
pub mod audit_documents;
pub mod audit_mcp_filter;
pub mod audit_run_state;
pub mod background_priority;
pub use kronn_redact::core::baseline;
pub use kronn_redact::core::export_keep;
pub mod checkout_release;
pub mod checksums;
pub mod child_env;
pub mod citation_drift;
pub mod cli_args;
pub mod cmd;
pub mod comfyui;
pub mod comfyui_klein;
pub mod config;
pub mod config_copies;
pub mod config_key;
pub mod config_salvage;
pub mod content_memo;
pub mod contribution;
pub mod credential_store;
pub mod crypto;
pub mod data_dir;
pub mod db_time;
pub mod dependency_lockfiles;
pub mod dependency_updates;
pub mod desktop_port;
pub mod disk_usage;
pub mod dispatch_identity;
pub mod dispatch_reaper;
pub mod doc_relevance;
pub mod docs_location;
pub mod docs_migration;
pub mod docs_sidecar;
pub mod durable_file;
pub mod embed_origins;
pub mod env;
pub mod execution_variables;
pub mod github_env;
pub mod github_remote;
pub mod host_paths;
pub mod lint_types;
pub mod ollama_endpoint;
pub mod peer_names;
pub mod process_env;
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
pub mod frontend_spa;
pub mod fs_guard;
pub mod git_global_config;
pub mod github_connection;
pub mod integration_drivers;
pub mod keystore;
pub mod keyvault;
pub mod kronn_state;
pub mod lane_git;
pub mod launch_context;
pub mod linked_repo_docs;
pub mod listen_guard;
pub mod log_buffer;
pub mod mcp_secret_refs;
pub mod message_file_links;
pub mod model_dir;
pub mod network_outage;
pub mod oauth2_cache;
pub mod plugin_launch;
pub mod power_guard;
pub mod pricing;
pub mod project_toolchains;
pub mod quota_text;
pub mod recovery;
pub use kronn_redact::core::redact;
pub mod registry;
pub mod resume_bundle;
pub mod room_lang;
pub mod root_agent_files;
pub mod rooted_fd;
pub mod rooted_io;
pub mod rtk_detect;
pub mod rtk_state;
pub mod run_eta;
pub mod run_provenance;
pub mod safe_http;
pub mod scanner;
pub mod secret_scrub;
pub mod seed_prune;
pub mod session_budget;
#[cfg(any(test, feature = "test-support"))]
pub mod settings_paths;
pub mod sse_limits;
pub mod stored_redaction;
pub mod strong_confirm;
pub mod strong_window;
pub mod tailscale;
pub mod task_worker_root_marks;
pub mod td_sheet;
pub mod test_mode;
pub mod timezone;
pub mod totp;
pub mod trust_proof;
pub mod ui_captures;
pub mod update_commands;
pub mod uplink;
pub mod user_context;
pub mod version_sources;
pub mod versions;
pub mod vibe_trust;

#[cfg(all(test, feature = "full-tests"))]
#[path = "ts_rs_bindings_test.rs"]
mod ts_rs_bindings_test;

// crypto_test.rs removed 2026-07-01 — it was a strict subset of crypto.rs's
// richer inline `tests` module (roundtrip / wrong-key / base64 / parse / mask),
// adding duplicate tests with zero new coverage. The inline suite + proptest
// module in crypto.rs is the single source of truth.
