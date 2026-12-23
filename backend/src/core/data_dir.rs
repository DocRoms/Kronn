//! One data directory and one test marker for every user of the backend.
use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::path::PathBuf;

pub const CONFIG_FILE: &str = "config.toml";

/// Full path to config.toml
pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join(CONFIG_FILE))
}

/// Resolve the config directory: ~/.config/kronn/
pub fn config_dir() -> Result<PathBuf> {
    // Check env override first (Docker)
    // Absolute (KT-2273): a sandbox or a Claude rule names it from the root.
    if let Ok(dir) = crate::core::process_env::var("KRONN_DATA_DIR") {
        return Ok(std::path::absolute(&dir).unwrap_or_else(|_| PathBuf::from(dir)));
    }
    // A test that forgot KRONN_DATA_DIR must not read or touch the real install
    // (the operator secret, the encryption key, an enrolled authenticator).
    // Only the explicit mark counts for an integration binary: a server that
    // merely lives under `deps/` keeps the real directory.
    if crate::core::test_mode::on() || MARKED_TEST_BINARY.load(std::sync::atomic::Ordering::SeqCst)
    {
        return Ok(test_data_dir());
    }

    default_config_dir().context("Cannot determine config directory")
}

/// A test process's own data directory. A pid alone is reused across runs, and
/// an earlier process's leftovers would be read as this one's (KT-2306).
pub fn test_data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir().join(format!("kronn-test-data-{}-{started}", std::process::id()))
    })
    .clone()
}

/// The platform data directory an instance uses when `KRONN_DATA_DIR` is unset.
pub fn default_config_dir() -> Option<PathBuf> {
    ProjectDirs::from("com", "kronn", "kronn").map(|d| d.config_dir().to_path_buf())
}

/// Refuses a write into the real data directory from a test binary: a test
/// without `KRONN_DATA_DIR` would otherwise write into the developer's own
/// Kronn data (profiles, skills, directives). Same rule as the config.toml guard.
pub fn refuse_real_data_dir_in_tests() -> Result<(), String> {
    if crate::core::process_env::var("KRONN_DATA_DIR").is_ok() {
        return Ok(());
    }
    if in_test_binary() {
        return Err(
            "test binary attempted to write into the real Kronn data directory; set KRONN_DATA_DIR"
                .to_string(),
        );
    }
    Ok(())
}

/// Set before `main` by the integration test harness (`tests/it.rs`).
static MARKED_TEST_BINARY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Marks this process as a test binary, whatever its path: from then on a
/// write into the real data directory without `KRONN_DATA_DIR` is refused.
pub fn mark_test_binary() {
    MARKED_TEST_BINARY.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The library's test build, a marked binary, or one under Cargo's `deps/`.
pub fn in_test_binary() -> bool {
    crate::core::test_mode::on()
        || is_test_binary(
            MARKED_TEST_BINARY.load(std::sync::atomic::Ordering::SeqCst),
            std::env::current_exe().ok().as_deref(),
        )
}

/// The path alone is not enough: Cargo 1.100 builds test binaries under
/// `build/<package>/<hash>/out/`, with no `deps` in it.
fn is_test_binary(marked: bool, exe: Option<&std::path::Path>) -> bool {
    marked || exe.is_some_and(|path| path.components().any(|part| part.as_os_str() == "deps"))
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn a_marked_binary_is_a_test_binary_wherever_cargo_built_it() {
        let new_layout = std::path::Path::new("/w/target/debug/build/kronn/0a1b/out/it-2c3d");
        let old_layout = std::path::Path::new("/w/target/debug/deps/it-2c3d");
        let installed = std::path::Path::new("/usr/local/bin/kronn");
        assert!(is_test_binary(true, Some(new_layout)));
        assert!(is_test_binary(false, Some(old_layout)));
        assert!(!is_test_binary(false, Some(new_layout)));
        assert!(!is_test_binary(false, Some(installed)));
        assert!(!is_test_binary(false, None));
    }
}
