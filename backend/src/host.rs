//! Host processes, environment and filesystem access.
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

pub mod core {
    pub mod atomic_file;
    pub mod background_priority;
    pub mod build_queue;
    pub mod checkout_release;
    pub mod child_env;
    pub mod cli_args;
    pub mod cmd;
    pub mod content_hash;
    pub mod data_dir;
    pub mod desktop_port;
    pub mod dispatch_identity;
    pub mod env;
    pub mod frontend_spa;
    pub mod fs_guard;
    pub mod git_global_config;
    pub mod github_env;
    pub mod host_sleep;
    pub mod integration_drivers;
    pub mod lane_git;
    pub mod log_buffer;
    pub mod model_dir;
    pub mod network_outage;
    pub mod ollama_endpoint;
    pub mod power_guard;
    pub mod process_env;
    pub mod rooted_fd;
    pub mod rooted_io;
    #[cfg(any(test, feature = "test-support"))]
    pub mod settings_paths;
    pub mod sse_limits;
    pub mod tailscale;
    pub mod test_mode;
    pub mod timezone;
    pub mod update_commands;
    pub mod user_context;
    pub mod vibe_trust;
}

pub mod models {
    mod agent_type;
    pub use agent_type::AgentType;
}

/// The `backend/` folder: this crate's manifest sits two folders below it.
pub const BACKEND_DIR: &str = {
    let manifest = env!("CARGO_MANIFEST_DIR").as_bytes();
    let (backend, _) = manifest.split_at(manifest.len() - "/crates/host".len());
    match std::str::from_utf8(backend) {
        Ok(path) => path,
        Err(_) => panic!("the manifest folder is not UTF-8"),
    }
};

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
