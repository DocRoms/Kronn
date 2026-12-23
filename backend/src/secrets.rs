//! Credential protection, redaction and outbound request checks.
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

pub use kronn_models::models;
pub mod api {

    pub mod gravatar;
}
pub mod core {
    pub use kronn_models::core::*;
    pub mod config_copies;
    pub mod config_key;
    pub mod content_memo;
    pub mod crypto;
    pub mod durable_file;
    pub mod embed_origins;
    pub mod keyvault;
    pub mod listen_guard;
    pub mod oauth2_cache;
    pub mod recovery;
    pub mod safe_http;
    pub mod secret_scrub;
    pub mod strong_confirm;
    pub mod strong_window;
    pub mod totp;
    pub mod trust_proof;
    pub mod uplink;
}
pub mod workflows {

    pub mod api_call_ratelimit;
    pub mod api_call_security;
    pub mod tracker;
}

pub use kronn_host::BACKEND_DIR;
pub use kronn_models::debug_without_secrets;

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
