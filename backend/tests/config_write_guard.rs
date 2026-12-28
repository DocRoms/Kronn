// Proof test for the runtime write guard: an integration test that FORGOT
// isolate_config_dir() must be refused, not silently clobber the real config.
// Serial: the test below restores KRONN_DATA_DIR, which would let this save pass.
#[tokio::test]
#[serial_test::serial]
async fn unisolated_config_write_is_refused() {
    if crate::own_process::delegated(module_path!(), "unisolated_config_write_is_refused") {
        return;
    }
    // Deliberately NO isolate_config_dir() and KRONN_DATA_DIR cleared.
    kronn::core::child_env::remove_var("KRONN_DATA_DIR");
    let cfg = kronn::core::config::default_config();
    let err = kronn::core::config::save(&cfg)
        .await
        .expect_err("write from an unisolated test binary must be refused");
    assert!(err.to_string().contains("isolate_config_dir"), "{err}");
}

// A marked integration binary without KRONN_DATA_DIR reads a scratch directory
// of its own: an authenticator enrolled on the developer's machine once made a
// test ask for a strong confirmation that CI never asks for.
#[test]
#[serial_test::serial]
fn an_integration_binary_never_reads_the_real_data_directory() {
    if crate::own_process::delegated(
        module_path!(),
        "an_integration_binary_never_reads_the_real_data_directory",
    ) {
        return;
    }
    let previous = kronn::core::child_env::var_os("KRONN_DATA_DIR");
    kronn::core::child_env::remove_var("KRONN_DATA_DIR");
    let dir = kronn::core::config::config_dir();
    if let Some(value) = previous {
        kronn::core::child_env::set_var("KRONN_DATA_DIR", value);
    }
    let dir = dir.unwrap();
    assert_eq!(dir, kronn::core::config::test_data_dir());
    assert!(dir.starts_with(std::env::temp_dir()));
    assert_ne!(Some(dir), kronn::core::config::default_config_dir());
}
