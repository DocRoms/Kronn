use anyhow::{Context, Result};
use directories::ProjectDirs;
use std::path::PathBuf;
use tokio::fs;

use super::config_copies;

use crate::models::{
    AgentConfig, AgentsConfig, ApiKey, AppConfig, ModelTier, ScanConfig, ServerConfig, TokensConfig,
};

const CONFIG_FILE: &str = "config.toml";
const DEFAULT_PORT: u16 = 3140;

/// Resolve the config directory: ~/.config/kronn/
pub fn config_dir() -> Result<PathBuf> {
    // Check env override first (Docker)
    // Absolute (KT-2273): a sandbox or a Claude rule names it from the root.
    if let Ok(dir) = crate::core::child_env::var("KRONN_DATA_DIR") {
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
    if crate::core::child_env::var("KRONN_DATA_DIR").is_ok() {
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

/// The agent's full-access setting as saved in config.toml, read without any
/// other effect. Absent, unreadable or not `true`: `false`.
pub fn saved_full_access(agent: &crate::models::AgentType) -> bool {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            // A test states the setting per thread; KRONN_DATA_DIR is process-wide
            // and other tests change it concurrently.
            test_saved_access::get(agent).unwrap_or(false)
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        let Ok(path) = config_path() else {
            return false;
        };
        saved_full_access_in(&std::fs::read_to_string(path).unwrap_or_default(), agent)
    }
}

/// What a launch of `agent` really runs with now: its saved setting, and Codex
/// unsandboxed inside the container (`AgentsConfig::effective_full_access`).
pub fn saved_effective_full_access(agent: &crate::models::AgentType) -> bool {
    AgentsConfig::effective_full_access_of(
        agent,
        saved_full_access(agent),
        crate::core::env::is_docker(),
    )
    .0
}

/// Whether a native ACP agent is enabled in config.toml (KT-2103): its own
/// `native_enabled`, or the full-access switch it ran under before the enable
/// existed, so no agent loses or gains its place. Read without any other effect.
pub fn saved_native_enabled(agent: &crate::models::AgentType) -> bool {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            // A test that states the enable decides; one that states only the
            // legacy switch is a migrated agent.
            test_native_enabled::get(agent)
                .or_else(|| test_saved_access::get(agent))
                .unwrap_or(false)
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        let Ok(path) = config_path() else {
            return false;
        };
        saved_native_enabled_in(&std::fs::read_to_string(path).unwrap_or_default(), agent)
    }
}

/// KT-1367 — whether config.toml names a decision model for Decide steps
/// (`agents.model_tiers.ollama.decision`), read without any other effect.
pub fn saved_decision_model() -> bool {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            test_saved_decision::get()
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        let Ok(path) = config_path() else {
            return false;
        };
        saved_decision_model_in(&std::fs::read_to_string(path).unwrap_or_default())
    }
}

pub fn saved_decision_model_in(raw: &str) -> bool {
    raw.parse::<toml::Table>()
        .ok()
        .and_then(|table| {
            table
                .get("agents")?
                .get("model_tiers")?
                .get("ollama")?
                .get("decision")?
                .as_str()
                .map(|model| !model.trim().is_empty())
        })
        .unwrap_or(false)
}

/// The saved decision model a test states, per thread.
#[cfg(any(test, feature = "test-support"))]
pub mod test_saved_decision {
    use std::cell::Cell;

    thread_local! {
        static SAVED: Cell<bool> = const { Cell::new(false) };
    }

    /// Restores the previous value when dropped.
    pub struct SavedDecision(bool);

    impl Drop for SavedDecision {
        fn drop(&mut self) {
            SAVED.with(|saved| saved.set(self.0));
        }
    }

    pub fn set(value: bool) -> SavedDecision {
        SavedDecision(SAVED.with(|saved| saved.replace(value)))
    }

    pub fn get() -> bool {
        SAVED.with(Cell::get)
    }
}

/// The saved full-access setting a test states, per thread (each tokio test
/// runs on its own thread).
#[cfg(any(test, feature = "test-support"))]
pub mod test_saved_access {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static SAVED: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    }

    /// Restores the previous value when dropped.
    pub struct SavedAccess(String, Option<bool>);

    impl Drop for SavedAccess {
        fn drop(&mut self) {
            SAVED.with(|saved| match self.1 {
                Some(value) => saved.borrow_mut().insert(self.0.clone(), value),
                None => saved.borrow_mut().remove(&self.0),
            });
        }
    }

    pub fn set(agent: &crate::models::AgentType, value: bool) -> SavedAccess {
        let key = format!("{agent:?}");
        let previous = SAVED.with(|saved| saved.borrow_mut().insert(key.clone(), value));
        SavedAccess(key, previous)
    }

    pub fn get(agent: &crate::models::AgentType) -> Option<bool> {
        SAVED.with(|saved| saved.borrow().get(&format!("{agent:?}")).copied())
    }
}

/// The native-agent enable a test states, per thread.
#[cfg(any(test, feature = "test-support"))]
pub mod test_native_enabled {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static SAVED: RefCell<HashMap<String, bool>> = RefCell::new(HashMap::new());
    }

    /// Restores the previous value when dropped.
    pub struct SavedEnable(String, Option<bool>);

    impl Drop for SavedEnable {
        fn drop(&mut self) {
            SAVED.with(|saved| match self.1 {
                Some(value) => saved.borrow_mut().insert(self.0.clone(), value),
                None => saved.borrow_mut().remove(&self.0),
            });
        }
    }

    pub fn set(agent: &crate::models::AgentType, value: bool) -> SavedEnable {
        let key = format!("{agent:?}");
        let previous = SAVED.with(|saved| saved.borrow_mut().insert(key.clone(), value));
        SavedEnable(key, previous)
    }

    pub fn get(agent: &crate::models::AgentType) -> Option<bool> {
        SAVED.with(|saved| saved.borrow().get(&format!("{agent:?}")).copied())
    }
}

/// The saved UI language a test states, per thread (English otherwise).
#[cfg(any(test, feature = "test-support"))]
pub mod test_ui_language {
    use std::cell::RefCell;

    thread_local! {
        static SAVED: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    /// Restores the previous value when dropped.
    pub struct SavedLanguage(Option<String>);

    impl Drop for SavedLanguage {
        fn drop(&mut self) {
            SAVED.with(|saved| *saved.borrow_mut() = self.0.take());
        }
    }

    pub fn set(language: &str) -> SavedLanguage {
        SavedLanguage(SAVED.with(|saved| saved.borrow_mut().replace(language.into())))
    }

    pub fn get() -> Option<String> {
        SAVED.with(|saved| saved.borrow().clone())
    }
}

/// Points `KRONN_DATA_DIR` at a fresh directory for one test, restoring the
/// previous value when dropped. Process-wide: the test must be `#[serial]`.
#[cfg(any(test, feature = "test-support"))]
pub struct TestDataDir {
    _dir: tempfile::TempDir,
    previous: Option<std::ffi::OsString>,
}

#[cfg(any(test, feature = "test-support"))]
impl TestDataDir {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("scratch data dir");
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", dir.path());
        Self {
            _dir: dir,
            previous,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for TestDataDir {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }
}

fn agent_config_key(agent: &crate::models::AgentType) -> Option<&'static str> {
    use crate::models::AgentType;
    Some(match agent {
        AgentType::ClaudeCode => "claude_code",
        AgentType::Codex => "codex",
        AgentType::OpenCode => "open_code",
        AgentType::GeminiCli => "gemini_cli",
        AgentType::Kiro => "kiro",
        AgentType::Vibe => "vibe",
        AgentType::CopilotCli => "copilot_cli",
        AgentType::Ollama => "ollama",
        AgentType::LiteLlm => "lite_llm",
        AgentType::Nvidia => "nvidia",
        AgentType::Custom => return None,
    })
}

fn saved_agent_flag(content: &str, agent: &crate::models::AgentType, flag: &str) -> bool {
    let Some(key) = agent_config_key(agent) else {
        return false;
    };
    content
        .parse::<toml::Table>()
        .ok()
        .and_then(|table| table.get("agents")?.get(key)?.get(flag)?.as_bool())
        .unwrap_or(false)
}

pub fn saved_full_access_in(content: &str, agent: &crate::models::AgentType) -> bool {
    saved_agent_flag(content, agent, "full_access")
}

/// [`saved_native_enabled`] over a config's text: enabled by its own flag, or
/// by the full-access switch an agent already had.
pub fn saved_native_enabled_in(content: &str, agent: &crate::models::AgentType) -> bool {
    saved_agent_flag(content, agent, "native_enabled") || saved_full_access_in(content, agent)
}

/// `server.max_prompt_bytes` as saved in config.toml, read without any other
/// effect. Absent, unreadable or not a non-negative integer: `None`. A test
/// never reads the developer's file.
pub fn saved_max_prompt_bytes() -> Option<usize> {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            None
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        saved_max_prompt_bytes_in(&std::fs::read_to_string(config_path().ok()?).ok()?)
    }
}

/// KT-2451 — the UI language saved in config.toml, for a refusal a route with no
/// `AppState` shows (a workflow step). A test reads English, never the file.
pub fn saved_ui_language() -> String {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(language) = test_ui_language::get() {
            return language;
        }
        return "en".into();
    }
    config_path().map_or_else(
        |_| crate::models::setup::default_ui_language(),
        |path| saved_ui_language_at(&path),
    )
}

/// [`saved_ui_language`] from the config file at `path`; the interface's
/// default when the file or its key is missing.
pub fn saved_ui_language_at(path: &std::path::Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| saved_ui_language_in(&content))
        .unwrap_or_else(crate::models::setup::default_ui_language)
}

pub fn saved_ui_language_in(content: &str) -> Option<String> {
    let table = content.parse::<toml::Table>().ok()?;
    Some(table.get("ui_language")?.as_str()?.to_string())
}

#[cfg_attr(any(test, feature = "test-support"), allow(dead_code))]
pub fn saved_max_prompt_bytes_in(content: &str) -> Option<usize> {
    let bytes = content
        .parse::<toml::Table>()
        .ok()?
        .get("server")?
        .get("max_prompt_bytes")?
        .as_integer()?;
    usize::try_from(bytes).ok()
}

/// KT-2037 — `server.agent_global_timeout_min` and its local-agent twin as saved
/// in config.toml, for a caller that holds no `AppState`. A key that is absent
/// or unreadable gives its default; a test never reads the developer's file.
pub fn saved_agent_global_timeouts() -> (u32, u32) {
    if crate::core::test_mode::on() {
        return saved_agent_global_timeouts_in("");
    }
    let content = config_path()
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    saved_agent_global_timeouts_in(&content)
}

/// `(hosted, local)` minutes read from the text of a config.toml.
pub fn saved_agent_global_timeouts_in(content: &str) -> (u32, u32) {
    let table = content.parse::<toml::Table>().ok();
    let minutes = |key: &str, default: u32| {
        table
            .as_ref()
            .and_then(|table| table.get("server")?.get(key)?.as_integer())
            .and_then(|minutes| u32::try_from(minutes).ok())
            .unwrap_or(default)
    };
    (
        minutes(
            "agent_global_timeout_min",
            crate::models::DEFAULT_AGENT_GLOBAL_TIMEOUT_MIN,
        ),
        minutes(
            "local_agent_global_timeout_min",
            crate::models::DEFAULT_LOCAL_AGENT_GLOBAL_TIMEOUT_MIN,
        ),
    )
}

/// Full path to config.toml
pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join(CONFIG_FILE))
}

/// Per data directory, the key `config.toml` must still carry. `encryption_secret`
/// is never serialized from the struct; the reconciler decides here whether the
/// file keeps a copy (no vault holds the key yet) or drops it.
static DISK_KEYS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, String>>,
> = std::sync::LazyLock::new(Default::default);

fn disk_keys() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, String>> {
    DISK_KEYS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Keep `key` in `dir`'s config.toml on every save.
pub fn retain_disk_key(dir: &std::path::Path, key: &str) {
    disk_keys().insert(dir.to_path_buf(), key.to_string());
}

/// Stop writing the key to `dir`'s config.toml. Returns whether one was kept.
pub fn release_disk_key(dir: &std::path::Path) -> bool {
    disk_keys().remove(dir).is_some()
}

pub fn retained_disk_key(dir: &std::path::Path) -> Option<String> {
    disk_keys().get(dir).cloned()
}

/// Per data directory, the values config.toml held that this build cannot
/// represent (KT-1513): an unknown enum variant, a key it has no field for.
/// Every save writes them back where the config does not hold the place.
static PRESERVED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, super::config_salvage::Kept>>,
> = std::sync::LazyLock::new(Default::default);

fn preserve(dir: &std::path::Path, values: super::config_salvage::Kept) {
    let mut all = PRESERVED.lock().unwrap_or_else(|p| p.into_inner());
    if values.is_empty() {
        all.remove(dir);
    } else {
        all.insert(dir.to_path_buf(), values);
    }
}

fn preserved(dir: &std::path::Path) -> super::config_salvage::Kept {
    PRESERVED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(dir)
        .cloned()
        .unwrap_or_default()
}

/// What a save of `config` in `dir` still has to write back of what this build
/// could not read. A value the file no longer holds (removed by hand since the
/// load) or the user set or cleared since is theirs: it is dropped for good.
fn settle(
    config: &AppConfig,
    dir: &std::path::Path,
    strip_credentials: bool,
) -> Result<super::config_salvage::Kept> {
    let kept = preserved(dir);
    if kept.is_empty() {
        return Ok(kept);
    }
    let on_disk = std::fs::read_to_string(dir.join(CONFIG_FILE))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok());
    let seen = match &on_disk {
        Some(file) => super::config_salvage::drop_gone(&kept, file, strip_credentials),
        // Missing or unreadable: nothing to compare with.
        None => kept.clone(),
    };
    // Judged on the config itself, credentials included.
    let current = toml::Table::try_from(config).context("Failed to serialize config")?;
    let still = super::config_salvage::prune(&seen, &current);
    if still.entries.len() != kept.entries.len() || still.sheltered.len() != kept.sheltered.len() {
        preserve(dir, still.clone());
    }
    Ok(still)
}

/// The TOML written for `config` in `dir`. Credentials are left out once the
/// encrypted store holds them (`strip_credentials`).
pub fn disk_toml(
    config: &AppConfig,
    dir: &std::path::Path,
    strip_credentials: bool,
) -> Result<String> {
    let stripped;
    let source = if strip_credentials || config.server.auth_token_session_only {
        let mut disk = config.clone();
        disk.server.auth_token = None;
        if strip_credentials {
            disk.tokens.keys.clear();
        }
        stripped = disk;
        &stripped
    } else {
        config
    };
    let still = settle(config, dir, strip_credentials)?;
    let body = if still.is_empty() {
        toml::to_string_pretty(source).context("Failed to serialize config")?
    } else {
        let mut table = toml::Table::try_from(source).context("Failed to serialize config")?;
        super::config_salvage::restore(&mut table, &still.entries, strip_credentials);
        // After the restoration: nothing it brought back can undo the strip.
        super::config_salvage::strip(
            &mut table,
            strip_credentials,
            config.server.auth_token_session_only,
        );
        toml::to_string_pretty(&table).context("Failed to serialize config")?
    };
    Ok(match retained_disk_key(dir) {
        // A top-level key before any table header is valid TOML.
        Some(key) => format!("encryption_secret = {}\n{body}", toml::Value::String(key)),
        None => body,
    })
}

/// Keep the credentials this build could not read in the encrypted shelter
/// before `config.toml` stops carrying them: written first, so a failure
/// leaves the previous file untouched and nothing is lost.
fn shelter_for_save(config: &AppConfig, dir: &std::path::Path) -> Result<()> {
    let wanted = super::config_salvage::to_shelter(&settle(config, dir, true)?);
    match config
        .encryption_secret
        .as_deref()
        .filter(|k| !k.is_empty())
    {
        Some(key) => super::config_salvage::write_shelter(dir, key, &wanted),
        None if wanted.is_empty() => Ok(()),
        None => anyhow::bail!(
            "the encryption key is locked: the credentials config.toml held that this \
             Kronn could not read cannot be kept encrypted"
        ),
    }
}

/// At the boot, once the key is known and the credentials are in `config`: take
/// in what the shelter holds, and rebase the preserved values on the config as
/// the boot leaves it (a credential the store filled in is not a change by the
/// user). A shelter this key cannot open is left for the next save to set aside.
pub fn adopt_shelter(dir: &std::path::Path, key: &str, config: &AppConfig) {
    let kept = preserved(dir);
    let held = match super::config_salvage::read_shelter(dir, key) {
        Ok(held) => held,
        Err(e) => {
            tracing::warn!("{}: {e:#}", super::config_salvage::SHELTER_FILENAME);
            Vec::new()
        }
    };
    if kept.is_empty() && held.is_empty() {
        return;
    }
    let Ok(baseline) = toml::Table::try_from(config) else {
        return;
    };
    if !held.is_empty() {
        tracing::info!(
            "config: {} value(s) this Kronn could not read are kept encrypted in {}",
            held.len(),
            super::config_salvage::SHELTER_FILENAME
        );
    }
    preserve(dir, super::config_salvage::adopt(&kept, held, baseline));
}

/// Load config from disk, or return None if first run
pub async fn load() -> Result<Option<AppConfig>> {
    let path = config_path()?;

    if !path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&path)
        .await
        .context("Failed to read config file")?;
    let dir = config_dir()?;
    if let Some(key) = key_only_file(&content).ok().flatten() {
        // Left by a reset that had to keep the key: first run, with that key.
        if let Some(key) = key.as_deref() {
            retain_disk_key(&dir, key);
        }
        preserve(&dir, Default::default());
        let mut config = default_config_without_key();
        config.encryption_secret = key;
        return Ok(Some(config));
    }

    let table = content.parse::<toml::Table>().ok();
    let reading = table.as_ref().and_then(super::config_salvage::read);
    let mut needs_save = false;
    let mut config = match reading {
        // Readable, possibly minus values this build does not know (KT-1513):
        // every other setting loads, and the file keeps what was left out.
        Some(reading) if !reading.key_unreadable => {
            if let Some(notice) = reading.notice() {
                tracing::warn!("config.toml: {notice}");
                record_set_aside(&dir, notice);
            }
            preserve(&dir, reading.kept);
            reading.config
        }
        reading => match toml::from_str::<AppConfig>(&content) {
            Ok(config) => {
                preserve(&dir, Default::default());
                config
            }
            Err(schema_error) => {
                // Not a config Kronn can read (invalid TOML, an unreadable
                // key, a foreign file): keep it aside untouched, salvage its
                // key and every section that still reads, and tell the user
                // (wizard / Settings).
                let cause = if table.is_none() {
                    "it is not valid TOML"
                } else if reading.is_some() {
                    "its encryption key could not be read"
                } else {
                    "it is valid TOML but not a configuration this Kronn understands"
                };
                let aside = set_aside_unreadable_config(&dir, &path)?;
                let schema_error = super::redact::toml_error_summary(&content, &schema_error);
                // How the notices name what became of the file.
                let kept = aside.describe();
                let key = salvage_key_line(&content);
                // Only a real 32-byte key counts as recovered.
                let key_ok = key
                    .as_deref()
                    .is_some_and(|k| crate::core::crypto::canonical_secret(k).is_ok());
                let parseable = table.is_some();
                let mentions_credentials =
                    crate::core::credential_store::toml_holds_credentials(&content);
                let key_sentence = if key_ok {
                    "The encryption key it held was recovered."
                } else {
                    "No valid encryption key could be read from it; the key is looked for in the \
                     other key stores and backups."
                };
                let credentials_sentence = |mentions: bool| match (&aside, mentions) {
                    (config_copies::Aside::Sealed(name), true) => format!(
                        " {name} {} credentials, encrypted with the encryption key: delete it \
                         once you have checked them.",
                        if parseable { "holds" } else { "may hold" }
                    ),
                    (config_copies::Aside::KeptAsIs(name), true) => format!(
                        " {name} {} credentials in clear (readable only by you): delete it once \
                         you have checked it and its encryption key line.",
                        if parseable { "holds" } else { "may hold" }
                    ),
                    (config_copies::Aside::Deferred(name), true) => format!(
                        " {name} {} credentials in clear until it is encrypted at the next start: \
                         restart once the encryption key can be read.",
                        if parseable { "holds" } else { "may hold" }
                    ),
                    _ => String::new(),
                };
                // The readable sections of a broken file, read as any other.
                let salvaged = reading.or_else(|| {
                    let text = super::config_salvage::salvage_sections(&content)?;
                    super::config_salvage::read(&text.parse::<toml::Table>().ok()?)
                });
                let Some(salvaged) = salvaged else {
                    let mut config = default_config_without_key();
                    // A parseable file's credentials join the credential boot (the file wins).
                    let recovered = salvage_credentials(&content, &mut config);
                    tracing::error!(
                        "config.toml {kept}: {cause} ({schema_error}). Kronn \
                         starts as a first run{}; {recovered} credential(s) recovered from it",
                        if key_ok { " with the key it held" } else { "" }
                    );
                    let mut notice = format!(
                        "config.toml could not be read ({cause}) and {kept}. \
                         {key_sentence} The settings start over."
                    );
                    if recovered > 0 {
                        notice.push_str(&format!(
                            " {recovered} credential(s) were recovered from it."
                        ));
                    }
                    notice.push_str(&credentials_sentence(recovered > 0 || mentions_credentials));
                    record_set_aside(&dir, notice);
                    preserve(&dir, Default::default());
                    if let Some(key) = key.as_deref() {
                        retain_disk_key(&dir, key);
                    }
                    config.encryption_secret = key;
                    return Ok(Some(config));
                };
                tracing::error!(
                    "config.toml {kept}: {cause} ({schema_error}). Kronn kept \
                     the settings that could be read{}",
                    if key_ok { " and the key it held" } else { "" }
                );
                let mut notice = format!(
                    "config.toml could not be read ({cause}) and {kept}. \
                     {key_sentence} The settings that could be read were recovered; the others \
                     start over."
                );
                if let Some(detail) = salvaged.notice() {
                    notice.push(' ');
                    notice.push_str(&detail);
                }
                notice.push_str(&credentials_sentence(
                    !salvaged.config.tokens.keys.is_empty() || mentions_credentials,
                ));
                record_set_aside(&dir, notice);
                preserve(&dir, salvaged.kept);
                if let Some(key) = key.as_deref() {
                    retain_disk_key(&dir, key);
                }
                let mut config = salvaged.config;
                config.encryption_secret = key;
                // The aside copy is the only one: write the recovered
                // settings back now, not at the next save.
                needs_save = true;
                config
            }
        },
    };
    if let Some(key) = config
        .encryption_secret
        .as_deref()
        .filter(|k| !k.is_empty())
    {
        // Kept verbatim until the reconciler proves a vault holds it.
        retain_disk_key(&dir, key);
    }

    // The encryption key is intentionally NOT (re)generated here. `load()` runs
    // BEFORE the DB is open, so it cannot tell whether encrypted rows already
    // exist — minting a key at this point is exactly what orphaned every secret
    // in the 2026-06-30 incident. The key is resolved AFTER DB open by the
    // DB-aware reconciler (env → keychain → sidecar → this legacy field), which
    // only mints on a genuinely empty install. `encryption_secret` is left as
    // read from disk (possibly None) and preserved verbatim on any re-save.
    //
    // A missing auth token is not generated here either: since KT-1007 it
    // lives in the encrypted credential store, which `credential_store::boot`
    // reads after the DB opens and only then mints a token if none exists.

    // Migrate legacy single-key fields to multi-key system
    if config.tokens.keys.is_empty() {
        let legacy_keys: Vec<(&str, &Option<String>)> = vec![
            ("anthropic", &config.tokens.anthropic),
            ("openai", &config.tokens.openai),
            ("google", &config.tokens.google),
        ];
        for (provider, key_opt) in legacy_keys {
            if let Some(ref val) = key_opt {
                config.tokens.keys.push(ApiKey {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: "Personal API Key".into(),
                    provider: provider.into(),
                    value: val.clone(),
                    active: true,
                });
            }
        }
        if !config.tokens.keys.is_empty() {
            // Clear legacy fields (skip_serializing prevents them from being written)
            config.tokens.anthropic = None;
            config.tokens.openai = None;
            config.tokens.google = None;
            needs_save = true;
            tracing::info!(
                "Migrated {} legacy API key(s) to multi-key format",
                config.tokens.keys.len()
            );
        }
    }

    // KT-1693 — the agent-level fallback chain of 0.15.3 moves onto the text
    // mode rows; nothing configured is lost, and the legacy field is not written.
    let mut migrated = false;
    for migration in inventory::iter::<crate::core::uplink::ConfigMigration> {
        migrated |= (migration.0)(&mut config);
    }
    if migrated {
        needs_save = true;
        tracing::info!("Migrated the agent fallback chains onto the per-mode fallback rows");
    }

    // KT-2103 — a native agent already running under its full-access switch is
    // enabled: nothing silently stops working.
    if config.agents.enable_native_agents_with_full_access() {
        needs_save = true;
    }

    if needs_save {
        // Before the boot migration: the credential store is not armed yet, so
        // the file keeps whatever credentials it had.
        let updated = disk_toml(&config, &dir, false)?;
        // Same atomic temp+fsync+rename path as save() — a plain fs::write
        // here could truncate-then-fail and lose the encryption_secret
        // (2026-06-30 incident class).
        persist_atomic(dir, path, updated).await?;
    }

    Ok(Some(config))
}

/// Save config to disk.
///
/// On Unix the config directory and `config.toml` file are tightened to
/// `0700`/`0600` so other users on the host cannot read the auth token,
/// encryption secret, or stored API keys. On Windows we rely on the standard
/// per-user `%APPDATA%` ACLs (no chmod equivalent — Windows ACLs already
/// restrict the user profile dir to its owner).
pub async fn save(config: &AppConfig) -> Result<()> {
    let dir = config_dir()?;
    fs::create_dir_all(&dir).await?;
    restrict_permissions(&dir, true).await;

    // Credentials go to the encrypted store first; a failure there leaves the
    // previous config.toml untouched.
    let credentials_stored = super::credential_store::sync_for_save(&dir, config).await?;
    if credentials_stored {
        shelter_for_save(config, &dir)?;
    }
    let content = disk_toml(config, &dir, credentials_stored)?;
    let path = config_path()?;

    persist_atomic(dir, path.clone(), content).await?;

    // KT-373 — republish what the running process reads directly rather than
    // through the config on every use. Doing it here instead of at each of the
    // half-dozen save sites means a new one cannot forget: persisting a
    // threshold and applying it are the same action.
    crate::core::disk_usage::set_disk_policy(
        config.server.disk_launch_min_free_gib,
        config.server.disk_sweep_idle_hours,
    );
    crate::core::disk_usage::set_stalled_build_days(config.server.disk_stalled_build_days);
    crate::core::disk_usage::set_step_output_max_kib(config.server.run_step_output_max_kib);
    // KT-1633 — Settings > Workers: background priority of the workers' processes.
    crate::core::background_priority::set_enabled(config.workers.background_priority);
    for applied in inventory::iter::<crate::core::uplink::ConfigApplied> {
        (applied.0)(config);
    }

    tracing::info!("Config saved to {}", path.display());
    Ok(())
}

/// Atomic write on a blocking thread: fully-written temp (0600) → fsync →
/// rename over the target (atomic on one filesystem) → fsync the dir. A crash
/// or a concurrent reader never sees a half-written config, so the key/token
/// fields can't be lost to a torn write. Replaces the old `fs::write`, which
/// could truncate-then-fail and leave a corrupt config. Shared by `save()`
/// and the migration re-save in `load()`.
async fn persist_atomic(dir: PathBuf, path: PathBuf, content: String) -> Result<()> {
    // Write chokepoint guard: a test writing config without KRONN_DATA_DIR
    // clobbers the developer's REAL config.toml (a full `cargo test` wiped
    // pseudo/avatar/model-tiers on the host, 2026-07-13). Two layers because
    // integration binaries compile this lib WITHOUT cfg(test): the runtime
    // check is `in_test_binary` (the harness marks itself), never true for
    // `cargo run` or installed binaries. Reads stay free; only the
    // destructive act is fenced.
    if crate::core::child_env::var("KRONN_DATA_DIR").is_err() && crate::core::test_mode::on() {
        panic!("test attempted to WRITE the real config.toml — set KRONN_DATA_DIR (tempdir) in this test");
    }
    if crate::core::child_env::var("KRONN_DATA_DIR").is_err() && in_test_binary() {
        anyhow::bail!(
            "test binary attempted to WRITE the real config.toml — call isolate_config_dir() \
             (set KRONN_DATA_DIR to a tempdir) in this integration test"
        );
    }
    tokio::task::spawn_blocking(move || write_config_atomic(&dir, &path, content.as_bytes()))
        .await
        .context("config write task panicked")?
        .context("atomic config write failed")?;
    Ok(())
}

/// Sequence counter so concurrent `save()` calls in one process use distinct
/// temp filenames (a shared temp name would let one writer's rename yank the
/// other's temp out from under it).
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Atomically persist `content` to `path` inside the already-existing `dir`:
/// write a sibling temp file, tighten it to `0600`, fsync it, then rename over
/// the target and fsync the directory so the rename itself is durable. On any
/// failure the pre-existing `path` is left untouched and the temp is removed.
fn write_config_atomic(
    dir: &std::path::Path,
    path: &std::path::Path,
    content: &[u8],
) -> std::io::Result<()> {
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{}.{}.{}.tmp",
        CONFIG_FILE,
        std::process::id(),
        seq
    ));
    // Owner-only from creation, never through a planted symlink, and removed
    // when the write or fsync fails.
    let _ = dir;
    super::keyvault::write_private_atomic(&tmp, path, content)
}

/// Acquire an exclusive advisory lock on the data dir so exactly ONE backend
/// runs against a given `config_dir()`. Prevents two instances (a stale
/// process, or P2P peers sharing a synced dir) from racing on config.toml / the
/// key / the DB. Hold the returned handle for the process lifetime; dropping it
/// releases the lock.
pub fn acquire_data_dir_lock() -> Result<std::fs::File> {
    let dir = config_dir()?;
    acquire_lock_in(&dir)
}

pub fn acquire_lock_in(dir: &std::path::Path) -> Result<std::fs::File> {
    #[cfg(not(windows))]
    use fs2::FileExt;
    #[cfg(windows)]
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::create_dir_all(dir)?;
    let lock_path = dir.join(".kronn.lock");
    let mut options = std::fs::OpenOptions::new();
    options
        .create(true)
        // Pure lock file — its (empty) content is irrelevant, only the flock
        // matters. Explicit no-truncate keeps clippy's suspicious-open-options
        // happy without implying we ever write to it.
        .truncate(false)
        .write(true);
    #[cfg(windows)]
    options.share_mode(0);
    let f = options
        .open(&lock_path)
        .with_context(|| format!("open data-dir lock {}", lock_path.display()))?;
    #[cfg(not(windows))]
    f.try_lock_exclusive().map_err(|e| {
        anyhow::anyhow!(
            "another Kronn instance is already running against this data directory \
             ({}). Only one backend may use it at a time.\n\
             \u{2192} Stop the other one first:\n\
             \u{2022}  Docker:  kronn stop\n\
             \u{2022}  native:  ./kronn stop\n\
             then start Kronn again. (lock: {e})",
            dir.display()
        )
    })?;
    Ok(f)
}

/// Duplicate the backend lock for a child which may outlive this process.
///
/// A spawned Git process can survive an ungraceful backend exit.  Keeping this
/// descriptor open across `exec` means the replacement backend cannot acquire
/// the data-directory lock and therefore cannot reap that Git operation's
/// commit lease while Git (or one of its hooks) is still alive.
#[cfg(unix)]
pub fn inherit_data_dir_lock_for_child(lock: &std::fs::File) -> Result<std::fs::File> {
    lock.try_clone()
        .context("duplicate data-directory lock for Git child")
}

/// Make only this command inherit `lock`.
///
/// The duplicate remains `FD_CLOEXEC` in the parent. `pre_exec` runs after
/// `fork`, so clearing the flag there cannot leak the lock into an unrelated
/// command spawned concurrently by another backend thread.
#[cfg(unix)]
pub fn inherit_data_dir_lock_on_command(command: &mut std::process::Command, lock: &std::fs::File) {
    use std::os::{fd::AsRawFd, unix::process::CommandExt};

    let fd = lock.as_raw_fd();
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(windows)]
pub fn inherit_data_dir_lock_for_child(lock: &std::fs::File) -> Result<std::fs::File> {
    lock.try_clone()
        .context("duplicate exclusive data-directory handle for Git child")
}

/// Pass the lock to exactly this Windows child through its standard-handle
/// inheritance list. `std::process` prepares an invocation-local inheritable
/// duplicate for `Stdio`; the parent lock handle itself never becomes globally
/// inheritable, so concurrent children cannot retain it.
#[cfg(windows)]
pub fn inherit_data_dir_lock_on_command(
    command: &mut std::process::Command,
    lock: &std::fs::File,
) -> Result<()> {
    let child_standard_handle = lock
        .try_clone()
        .context("duplicate data-directory lock as Git child standard handle")?;
    command.stdin(std::process::Stdio::from(child_standard_handle));
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn inherit_data_dir_lock_for_child(_: &std::fs::File) -> Result<std::fs::File> {
    anyhow::bail!("this platform cannot safely inherit the data-directory lock into Git")
}

/// Restrict a path to owner-only access on Unix; no-op on Windows.
async fn restrict_permissions(path: &std::path::Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_dir { 0o700 } else { 0o600 };
        if let Err(e) = fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).await {
            tracing::warn!("Failed to chmod {} to {:o}: {}", path.display(), mode, e);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, is_dir); // suppress unused warning
    }
}

/// Create default config (used during setup wizard)
/// Mirror an operator-set `KRONN_AUTH_TOKEN` into the config the auth
/// middleware reads, and enable auth: setting it is asking for auth. The
/// caller removes the variable from the process environment, so no child
/// process inherits the admin token (KT-1006).
/// Read an operator-set `KRONN_AUTH_TOKEN` and remove it from this process's
/// environment, so no child can inherit the admin token (KT-1006).
pub fn take_env_auth_token() -> Option<String> {
    let token = crate::core::child_env::var("KRONN_AUTH_TOKEN").ok();
    crate::core::child_env::remove_var("KRONN_AUTH_TOKEN");
    let token = token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    *TAKEN_ENV_AUTH_TOKEN
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = token.clone();
    token
}

/// The token taken by [`take_env_auth_token`], kept in memory only so the
/// desktop self-restart can hand it back (it may be the session's only token).
static TAKEN_ENV_AUTH_TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn taken_env_auth_token() -> Option<String> {
    TAKEN_ENV_AUTH_TOKEN
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// The warnings to log once tracing runs when the admin token or the key
/// was pinned through the environment: the exec-time environment block
/// keeps the value readable by same-user processes for the process lifetime.
pub fn env_secret_warnings(token_from_env: bool, key_from_env: bool) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    if token_from_env {
        warnings.push(
            "KRONN_AUTH_TOKEN came from the environment: the process's original environment block keeps it readable by same-user processes (/proc/<pid>/environ, ps eww). Prefer config.toml.",
        );
    }
    if key_from_env {
        warnings.push(
            "KRONN_ENCRYPTION_KEK came from the environment: the process's original environment block keeps it readable by same-user processes (/proc/<pid>/environ, ps eww). Prefer the keychain or the data-directory key file.",
        );
    }
    warnings
}

/// Log [`env_secret_warnings`] for this process.
pub fn warn_secrets_taken_from_env(token_from_env: bool) {
    for warning in env_secret_warnings(
        token_from_env,
        crate::core::keyvault::key_override_taken_from_env(),
    ) {
        tracing::warn!("{warning}");
    }
}

pub fn adopt_env_auth_token(server: &mut ServerConfig, env_token: Option<String>) {
    let Some(token) = env_token.filter(|token| !token.is_empty()) else {
        return;
    };
    match &server.auth_token {
        None => server.auth_token = Some(token),
        Some(configured) if *configured != token => tracing::warn!(
            "KRONN_AUTH_TOKEN env differs from the token in config.toml; the API \
             validates the CONFIG token. Align them (unset the env var, or clear \
             server.auth_token in config.toml)."
        ),
        Some(_) => {}
    }
    if !server.auth_enabled {
        tracing::info!("KRONN_AUTH_TOKEN set: enabling API authentication (was disabled)");
        server.auth_enabled = true;
    }
}

pub fn default_config() -> AppConfig {
    AppConfig {
        server: ServerConfig {
            host: "127.0.0.1".into(),
            port: DEFAULT_PORT,
            runtime_port: None,
            domain: None,
            auth_token: None,
            auth_enabled: false,
            auth_locked: false,
            auth_token_session_only: false,
            auth_strict_localhost: false,
            tls_terminated_by_proxy: false,
            public_origin: None,
            protect_vault_from_agents: true,
            lane_seeds_copy_enabled: true,
            lane_seeds_adopt_suggested: false,
            lane_seeds_strong_confirm: true,
            strong_code_valid_secs: 0,
            p2p_enabled: false,
            frontend_origins: vec![],
            failure_notify_url: None,
            run_retention_days: 0,
            run_payload_retention_days: 0,
            run_payload_keep_last_runs: crate::models::setup::DEFAULT_RUN_PAYLOAD_KEEP_LAST_RUNS,
            run_payload_scheduled_days: crate::models::setup::DEFAULT_RUN_PAYLOAD_SCHEDULED_DAYS,
            run_step_output_max_kib: crate::models::setup::DEFAULT_RUN_STEP_OUTPUT_MAX_KIB,
            execution_variable_retention_days: 30,
            interrupted_worktree_ttl_days:
                crate::models::setup::DEFAULT_INTERRUPTED_WORKTREE_TTL_DAYS,
            disk_critical_gib: crate::models::setup::DEFAULT_DISK_CRITICAL_GIB,
            disk_warning_gib: crate::models::setup::DEFAULT_DISK_WARNING_GIB,
            disk_launch_min_free_gib: crate::models::setup::DEFAULT_DISK_LAUNCH_MIN_FREE_GIB,
            disk_sweep_idle_hours: crate::models::setup::DEFAULT_DISK_SWEEP_IDLE_HOURS,
            disk_stalled_build_days: crate::models::setup::DEFAULT_DISK_STALLED_BUILD_DAYS,
            regenerable_outputs: vec![],
            max_concurrent_agents: 5,
            agent_stall_timeout_min: 5,
            agent_global_timeout_min: crate::models::DEFAULT_AGENT_GLOBAL_TIMEOUT_MIN,
            local_agent_global_timeout_min: crate::models::DEFAULT_LOCAL_AGENT_GLOBAL_TIMEOUT_MIN,
            ollama_context_overrides: std::collections::HashMap::new(),
            max_prompt_bytes: crate::models::setup::DEFAULT_MAX_PROMPT_BYTES,
            pseudo: None,
            avatar_email: None,
            bio: None,
            global_context: None,
            global_context_mode: "always".into(),
            anti_hallucination_mode: crate::core::anti_halluc::DEFAULT_MODE_STR.into(),
            continual_learning_enabled: false, // 0.10.0 — opt-in (beta), see ServerConfig doc
            discussion_notes_enabled: true,
            debug_mode: false,
            default_model_tier: ModelTier::Default,
            // 0.8.6 phase 4 — auto-summary off out of the box. See
            // ServerConfig field docs for rationale (modern agents
            // have large context + MCP access, no auto-summary needed).
            default_summary_strategy: crate::models::SummaryStrategy::Off,
            agent_handoffs_enabled: false,
            agent_handoff_paid_limit: 1,
            agent_handoff_paid_unlimited: false,
            agent_handoff_blocked_agents: vec![],
            discussion_weight: crate::models::DiscussionWeightConfig::default(),
            timezone: None,
        },
        tokens: TokensConfig {
            anthropic: None,
            openai: None,
            google: None,
            keys: vec![],
            disabled_overrides: vec![],
        },
        scan: ScanConfig {
            paths: vec![],
            ignore: vec![
                "node_modules".into(),
                ".git".into(),
                "target".into(),
                "dist".into(),
                "__pycache__".into(),
                ".venv".into(),
                // macOS system directories (protected, cause permission errors in Docker)
                "Library".into(),
                "Movies".into(),
                "Music".into(),
                "Pictures".into(),
                ".Trash".into(),
                "Applications".into(),
                // Common non-project directories
                ".cache".into(),
                ".local".into(),
                ".npm".into(),
                ".cargo".into(),
                ".rustup".into(),
            ],
            scan_depth: 4,
            default_docs_dir: None,
            hidden_repos: vec![],
        },
        comfyui: crate::models::ComfyUiConfig::default(),
        media_reference_limits: Vec::new(),
        agents: AgentsConfig {
            claude_code: AgentConfig {
                concurrency: None,
                path: None,
                installed: false,
                version: None,
                full_access: false,
                native_enabled: false,
                mention_color: None,
                base_url: None,
                mode_fallbacks: Vec::new(),
                fallback_chain: Vec::new(),
                tools_enabled: None,
            },
            codex: AgentConfig {
                concurrency: None,
                path: None,
                installed: false,
                version: None,
                full_access: false,
                native_enabled: false,
                mention_color: None,
                base_url: None,
                mode_fallbacks: Vec::new(),
                fallback_chain: Vec::new(),
                tools_enabled: None,
            },
            open_code: AgentConfig::default(),
            gemini_cli: AgentConfig::default(),
            kiro: AgentConfig::default(),
            vibe: AgentConfig::default(),
            copilot_cli: AgentConfig::default(),
            ollama: AgentConfig::default(),
            lite_llm: AgentConfig::default(),
            nvidia: AgentConfig::default(),
            model_tiers: Default::default(),
            connection_fallbacks: Vec::new(),
        },
        language: "fr".into(),
        ui_language: "fr".into(),
        stt_model: None,
        tts_voices: std::collections::HashMap::new(),
        disabled_agents: vec![],
        encryption_secret: Some(super::crypto::generate_secret()),
        secret_themes: std::collections::HashMap::new(),
        unlocked_profiles: Vec::new(),
        disabled_auto_skills: Vec::new(),
        embed_allowed_origins: Vec::new(),
        audit_reverify_cron: None,
        audit_briefing_docs: false,
        workers: Default::default(),
        setup_completed: Some(false),
    }
}

/// Copy `[server].auth_token` and the `[[tokens.keys]]` entries of a
/// parseable but schema-invalid config into `config`. Returns how many.
fn salvage_credentials(content: &str, config: &mut AppConfig) -> usize {
    let Ok(table) = content.parse::<toml::Table>() else {
        return 0;
    };
    let mut n = 0;
    if let Some(token) = table
        .get("server")
        .and_then(|s| s.get("auth_token"))
        .and_then(|t| t.as_str())
        .filter(|t| !t.is_empty())
    {
        config.server.auth_token = Some(token.to_string());
        n += 1;
    }
    // The saved auth choice comes with the token.
    if let Some(enabled) = table
        .get("server")
        .and_then(|s| s.get("auth_enabled"))
        .and_then(|v| v.as_bool())
    {
        config.server.auth_enabled = enabled;
    }
    if let Some(keys) = table
        .get("tokens")
        .and_then(|t| t.get("keys"))
        .and_then(|k| k.as_array())
    {
        for key in keys {
            if let Ok(k) = key.clone().try_into::<crate::models::ApiKey>() {
                config.tokens.keys.push(k);
                n += 1;
            }
        }
    }
    // Legacy single-key fields, migrated as `load` does.
    if config.tokens.keys.is_empty() {
        for provider in ["anthropic", "openai", "google"] {
            if let Some(val) = table
                .get("tokens")
                .and_then(|t| t.get(provider))
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
            {
                config.tokens.keys.push(ApiKey {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: "Personal API Key".into(),
                    provider: provider.into(),
                    value: val.to_string(),
                    active: true,
                });
                n += 1;
            }
        }
    }
    n
}

/// Per data directory, the notice about a config.toml kept aside at start.
static SET_ASIDE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<PathBuf, String>>,
> = std::sync::LazyLock::new(Default::default);

fn record_set_aside(dir: &std::path::Path, notice: String) {
    SET_ASIDE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(dir.to_path_buf(), notice);
}

/// The notice about a config.toml set aside at this start, if any.
pub fn set_aside_notice(dir: &std::path::Path) -> Option<String> {
    SET_ASIDE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(dir)
        .cloned()
}

/// Forget the notice about a set-aside file the owner deleted (KT-1594).
pub fn forget_set_aside(dir: &std::path::Path, name: &str) {
    let mut notices = SET_ASIDE.lock().unwrap_or_else(|p| p.into_inner());
    if notices.get(dir).is_some_and(|n| n.contains(name)) {
        notices.remove(dir);
    }
}

/// Take an unreadable config.toml out of the way without leaving its content in
/// clear: kept whole but encrypted (`config.toml.corrupt.<ts>.enc`) under a key
/// the key stores hold, else (none exists, proven) only its key line is kept.
/// When the stores cannot be read a key may exist, so the file is moved as it
/// is (owner-only) and encrypted at the next start, never dropped or reduced.
fn set_aside_unreadable_config(
    dir: &std::path::Path,
    path: &std::path::Path,
) -> Result<config_copies::Aside> {
    // Not the key the file holds itself: that file is about to go.
    let key = match config_copies::sealing(dir, false) {
        config_copies::Sealing::Key(key) => Some(key),
        config_copies::Sealing::Absent => None,
        config_copies::Sealing::Unavailable(why) => {
            tracing::warn!(
                "the key stores could not be read ({why}): the unreadable config.toml is kept \
                 as it is until they can"
            );
            return config_copies::set_aside_unchanged(dir, path)
                .context("move the unreadable config.toml aside");
        }
    };
    // The raw bytes: sealed as they are, not as a lossy string.
    let bytes = std::fs::read(path).context("move the unreadable config.toml aside")?;
    let aside = config_copies::set_aside_content(dir, &bytes, key.as_deref())
        .context("keep the unreadable config.toml aside")?;
    std::fs::remove_file(path).context("move the unreadable config.toml aside")?;
    super::keyvault::sync_dir(dir);
    Ok(aside)
}

/// The top-level `encryption_secret` of `content` for the boot recovery: see
/// [`read_key`] (the value it finds, whatever it says about the rest).
pub fn salvage_key_line(content: &str) -> Option<String> {
    read_key(content).value
}

/// What a text says about its top-level `encryption_secret`.
#[derive(Default, PartialEq, Eq)]
pub struct KeyRead {
    /// The key line's string, when the text gives one ([`read_key`]).
    pub value: Option<String>,
    /// The text mentions the key where it was not read (see [`read_key`]): it may
    /// hold the only copy of a live key, so a copy of it is never dropped nor cut
    /// down.
    pub unreadable: bool,
}

crate::debug_without_secrets!(KeyRead { unreadable; masked: value });

/// The name of the key's line in config.toml.
const KEY_NAME: &str = "encryption_secret";

/// The most a damaged text is read for its key: lines, and bytes. Kronn's own
/// config is far smaller (a few dozen lines) and writes the key near its top, so a
/// damaged file of its own still recovers within the cap. Every damaged file
/// reaches the cap and each line re-parses the growing prefix, so the cost is
/// quadratic in the cap and the shape of the text decides it: a few tens of
/// milliseconds for ordinary lines, but about a second in release for 500 lines of
/// pathological shapes (36-segment dotted keys, deeply nested arrays), hence these
/// low caps. Past the cap nothing is read: the text after it is the rest, so a key
/// there is not recovered, it stays in the copy that is kept, reported (fail
/// closed).
const PREFIX_MAX_LINES: usize = 200;
const PREFIX_MAX_BYTES: usize = 32 * 1024;

/// The top-level `encryption_secret` of `content`, decided by toml itself:
/// 1. a text that parses: its top-level string value (a number, an array or a
///    value under a table is not the key);
/// 2. else the LONGEST prefix of WHOLE lines that parses (every prefix up to the
///    cap is tried and the last one that parses is kept: a multi-line array, string
///    or inline table before the key does not hide it, though the prefixes inside
///    it do not parse): its top-level `encryption_secret`, when it is a real key
///    ([`crypto::canonical_secret`]);
/// 3. else nothing is read: `value` is `None`.
///
/// Nothing else is ever offered (no line is read on its own, no region or table
/// header is guessed at): a key that sits after that prefix is not recovered
/// here, it stays in the copy that is kept. `unreadable` says so: the part of the
/// text that was not read (all of it when no prefix parses) spells the name
/// `encryption_secret`, or an escape (`\u`, `\U`, `\x`) that could spell it another
/// way, so the text may hold a key it could not read; or the prefix's own
/// top-level `encryption_secret` is a non-blank string that is no key. A name
/// that only sits in the prefix (blank, a number, a comment, under a table) is
/// read by toml and holds no key. A text that parses has no unread part.
pub fn read_key(content: &str) -> KeyRead {
    if let Ok(table) = content.parse::<toml::Table>() {
        return KeyRead {
            value: top_level_key(&table),
            unreadable: false,
        };
    }
    let (prefix, rest) = longest_parsing_prefix(content);
    let Some(prefix) = prefix else {
        // Nothing parses: all of the text is unread.
        return KeyRead {
            value: None,
            unreadable: may_spell_key(content),
        };
    };
    let own = top_level_key(&prefix);
    match own
        .clone()
        .filter(|k| super::crypto::canonical_secret(k).is_ok())
    {
        Some(key) => KeyRead {
            value: Some(key),
            unreadable: may_spell_key(rest),
        },
        None => KeyRead {
            value: None,
            // A string that is no key is kept and reported, never cut away.
            unreadable: own.is_some() || may_spell_key(rest),
        },
    }
}

/// The top-level `encryption_secret` of `table`, when it is a string that is not
/// blank.
fn top_level_key(table: &toml::Table) -> Option<String> {
    table
        .get(KEY_NAME)
        .and_then(|v| v.as_str())
        .filter(|k| !k.trim().is_empty())
        .map(str::to_string)
}

/// The longest prefix of whole lines of `content` that parses (a byte-order mark
/// on its first line ignored), with the table it gives and the text after it.
/// Every prefix up to the cap is tried, and a prefix that does not parse (it ends
/// inside an array, a string or an inline table) does not end the search: the
/// last one that parses wins. No prefix parses (or the cap is reached at once): no
/// table, and all of `content` is the rest.
fn longest_parsing_prefix(content: &str) -> (Option<toml::Table>, &str) {
    let text = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut best: Option<(toml::Table, usize)> = None;
    let mut end = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        end += line.len();
        if n >= PREFIX_MAX_LINES || end > PREFIX_MAX_BYTES {
            break;
        }
        if let Ok(table) = text[..end].parse::<toml::Table>() {
            best = Some((table, end));
        }
    }
    match best {
        Some((table, end)) => (Some(table), &text[end..]),
        None => (None, content),
    }
}

/// Whether `text` could spell the key's name: it contains it, or an escape that a
/// quoted key can spell it with.
fn may_spell_key(text: &str) -> bool {
    text.contains(KEY_NAME) || ["\\u", "\\U", "\\x"].iter().any(|e| text.contains(e))
}

/// `default_config()` without a key: a missing config.toml must not offer a
/// random key to the reconciler, which could then keep it for good.
pub fn default_config_without_key() -> AppConfig {
    let mut config = default_config();
    config.encryption_secret = None;
    config
}

/// `Some(key)` when `content` holds no settings, only (optionally) the key:
/// the file a reset writes when config.toml carries a needed copy of the key.
fn key_only_file(content: &str) -> Result<Option<Option<String>>> {
    // The summary, not the error: its message quotes the offending source line.
    let table: toml::Table = content.parse().map_err(|e| {
        anyhow::anyhow!(
            "Failed to parse config file: {}",
            super::redact::toml_error_summary(content, &e)
        )
    })?;
    // Only an empty file or one holding just the key: anything else (a
    // `[tokens]` table, say) is a real config whose content must not be dropped.
    if !table.keys().all(|k| k == "encryption_secret") {
        return Ok(None);
    }
    Ok(Some(
        table
            .get("encryption_secret")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    ))
}

/// Write `dir`'s config.toml now so it carries the retained key: the settings
/// in memory when the file is a real config, the key alone otherwise (a first
/// run stays a first run). Used when no key store could take a new key.
pub fn write_key_copy_now(dir: &std::path::Path, config: &AppConfig) -> Result<()> {
    let path = dir.join(CONFIG_FILE);
    let real_config = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| key_only_file(&text).ok())
        .is_some_and(|key_only| key_only.is_none());
    let content = if real_config {
        disk_toml(config, dir, false)?
    } else {
        match retained_disk_key(dir) {
            Some(key) => format!("encryption_secret = {}\n", toml::Value::String(key)),
            None => return Ok(()),
        }
    };
    std::fs::create_dir_all(dir)?;
    write_config_atomic(dir, &path, content.as_bytes()).context("write config.toml")?;
    Ok(())
}

/// The `encryption_secret` config.toml in `dir` holds, if any.
pub fn read_disk_key(dir: &std::path::Path) -> Result<Option<String>> {
    let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).context("read config.toml")?;
    let table: toml::Table = text.parse().map_err(|e| {
        anyhow::anyhow!(
            "parse config.toml: {}",
            super::redact::toml_error_summary(&text, &e)
        )
    })?;
    Ok(table
        .get("encryption_secret")
        .and_then(|v| v.as_str())
        .map(str::to_string))
}

/// Remove the encrypted shelter of `dir` and every copy of it set aside as
/// unreadable: a reset starts over, none of the old credentials stays behind.
fn remove_shelters(dir: &std::path::Path) -> Result<()> {
    let name = super::config_salvage::SHELTER_FILENAME;
    let aside = format!("{name}.unreadable.");
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).context("list the preserved values"),
    };
    for entry in entries {
        let entry = entry.context("list the preserved values")?;
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if file == name || file.starts_with(&aside) {
            match std::fs::remove_file(entry.path()) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).context("remove the preserved values"),
            }
        }
    }
    Ok(())
}

/// Replace config.toml with a file holding only the retained key (reset).
/// Without a retained key, the file is removed as before.
pub async fn reset_to_key_only() -> Result<()> {
    let dir = config_dir()?;
    let path = config_path()?;
    // A reset starts over: nothing of the old file is written back.
    preserve(&dir, Default::default());
    remove_shelters(&dir)?;
    match retained_disk_key(&dir) {
        Some(key) => {
            let content = format!("encryption_secret = {}\n", toml::Value::String(key));
            persist_atomic(dir, path, content).await
        }
        None => match fs::remove_file(&path).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        },
    }
}

/// Check if this is the first run (no config, or one holding only the key)
pub async fn is_first_run() -> Result<bool> {
    let path = config_path()?;
    if !path.exists() {
        return Ok(true);
    }
    let content = fs::read_to_string(&path).await?;
    Ok(key_only_file(&content).ok().flatten().is_some())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    /// KT-1366 — the Ollama Decision slot is saved with the tiers and read
    /// back as written; a config without it still loads, with no slot.
    #[test]
    fn the_ollama_decision_slot_round_trips_through_the_config() {
        use crate::models::ModelTiersConfig;
        let legacy: ModelTiersConfig =
            toml::from_str("[ollama]\ndefault = \"qwen3:8b\"\n").unwrap();
        assert_eq!(legacy.ollama.decision, None);
        let mut tiers = legacy;
        tiers.ollama.decision = Some("clef-flash:9b".into());
        let written = toml::to_string(&tiers).unwrap();
        let read: ModelTiersConfig = toml::from_str(&written).unwrap();
        assert_eq!(read.ollama.decision.as_deref(), Some("clef-flash:9b"));
        assert_eq!(read.ollama.default.as_deref(), Some("qwen3:8b"));
    }

    #[test]
    fn a_native_agent_is_enabled_by_its_flag_or_by_the_switch_it_already_had() {
        use crate::models::AgentType;
        let content = r#"
[agents.open_code]
full_access = true
[agents.gemini_cli]
native_enabled = true
[agents.vibe]
installed = true
[agents.claude_code]
full_access = true
"#;
        assert!(
            saved_native_enabled_in(content, &AgentType::OpenCode),
            "migrated"
        );
        assert!(
            saved_native_enabled_in(content, &AgentType::GeminiCli),
            "enabled"
        );
        assert!(
            !saved_native_enabled_in(content, &AgentType::Vibe),
            "neither"
        );
        assert!(
            !saved_native_enabled_in(content, &AgentType::Kiro),
            "absent"
        );
        assert!(!saved_native_enabled_in("not toml [", &AgentType::OpenCode));
        assert!(!saved_native_enabled_in("", &AgentType::Custom));
    }

    #[test]
    fn loading_a_config_enables_the_native_agents_whose_switch_is_on() {
        use crate::models::AgentType;
        let mut agents = default_config().agents;
        agents.open_code.full_access = true;
        agents.claude_code.full_access = true;
        assert!(agents.enable_native_agents_with_full_access());
        assert!(agents.open_code.native_enabled);
        assert!(agents.native_enabled_for(&AgentType::OpenCode));
        // Only native agents are concerned; nothing else changes, nothing twice.
        assert!(!agents.claude_code.native_enabled);
        assert!(!agents.vibe.native_enabled && !agents.native_enabled_for(&AgentType::Vibe));
        assert!(!agents.enable_native_agents_with_full_access());
        // Disabling through the shim drops the switch the disk reader counts.
        agents.set_full_access(&AgentType::OpenCode, false).unwrap();
        assert!(!agents.native_enabled_for(&AgentType::OpenCode));
        agents.set_full_access(&AgentType::Kiro, true).unwrap();
        assert!(agents.kiro.native_enabled);
    }

    #[test]
    fn the_saved_full_access_setting_is_read_without_guessing() {
        use crate::models::AgentType;
        let content =
            "[agents.open_code]\nfull_access = true\n\n[agents.vibe]\nfull_access = false\n";
        assert!(saved_full_access_in(content, &AgentType::OpenCode));
        assert!(!saved_full_access_in(content, &AgentType::Vibe));
        assert!(
            !saved_full_access_in(content, &AgentType::CopilotCli),
            "absent: off"
        );
        assert!(
            !saved_full_access_in("not toml [", &AgentType::OpenCode),
            "unreadable: off"
        );
        assert!(!saved_full_access_in(
            "[agents.open_code]\nfull_access = \"yes\"\n",
            &AgentType::OpenCode
        ));
    }
    #[test]
    fn the_saved_ui_language_is_read_from_the_file_with_the_default_as_fallback() {
        let default = crate::models::setup::default_ui_language();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(saved_ui_language_at(&path), default);
        std::fs::write(&path, "ui_language = \"fr\"\n[server]\nport = 3140\n").unwrap();
        assert_eq!(saved_ui_language_at(&path), "fr");
        std::fs::write(&path, "[server]\nport = 3140\n").unwrap();
        assert_eq!(saved_ui_language_at(&path), default);
        assert_eq!(saved_ui_language_in("ui_language = 3\n"), None);
        assert_eq!(saved_ui_language_in("not toml ["), None);
    }
    #[test]
    fn a_test_reads_english_unless_it_states_a_language() {
        assert_eq!(saved_ui_language(), "en");
        {
            let _french = test_ui_language::set("fr");
            assert_eq!(saved_ui_language(), "fr");
        }
        assert_eq!(saved_ui_language(), "en");
    }
    #[test]
    fn the_saved_prompt_ceiling_is_read_without_guessing() {
        assert_eq!(
            saved_max_prompt_bytes_in("[server]\nmax_prompt_bytes = 750000\n"),
            Some(750_000)
        );
        assert_eq!(saved_max_prompt_bytes_in("[server]\nport = 3140\n"), None);
        assert_eq!(saved_max_prompt_bytes_in("not toml ["), None);
        assert_eq!(
            saved_max_prompt_bytes_in("[server]\nmax_prompt_bytes = -1\n"),
            None
        );
        assert_eq!(
            saved_max_prompt_bytes_in("[server]\nmax_prompt_bytes = \"big\"\n"),
            None
        );
    }

    /// KT-2037 — the saved run time limits are read as written, and a key that
    /// is absent or unreadable gives its default.
    #[test]
    fn the_saved_run_time_limits_fall_back_to_their_defaults() {
        let defaults = (
            crate::models::DEFAULT_AGENT_GLOBAL_TIMEOUT_MIN,
            crate::models::DEFAULT_LOCAL_AGENT_GLOBAL_TIMEOUT_MIN,
        );
        assert_eq!(
            saved_agent_global_timeouts_in(
                "[server]\nagent_global_timeout_min = 240\nlocal_agent_global_timeout_min = 90\n"
            ),
            (240, 90)
        );
        assert_eq!(
            saved_agent_global_timeouts_in("[server]\nagent_global_timeout_min = 120\n"),
            (120, defaults.1)
        );
        assert_eq!(
            saved_agent_global_timeouts_in("[server]\nport = 3140\n"),
            defaults
        );
        assert_eq!(saved_agent_global_timeouts_in("not toml ["), defaults);
        assert_eq!(
            saved_agent_global_timeouts_in("[server]\nagent_global_timeout_min = -5\n"),
            defaults
        );
        assert_eq!(
            saved_agent_global_timeouts(),
            defaults,
            "a test reads no file"
        );
    }

    use serial_test::serial;

    /// Tests that mutate `KRONN_DATA_DIR` (a process-wide env var) must
    /// run serialized — parallel execution would have them stomp each
    /// other's paths and see the wrong file on read-back. Uses
    /// `tokio::sync::Mutex` rather than `std::sync::Mutex` because the
    /// guard is held across `.await` points (save + load), which
    /// clippy's `await_holding_lock` lint rejects with a std mutex.
    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn run_payload_retention_is_off_on_every_install_until_chosen() {
        let fresh = default_config();
        assert_eq!(fresh.server.run_payload_retention_days, 0);

        // A config.toml written before the field existed has no such line.
        let toml = toml::to_string_pretty(&fresh).unwrap();
        let legacy: String = toml
            .lines()
            .filter(|l| !l.starts_with("run_payload_retention_days"))
            .collect::<Vec<_>>()
            .join("\n");
        let existing: crate::models::AppConfig = toml::from_str(&legacy).unwrap();
        assert_eq!(existing.server.run_payload_retention_days, 0);

        let chosen = toml.replace(
            "run_payload_retention_days = 0",
            "run_payload_retention_days = 30",
        );
        let kept: crate::models::AppConfig = toml::from_str(&chosen).unwrap();
        assert_eq!(kept.server.run_payload_retention_days, 30);
    }

    /// KT-2142 — the window above stays the user's; the count, age and size
    /// bounds protect a fresh install and an upgraded one alike, and a value
    /// the user wrote is read back as written.
    #[test]
    fn stored_run_outputs_are_bounded_on_fresh_and_upgraded_installs() {
        use crate::models::setup::{
            DEFAULT_RUN_PAYLOAD_KEEP_LAST_RUNS, DEFAULT_RUN_PAYLOAD_SCHEDULED_DAYS,
            DEFAULT_RUN_STEP_OUTPUT_MAX_KIB,
        };
        let bounds = |server: &crate::models::ServerConfig| {
            (
                server.run_payload_keep_last_runs,
                server.run_payload_scheduled_days,
                server.run_step_output_max_kib,
            )
        };
        let protective = (
            DEFAULT_RUN_PAYLOAD_KEEP_LAST_RUNS,
            DEFAULT_RUN_PAYLOAD_SCHEDULED_DAYS,
            DEFAULT_RUN_STEP_OUTPUT_MAX_KIB,
        );
        assert_eq!(protective, (50, 30, 256));
        let fresh = default_config();
        assert_eq!(bounds(&fresh.server), protective);

        // An upgraded config.toml has none of the new keys, and its window
        // reads 0 whether or not the user ever chose it.
        let toml = toml::to_string_pretty(&fresh).unwrap();
        let legacy: String = toml
            .lines()
            .filter(|l| {
                !l.starts_with("run_payload_keep_last_runs")
                    && !l.starts_with("run_payload_scheduled_days")
                    && !l.starts_with("run_step_output_max_kib")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let upgraded: crate::models::AppConfig = toml::from_str(&legacy).unwrap();
        assert_eq!(upgraded.server.run_payload_retention_days, 0);
        assert_eq!(bounds(&upgraded.server), protective);

        let chosen = toml
            .replace(
                "run_payload_retention_days = 0",
                "run_payload_retention_days = 90",
            )
            .replace(
                "run_payload_keep_last_runs = 50",
                "run_payload_keep_last_runs = 0",
            )
            .replace(
                "run_step_output_max_kib = 256",
                "run_step_output_max_kib = 1024",
            );
        let kept: crate::models::AppConfig = toml::from_str(&chosen).unwrap();
        assert_eq!(kept.server.run_payload_retention_days, 90);
        assert_eq!(bounds(&kept.server), (0, 30, 1024));
    }

    /// KT-2084 — the built-in regenerable outputs are in code; the key only adds names and
    /// paths from the worktree root (`vendor/bundle`, honoured by `core::worktree`'s tests).
    #[test]
    fn regenerable_outputs_add_nothing_until_chosen() {
        let fresh = default_config();
        assert!(fresh.server.regenerable_outputs.is_empty());

        let toml = toml::to_string_pretty(&fresh).unwrap();
        let legacy: String = toml
            .lines()
            .filter(|l| !l.starts_with("regenerable_outputs"))
            .collect::<Vec<_>>()
            .join("\n");
        let existing: crate::models::AppConfig = toml::from_str(&legacy).unwrap();
        assert!(existing.server.regenerable_outputs.is_empty());

        let chosen = toml.replace(
            "regenerable_outputs = []",
            "regenerable_outputs = [\"generated\", \"vendor/bundle\"]",
        );
        let kept: crate::models::AppConfig = toml::from_str(&chosen).unwrap();
        assert_eq!(
            kept.server.regenerable_outputs,
            ["generated", "vendor/bundle"]
        );
    }

    #[test]
    fn default_config_is_valid() {
        let cfg = default_config();
        assert!(!cfg.server.host.is_empty(), "host must be non-empty");
        assert!(cfg.server.port > 0, "port must be > 0");
        assert!(
            cfg.encryption_secret.is_some(),
            "encryption_secret must be set"
        );
        assert!(
            !cfg.encryption_secret.as_ref().unwrap().is_empty(),
            "encryption_secret must be non-empty"
        );
    }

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

    #[test]
    #[serial]
    fn a_unit_test_without_a_data_dir_gets_its_own_temporary_one() {
        let previous = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let dir = config_dir();
        if let Some(value) = previous {
            crate::core::child_env::set_var("KRONN_DATA_DIR", value);
        }
        let dir = dir.unwrap();
        assert_eq!(dir, test_data_dir());
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with(&format!("kronn-test-data-{}-", std::process::id())),
            "{name}"
        );
    }

    #[test]
    fn config_dir_returns_path() {
        // May fail in exotic CI environments without HOME, but works in normal setups
        let dir = config_dir();
        assert!(
            dir.is_ok(),
            "config_dir() should return Ok: {:?}",
            dir.err()
        );
        let path = dir.unwrap();
        assert!(
            !path.as_os_str().is_empty(),
            "config dir path must be non-empty"
        );
    }

    #[test]
    fn config_path_ends_in_config_toml() {
        let path = config_path();
        assert!(
            path.is_ok(),
            "config_path() should return Ok: {:?}",
            path.err()
        );
        let p = path.unwrap();
        assert!(
            p.to_string_lossy().ends_with("config.toml"),
            "config path should end in config.toml, got: {}",
            p.display()
        );
    }

    /// A unique scratch dir per test (no `KRONN_DATA_DIR` needed — these test the
    /// filesystem helpers directly).
    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!(
            "kronn-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// A key in the key file of `dir`, as an installed Kronn has.
    fn install_key(dir: &std::path::Path) -> String {
        use crate::core::keyvault::KeyVault;
        let key = crate::core::crypto::generate_secret();
        crate::core::keyvault::SidecarFile::in_dir(dir)
            .store(&key)
            .unwrap();
        key
    }

    /// The text of the one encrypted `config.toml.corrupt.<ts>.enc` of `dir`.
    fn aside_text(dir: &std::path::Path, key: &str) -> String {
        let copies: Vec<_> = crate::core::config_copies::copies(dir)
            .into_iter()
            .filter(|c| c.kind == crate::core::config_copies::Kind::Corrupt)
            .collect();
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert!(copies[0].sealed, "{} is in clear", copies[0].name);
        crate::core::config_copies::open_sealed(&copies[0].path, &[key.to_string()]).unwrap()
    }

    /// C2-17 — the temp file is created owner-only and never follows a
    /// symlink planted at its name.
    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[test]
    fn write_config_atomic_never_follows_a_planted_temp_symlink() {
        let dir = scratch_dir("atomic-symlink");
        let victim = dir.join("victim");
        std::fs::write(&victim, "untouched").unwrap();
        let seq = TMP_SEQ.load(std::sync::atomic::Ordering::Relaxed);
        for next in seq..seq + 64 {
            let name = format!(".{}.{}.{}.tmp", CONFIG_FILE, std::process::id(), next);
            let _ = std::os::unix::fs::symlink(&victim, dir.join(name));
        }
        write_config_atomic(&dir, &dir.join(CONFIG_FILE), b"secret = 1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        assert_eq!(
            std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap(),
            "secret = 1\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// C3-09 — an unparseable config.toml is kept aside, its key salvaged, and
    /// the start continues as a first run.
    #[tokio::test]
    #[serial]
    async fn an_unparseable_config_is_kept_aside_and_its_key_salvaged() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("corrupt");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        let key = crate::core::crypto::generate_secret();
        std::fs::write(
            tmp.join(CONFIG_FILE),
            format!("encryption_secret = \"{key}\"\nx = [broken\n"),
        )
        .unwrap();
        let loaded = load()
            .await
            .unwrap()
            .expect("first run with the salvaged key");
        assert_eq!(loaded.encryption_secret.as_deref(), Some(key.as_str()));
        assert_eq!(retained_disk_key(&tmp), Some(key.clone()));
        assert!(!tmp.join(CONFIG_FILE).exists());
        let kept: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.corrupt.")
            })
            .collect();
        // No key store holds a key: only the key line is kept, in clear, and
        // nothing else of the file.
        assert_eq!(kept.len(), 1);
        assert_eq!(
            std::fs::read_to_string(kept[0].path()).unwrap(),
            format!("encryption_secret = \"{key}\"\n")
        );
        assert!(is_first_run().await.unwrap());
        release_disk_key(&tmp);
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1528 — an unreadable config.toml holding credentials of every kind
    /// (known, unknown, in a table, in an array, in a URL) leaves none in clear
    /// outside the live config.toml: encrypted whole when a key store holds a
    /// key, else reduced to its key line.
    #[tokio::test]
    #[serial]
    async fn an_unreadable_config_leaves_no_clear_credential_on_disk() {
        const NEEDLES: [&str; 6] = [
            "tok-clear",
            "sk-unknown-clear",
            "sk-mistral-clear",
            "argkey-clear",
            "dbpass-clear",
            "pat-clear",
        ];
        for vault in [false, true] {
            let _lock = ENV_LOCK.lock().await;
            let tmp = scratch_dir("aside-secrets");
            crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
            let vault_key = vault.then(|| install_key(&tmp));
            let file_key = crate::core::crypto::generate_secret();
            let text = format!(
                "encryption_secret = \"{file_key}\"\nserver_broken = [\n\
                 [server]\nauth_token = \"tok-clear\"\nport = 4242\n\
                 [tokens]\nmistral = \"sk-mistral-clear\"\n\
                 [future]\napi_key = \"sk-unknown-clear\"\npat = \"pat-clear\"\n\
                 args = [\"--api-key\", \"argkey-clear\"]\n\
                 database_url = \"postgres://u:dbpass-clear@h/db\"\n"
            );
            std::fs::write(tmp.join(CONFIG_FILE), &text).unwrap();
            load().await.unwrap().expect("settings recovered");

            for entry in std::fs::read_dir(&tmp).unwrap().filter_map(|e| e.ok()) {
                // The live file is config.toml itself, which keeps its
                // credentials until the credential boot moves them.
                if entry.file_name() == CONFIG_FILE {
                    continue;
                }
                let raw = std::fs::read(entry.path()).unwrap_or_default();
                let raw = String::from_utf8_lossy(&raw);
                for needle in NEEDLES {
                    assert!(
                        !raw.contains(needle),
                        "{needle} in {:?} (vault key: {vault})",
                        entry.file_name()
                    );
                }
            }
            match vault_key {
                Some(key) => assert_eq!(aside_text(&tmp, &key), text),
                None => {
                    let asides: Vec<_> = crate::core::config_copies::copies(&tmp);
                    assert_eq!(asides.len(), 1, "{asides:?}");
                    assert_eq!(
                        std::fs::read_to_string(&asides[0].path).unwrap(),
                        format!("encryption_secret = \"{file_key}\"\n")
                    );
                }
            }
            crate::core::child_env::remove_var("KRONN_DATA_DIR");
            release_disk_key(&tmp);
            preserve(&tmp, Default::default());
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    /// C4-09 — valid TOML that is not a Kronn config: set aside, and the
    /// notice for the wizard / Settings is recorded with its cause.
    #[tokio::test]
    #[serial]
    async fn a_schema_invalid_config_is_set_aside_with_a_notice() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("schema");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        install_key(&tmp);
        std::fs::write(tmp.join(CONFIG_FILE), "[unrelated]\nfoo = 1\n").unwrap();
        let loaded = load().await.unwrap().expect("first run");
        assert!(loaded.encryption_secret.is_none());
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(
            notice.contains("valid TOML but not a configuration"),
            "{notice}"
        );
        assert!(notice.contains("config.toml.corrupt."), "{notice}");
        // C5-02: no key could be salvaged, so the notice never claims one is intact.
        assert!(
            !notice.contains("intact") && notice.contains("No valid encryption key"),
            "{notice}"
        );
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1528 — a key store that cannot be read (locked keychain, I/O error)
    /// is not "no key": the unreadable config.toml is moved as it is, owner-only
    /// and announced, not reduced to its key line or dropped, and the next
    /// start that reads the store encrypts it.
    #[tokio::test]
    #[serial]
    async fn an_unreadable_config_is_kept_whole_while_the_key_store_cannot_be_read() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("aside-unreadable-store");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        let sidecar = tmp.join(crate::core::keyvault::SIDECAR_FILENAME);
        std::fs::create_dir(&sidecar).unwrap();
        let text = "language = \"fr\"\n[server\n[tokens]\nmistral = \"sk-mistral-clear\"\n";
        std::fs::write(tmp.join(CONFIG_FILE), text).unwrap();

        load().await.unwrap().expect("first run");
        let copies = crate::core::config_copies::copies(&tmp);
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert!(!copies[0].sealed);
        assert_eq!(std::fs::read_to_string(&copies[0].path).unwrap(), text);
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(
            notice.contains("until the encryption key can be read"),
            "{notice}"
        );

        std::fs::remove_dir(&sidecar).unwrap();
        let key = install_key(&tmp);
        let sealing = crate::core::config_copies::sealing(&tmp, false);
        crate::core::config_copies::protect_copies(&tmp, &sealing);
        assert_eq!(aside_text(&tmp, &key), text);
        for entry in std::fs::read_dir(&tmp).unwrap().filter_map(|e| e.ok()) {
            // The live config.toml keeps its credentials until the credential
            // boot moves them.
            if entry.file_name() == CONFIG_FILE {
                continue;
            }
            let raw = std::fs::read(entry.path()).unwrap_or_default();
            assert!(
                !String::from_utf8_lossy(&raw).contains("sk-mistral-clear"),
                "clear value in {:?}",
                entry.file_name()
            );
        }
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// C6-07 — a value that is not a key is never announced as recovered.
    #[tokio::test]
    #[serial]
    async fn a_garbage_key_in_a_set_aside_config_is_not_announced() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("garbage-key");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "encryption_secret = \"garbage\"\nx = [broken\n",
        )
        .unwrap();
        load().await.unwrap().expect("first run");
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(!notice.contains("recovered"), "{notice}");
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// C6-10 — the taken auth token is kept for the desktop self-restart,
    /// which hands it back.
    #[test]
    #[serial]
    fn the_taken_auth_token_is_handed_to_the_self_restart() {
        crate::core::child_env::set_var("KRONN_AUTH_TOKEN", "operator-token");
        assert_eq!(take_env_auth_token().as_deref(), Some("operator-token"));
        assert_eq!(taken_env_auth_token().as_deref(), Some("operator-token"));
        let root = std::path::Path::new(crate::BACKEND_DIR);
        let desktop =
            std::fs::read_to_string(root.join("../desktop/src-tauri/src/main.rs")).unwrap();
        let start = desktop.find("fn self_restart_command()").unwrap();
        let body = &desktop[start..start + desktop[start..].find("\n}\n").unwrap()];
        assert!(
            body.contains("taken_env_auth_token()") && body.contains("\"KRONN_AUTH_TOKEN\""),
            "{body}"
        );
        assert_eq!(take_env_auth_token(), None);
    }

    /// C7-08 — legacy single keys of a schema-invalid file are recovered and
    /// the notice says the kept file holds them encrypted.
    #[tokio::test]
    #[serial]
    async fn legacy_keys_of_a_schema_invalid_config_are_recovered() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("legacy-salvage");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        let vault_key = install_key(&tmp);
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "encryption_secret = 5\n[tokens]\nanthropic = \"sk-legacy-x\"\n",
        )
        .unwrap();
        let loaded = load().await.unwrap().expect("first run");
        assert!(loaded.tokens.keys.iter().any(|k| k.value == "sk-legacy-x"));
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(
            notice.contains("credentials, encrypted with the encryption key")
                && !notice.contains("in clear"),
            "{notice}"
        );
        // The kept file holds the legacy key encrypted: no other file but
        // config.toml has it in clear.
        assert!(aside_text(&tmp, &vault_key).contains("sk-legacy-x"));
        for entry in std::fs::read_dir(&tmp).unwrap().filter_map(|e| e.ok()) {
            if entry.file_name() != CONFIG_FILE {
                let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                assert!(!text.contains("sk-legacy-x"), "{:?}", entry.file_name());
            }
        }
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A config.toml as a newer build writes it: settings of every kind, a
    /// ComfyUI family this build has no variant for, and keys it never had.
    const NEWER_BUILD_CONFIG: &str = r#"
language = "en"
future_top_level = "kept"
disabled_agents = ["ClaudeCode", "agent_from_the_future"]

[server]
host = "127.0.0.1"
port = 4242
pseudo = "Romu"
future_server_flag = true

[scan]
paths = ["/a", "/b"]

[comfyui]
image_model = "flux9-future.safetensors"
image_family = "flux9_future"

[comfyui.model_families]
"checkpoints/known.safetensors" = "sdxl"
"checkpoints/new.safetensors" = "flux9_future"
"#;

    /// KT-1513 — one value this build does not know costs that value, not the
    /// configuration: everything else loads, the file is left in place, and
    /// the notice names what was ignored.
    #[tokio::test]
    #[serial]
    async fn an_unknown_value_or_key_never_resets_the_other_settings() {
        use crate::core::comfyui::ComfyFamily;
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("unknown-value");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(tmp.join(CONFIG_FILE), NEWER_BUILD_CONFIG).unwrap();

        let loaded = load().await.unwrap().expect("a config, not a first run");
        assert_eq!(loaded.server.port, 4242);
        assert_eq!(loaded.server.pseudo.as_deref(), Some("Romu"));
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.scan.paths, vec!["/a".to_string(), "/b".to_string()]);
        assert_eq!(
            loaded.comfyui.image_model.as_deref(),
            Some("flux9-future.safetensors")
        );
        // The unknown values are unset, the known ones around them kept.
        assert_eq!(loaded.comfyui.image_family, None);
        assert_eq!(
            loaded
                .comfyui
                .chosen_family("checkpoints", "known.safetensors"),
            Some(ComfyFamily::Sdxl)
        );
        assert_eq!(
            loaded
                .comfyui
                .chosen_family("checkpoints", "new.safetensors"),
            None
        );
        // The known agent stays, the unknown one goes.
        assert_eq!(loaded.disabled_agents.len(), 1);

        // Nothing was set aside; the notice names the fields.
        assert!(tmp.join(CONFIG_FILE).exists());
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(notice.contains("comfyui.image_family"), "{notice}");
        assert!(notice.contains("comfyui.model_families"), "{notice}");
        assert!(notice.contains("future_top_level"), "{notice}");
        assert!(
            notice.contains("Every other setting was loaded"),
            "{notice}"
        );
        assert!(!is_first_run().await.unwrap());

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a config this build wrote itself has nothing unknown in it:
    /// no notice, and a save adds nothing to what the struct writes.
    #[tokio::test]
    #[serial]
    async fn a_config_this_build_wrote_reads_without_a_notice() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("own-config");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        let written = disk_toml(&default_config(), &tmp, false).unwrap();
        std::fs::write(tmp.join(CONFIG_FILE), &written).unwrap();
        load().await.unwrap().unwrap();
        assert_eq!(set_aside_notice(&tmp), None);
        assert!(preserved(&tmp).is_empty(), "{:?}", preserved(&tmp));
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a save by this build writes back what it could not read, and
    /// a value the user changed since wins over the preserved one.
    #[tokio::test]
    #[serial]
    async fn a_save_writes_back_what_this_build_could_not_read() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("unknown-roundtrip");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(tmp.join(CONFIG_FILE), NEWER_BUILD_CONFIG).unwrap();

        let mut config = load().await.unwrap().unwrap();
        config.server.port = 5555;
        config.comfyui.image_family = Some(crate::core::comfyui::ComfyFamily::Sdxl);
        // Disk credential stripping is not under test.
        std::fs::write(
            tmp.join(CONFIG_FILE),
            disk_toml(&config, &tmp, false).unwrap(),
        )
        .unwrap();

        let written: toml::Table = std::fs::read_to_string(tmp.join(CONFIG_FILE))
            .unwrap()
            .parse()
            .unwrap();
        // The unknown key, nested key and the family of the second model.
        assert_eq!(written["future_top_level"].as_str(), Some("kept"));
        assert_eq!(
            written["server"]["future_server_flag"].as_bool(),
            Some(true)
        );
        assert_eq!(written["server"]["port"].as_integer(), Some(5555));
        assert_eq!(
            written["comfyui"]["model_families"]["checkpoints/new.safetensors"].as_str(),
            Some("flux9_future")
        );
        // The family this build now holds wins over the preserved one.
        assert_eq!(written["comfyui"]["image_family"].as_str(), Some("sdxl"));

        // And the file still loads, with the same notice-free known settings.
        let again = load().await.unwrap().unwrap();
        assert_eq!(again.server.port, 5555);
        assert_eq!(again.scan.paths.len(), 2);

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a broken file salvages every section that still reads: the
    /// original is kept aside, the settings come back, and the file is
    /// rewritten with them.
    #[tokio::test]
    #[serial]
    async fn a_broken_config_salvages_its_readable_sections() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("salvage-sections");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        let vault_key = install_key(&tmp);
        let key = crate::core::crypto::generate_secret();
        std::fs::write(
            tmp.join(CONFIG_FILE),
            format!(
                "encryption_secret = \"{key}\"\nlanguage = \"en\"\nbroken = [\n\
                 [server]\nport = 4242\n[tokens\nx = 1\n[scan]\npaths = [\"/a\"]\n"
            ),
        )
        .unwrap();

        let loaded = load().await.unwrap().expect("settings, not a first run");
        assert_eq!(loaded.encryption_secret.as_deref(), Some(key.as_str()));
        assert_eq!(loaded.language, "en");
        assert_eq!(loaded.server.port, 4242);
        assert_eq!(loaded.scan.paths, vec!["/a".to_string()]);
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(notice.contains("config.toml.corrupt."), "{notice}");
        assert!(notice.contains("could be read were recovered"), "{notice}");
        // The aside copy is whole but encrypted, the live file carries the recovery.
        assert!(aside_text(&tmp, &vault_key).contains("broken = ["));
        let live = std::fs::read_to_string(tmp.join(CONFIG_FILE)).unwrap();
        assert!(live.contains("port = 4242"), "{live}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn api_key_toml(id: &str, value: &str, active: &str) -> String {
        format!(
            "[[tokens.keys]]\nid = \"{id}\"\nname = \"n\"\nprovider = \"mistral\"\n\
             value = \"{value}\"\nactive = {active}\n"
        )
    }

    /// KT-1513 — a list element this build cannot read stays in the file whole:
    /// an API key with a bad field, one missing a field, an agent it does not
    /// know. A save into the encrypted store (credentials stripped) never
    /// writes the key back.
    #[tokio::test]
    #[serial]
    async fn a_list_element_this_build_cannot_read_is_kept_verbatim() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("unreadable-element");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(
            tmp.join(CONFIG_FILE),
            format!(
                "disabled_agents = [\"ClaudeCode\", \"agent_from_the_future\"]\n\
                 [server]\nport = 4242\n[tokens]\ndisabled_overrides = []\n{}{}\
                 [[tokens.keys]]\nid = \"3\"\n",
                api_key_toml("1", "sk-good", "true"),
                api_key_toml("2", "sk-other", "\"yes\""),
            ),
        )
        .unwrap();

        let loaded = load().await.unwrap().expect("a config, not a first run");
        assert_eq!(loaded.server.port, 4242);
        assert_eq!(loaded.tokens.keys.len(), 1);
        assert_eq!(loaded.tokens.keys[0].value, "sk-good");
        assert_eq!(loaded.disabled_agents.len(), 1);

        let written = disk_toml(&loaded, &tmp, false).unwrap();
        assert!(written.contains("sk-other"), "{written}");
        assert!(written.contains("agent_from_the_future"), "{written}");
        assert!(written.contains("id = \"3\""), "{written}");
        // Written once however many times the config is saved.
        let again = disk_toml(&loaded, &tmp, false).unwrap();
        assert_eq!(written, again);
        let table: toml::Table = written.parse().unwrap();
        assert_eq!(table["tokens"]["keys"].as_array().unwrap().len(), 3);
        assert_eq!(table["disabled_agents"].as_array().unwrap().len(), 2);

        let stripped = disk_toml(&loaded, &tmp, true).unwrap();
        assert!(!stripped.contains("sk-other"), "{stripped}");
        assert!(!stripped.contains("sk-good"), "{stripped}");
        assert!(stripped.contains("agent_from_the_future"), "{stripped}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — what the encrypted store holds is not written back in clear:
    /// an unknown credential and a malformed auth token stay out of the file
    /// when credentials are stripped (and out of a session-only token's file).
    #[tokio::test]
    #[serial]
    async fn preserved_credentials_are_not_written_back_when_stripped() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("preserved-credentials");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "[server]\nport = 4242\nauth_token = 7\n[tokens]\nmistral = \"sk-future\"\n\
             [future]\napi_key = \"sk-nested\"\nflag = true\n",
        )
        .unwrap();
        let loaded = load().await.unwrap().unwrap();

        let plain = disk_toml(&loaded, &tmp, false).unwrap();
        assert!(plain.contains("sk-future"), "{plain}");
        assert!(plain.contains("auth_token = 7"), "{plain}");

        let stripped = disk_toml(&loaded, &tmp, true).unwrap();
        assert!(!stripped.contains("sk-future"), "{stripped}");
        assert!(!stripped.contains("auth_token"), "{stripped}");
        assert!(!stripped.contains("sk-nested"), "{stripped}");
        assert!(stripped.contains("flag = true"), "{stripped}");
        assert!(stripped.contains("port = 4242"), "{stripped}");

        let mut session = loaded.clone();
        session.server.auth_token_session_only = true;
        let session_toml = disk_toml(&session, &tmp, false).unwrap();
        assert!(!session_toml.contains("auth_token"), "{session_toml}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a value the user set or cleared after the load does not come
    /// back from the preserved copy on a later save.
    #[tokio::test]
    #[serial]
    async fn a_value_the_user_cleared_does_not_come_back() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("cleared-value");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(tmp.join(CONFIG_FILE), NEWER_BUILD_CONFIG).unwrap();
        let mut config = load().await.unwrap().unwrap();

        // Untouched: both unknown values are written back.
        let kept = disk_toml(&config, &tmp, false).unwrap();
        assert_eq!(kept.matches("flux9_future").count(), 2, "{kept}");

        // Set, saved, cleared: the unknown value does not return.
        config.comfyui.image_family = Some(crate::core::comfyui::ComfyFamily::Sdxl);
        let set = disk_toml(&config, &tmp, false).unwrap();
        assert_eq!(set.matches("flux9_future").count(), 1, "{set}");
        config.comfyui.image_family = None;
        // The map is cleared as a whole.
        config.comfyui.model_families.clear();
        let cleared = disk_toml(&config, &tmp, false).unwrap();
        assert!(!cleared.contains("flux9_future"), "{cleared}");
        // What nobody touched is still there.
        assert!(cleared.contains("future_top_level"), "{cleared}");
        assert!(cleared.contains("agent_from_the_future"), "{cleared}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a credential the user removed from the file by hand (a revoked
    /// key) is not written back by the next save; the rest still is.
    #[tokio::test]
    #[serial]
    async fn a_value_removed_by_hand_while_running_is_not_written_back() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("removed-by-hand");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "future_top_level = \"kept\"\n[server]\nport = 4242\n[tokens]\nmistral = \"sk-revoked\"\n",
        )
        .unwrap();
        let config = load().await.unwrap().unwrap();
        assert!(disk_toml(&config, &tmp, false)
            .unwrap()
            .contains("sk-revoked"));

        // The owner revokes the key in the file while Kronn runs.
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "future_top_level = \"kept\"\n[server]\nport = 4242\n",
        )
        .unwrap();
        let saved = disk_toml(&config, &tmp, false).unwrap();
        assert!(!saved.contains("sk-revoked"), "{saved}");
        assert!(saved.contains("future_top_level"), "{saved}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — under credential stripping only credentials leave: a setting
    /// of a newer build under `tokens` stays, and a list element loses its
    /// credential keys (whatever the spelling) but nothing else.
    #[tokio::test]
    #[serial]
    async fn a_stripped_save_keeps_the_settings_that_are_not_credentials() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("strip-keeps-settings");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "future_hosts = [{ name = \"h\", apiKey = \"sk-camel\", Authorization = \"Bearer sk-bearer\" }]\n\
             [server]\nport = 4242\n[tokens]\nfuture_rotation_days = 30\nmistral = \"sk-future\"\n",
        )
        .unwrap();
        let config = load().await.unwrap().unwrap();

        let stripped = disk_toml(&config, &tmp, true).unwrap();
        assert!(stripped.contains("future_rotation_days = 30"), "{stripped}");
        assert!(stripped.contains("name = \"h\""), "{stripped}");
        for secret in ["sk-future", "sk-camel", "sk-bearer"] {
            assert!(!stripped.contains(secret), "{secret} in {stripped}");
        }
        let plain = disk_toml(&config, &tmp, false).unwrap();
        for secret in ["sk-future", "sk-camel", "sk-bearer"] {
            assert!(plain.contains(secret), "{secret} lost from {plain}");
        }

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — emptying a list the user owns drops the elements this build
    /// could not read in it.
    #[tokio::test]
    #[serial]
    async fn clearing_a_list_drops_the_unreadable_elements_it_held() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("cleared-list");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(tmp.join(CONFIG_FILE), NEWER_BUILD_CONFIG).unwrap();
        let mut config = load().await.unwrap().unwrap();
        assert!(disk_toml(&config, &tmp, false)
            .unwrap()
            .contains("agent_from_the_future"));
        config.disabled_agents.clear();
        let cleared = disk_toml(&config, &tmp, false).unwrap();
        assert!(!cleared.contains("agent_from_the_future"), "{cleared}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a malformed `encryption_secret` sets the file aside once: the
    /// recovery rewrites the file without it, so the next boot reads it clean.
    #[tokio::test]
    #[serial]
    async fn a_malformed_key_sets_the_file_aside_only_once() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("aside-once");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        install_key(&tmp);
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "encryption_secret = 5\n[server]\nport = 4242\n",
        )
        .unwrap();
        let asides = || {
            std::fs::read_dir(&tmp)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("config.toml.corrupt.")
                })
                .count()
        };
        for _ in 0..3 {
            let loaded = load().await.unwrap().unwrap();
            assert_eq!(loaded.server.port, 4242);
            release_disk_key(&tmp);
        }
        assert_eq!(asides(), 1);
        let live = std::fs::read_to_string(tmp.join(CONFIG_FILE)).unwrap();
        assert!(!live.contains("encryption_secret"), "{live}");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1528 — a toml parse error prints the offending source line; the log of
    /// an unreadable config.toml (stdout and kronn.log) must carry its kind and
    /// position only, never the key line nor a credential line.
    #[tokio::test]
    #[serial]
    async fn a_damaged_key_or_token_line_never_reaches_the_log_or_the_notice() {
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::fmt::MakeWriter;

        #[derive(Clone, Default)]
        struct Sink(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl<'a> MakeWriter<'a> for Sink {
            type Writer = Sink;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let _lock = ENV_LOCK.lock().await;
        let key = crate::core::crypto::generate_secret();
        let texts = [
            // A missing closing quote on the key line.
            format!("encryption_secret = \"{key}\nlanguage = \"fr\"\n[tokens]\nanthropic = \"sk-clear-one\"\n"),
            // Trailing text after the key.
            format!("encryption_secret = \"{key}\" x\n[tokens]\nanthropic = \"sk-clear-two\"\n"),
            // A damaged token line.
            "language = \"fr\"\n[tokens]\nanthropic = \"sk-clear-three\n".to_string(),
            // An unreadable key next to a credential line.
            format!("encryption_secret = 5\n[tokens]\nanthropic = \"sk-clear-four\"\n# {key}\n"),
            // A secret pasted into a field that is not a credential: serde quotes
            // the value in its message, so the notice and the log must not.
            // (The parse path: the file reads, minus that value.)
            "[server]\nport = \"sk-clear-five\"\n".to_string(),
            // (The schema-error path: an unreadable key sets the file aside.)
            "encryption_secret = 5\n[server]\nport = \"sk-clear-six\"\n".to_string(),
            // A value holding the separator serde puts before the expected type.
            "[server]\nport = \"sk-clear-seven, expected u16\"\n".to_string(),
        ];
        for (i, text) in texts.iter().enumerate() {
            let tmp = scratch_dir(&format!("log-leak-{i}"));
            crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
            std::fs::write(tmp.join(CONFIG_FILE), text).unwrap();

            let sink = Sink::default();
            let subscriber = tracing_subscriber::fmt()
                .with_max_level(tracing::Level::TRACE)
                .with_writer(sink.clone())
                .finish();
            let guard = tracing::subscriber::set_default(subscriber);
            load().await.unwrap().expect("first run");
            drop(guard);

            let log = String::from_utf8_lossy(&sink.0.lock().unwrap()).into_owned();
            let notice = set_aside_notice(&tmp).expect("recorded");
            assert!(log.contains("config.toml"), "{i}: {log}");
            if text.contains("[server]") {
                // The case really went through the salvage that names the field.
                assert!(notice.contains("server.port"), "{i}: {notice}");
            }
            for shown in [&log, &notice] {
                assert!(!shown.contains(&key), "{i}: {shown}");
                assert!(!shown.contains("sk-clear"), "{i}: {shown}");
                assert!(!shown.contains("anthropic ="), "{i}: {shown}");
                assert!(!shown.contains(" | "), "no source excerpt: {i}: {shown}");
            }

            crate::core::child_env::remove_var("KRONN_DATA_DIR");
            release_disk_key(&tmp);
            preserve(&tmp, Default::default());
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    /// The shared summary: a kind and a position, whatever the error carries.
    #[test]
    fn a_toml_error_is_summarised_by_kind_and_position_only() {
        let cases = [
            ("a = 1\nkey = \"sk-clear-a\n", "invalid TOML at line 2"),
            ("a = 1\nkey = \"sk-clear-b\" x\n", "invalid TOML at line 2"),
            ("a = 1\na = \"sk-clear-c\"\n", "invalid TOML at line 2"),
        ];
        for (text, expected) in cases {
            let error = text.parse::<toml::Table>().unwrap_err();
            let summary = crate::core::redact::toml_error_summary(text, &error);
            assert!(summary.starts_with(expected), "{summary}");
            assert!(!summary.contains("sk-clear"), "{summary}");
        }
        // A serde error names the value that broke the schema: it is dropped.
        #[derive(serde::Deserialize, Debug)]
        #[allow(dead_code)]
        struct Port {
            port: u16,
        }
        let text = "port = \"sk-clear-d\"\n";
        let error = toml::from_str::<Port>(text).unwrap_err();
        assert!(error.to_string().contains("sk-clear-d"), "the premise");
        let summary = crate::core::redact::toml_error_summary(text, &error);
        assert!(!summary.contains("sk-clear"), "{summary}");
        assert!(
            summary.starts_with("a value of the wrong type"),
            "{summary}"
        );
    }

    /// KT-1513 — an unreadable encryption key is the one damage that still
    /// sets the file aside, and the other settings are still recovered.
    #[tokio::test]
    #[serial]
    async fn an_unreadable_key_sets_the_file_aside_but_keeps_the_settings() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("salvage-key");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "encryption_secret = 5\n[server]\nport = 4242\n",
        )
        .unwrap();
        let loaded = load().await.unwrap().unwrap();
        assert_eq!(loaded.server.port, 4242);
        assert!(loaded.encryption_secret.is_none());
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(
            notice.contains("encryption key could not be read"),
            "{notice}"
        );
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    fn kept_credential(path: &[&str], value: &str) -> crate::core::config_salvage::Kept {
        use crate::core::config_salvage::{Kept, Preserved};
        Kept {
            entries: vec![Preserved::Value(
                path.iter().map(|s| s.to_string()).collect(),
                toml::Value::String(value.into()),
            )],
            sheltered: Vec::new(),
            baseline: toml::Table::try_from(default_config()).unwrap(),
        }
    }

    /// KT-1513 — a credential config.toml held that this build could not read
    /// needs the encrypted shelter: without the instance key the save refuses
    /// rather than write it in clear, and with the key it is kept encrypted.
    #[test]
    fn a_save_needing_the_shelter_refuses_when_the_key_is_locked() {
        let tmp = scratch_dir("shelter-locked");
        preserve(&tmp, kept_credential(&["tokens", "mistral"], "sk-future"));

        let locked = default_config_without_key();
        let err = shelter_for_save(&locked, &tmp).unwrap_err().to_string();
        assert!(err.contains("encryption key is locked"), "{err}");
        assert!(!tmp
            .join(crate::core::config_salvage::SHELTER_FILENAME)
            .exists());

        let mut keyed = default_config_without_key();
        let key = crate::core::crypto::generate_secret();
        keyed.encryption_secret = Some(key.clone());
        shelter_for_save(&keyed, &tmp).unwrap();
        let held = crate::core::config_salvage::read_shelter(&tmp, &key).unwrap();
        assert_eq!(held.len(), 1);

        // Nothing to shelter and no key is not an error.
        preserve(&tmp, Default::default());
        shelter_for_save(&locked, &tmp).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a shelter the instance key cannot open at the boot does not
    /// stop the start and leaves nothing preserved from it.
    #[test]
    fn a_shelter_this_key_cannot_open_is_left_alone_at_the_boot() {
        let tmp = scratch_dir("shelter-foreign-key");
        let entries = kept_credential(&["tokens", "mistral"], "sk-future").entries;
        let theirs = crate::core::crypto::generate_secret();
        crate::core::config_salvage::write_shelter(&tmp, &theirs, &entries).unwrap();

        let ours = crate::core::crypto::generate_secret();
        adopt_shelter(&tmp, &ours, &default_config_without_key());
        assert!(preserved(&tmp).is_empty());
        // Still there for the next save to set aside.
        assert!(tmp
            .join(crate::core::config_salvage::SHELTER_FILENAME)
            .exists());

        // The right key brings the credential in.
        adopt_shelter(&tmp, &theirs, &default_config_without_key());
        assert_eq!(preserved(&tmp).sheltered.len(), 1);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — removing the shelters of a directory that is gone is a no-op,
    /// and one that cannot be listed is an error, not a silent success.
    #[test]
    fn removing_the_shelters_reports_what_it_cannot_list() {
        let tmp = scratch_dir("shelter-remove");
        let name = crate::core::config_salvage::SHELTER_FILENAME;
        std::fs::write(tmp.join(name), "x").unwrap();
        std::fs::write(tmp.join(format!("{name}.unreadable.1")), "x").unwrap();
        std::fs::write(tmp.join("unrelated"), "x").unwrap();
        remove_shelters(&tmp).unwrap();
        assert!(!tmp.join(name).exists());
        assert!(!tmp.join(format!("{name}.unreadable.1")).exists());
        assert!(tmp.join("unrelated").exists());

        remove_shelters(&tmp.join("gone")).unwrap();
        let err = remove_shelters(&tmp.join("unrelated")).unwrap_err();
        assert!(format!("{err:#}").contains("list the preserved values"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// The credentials of a parseable file this build cannot read as a config:
    /// the admin token and its choice, the API keys that read, and the legacy
    /// single keys when no list came out of it.
    #[test]
    fn credentials_of_an_unreadable_config_are_salvaged_as_the_boot_reads_them() {
        let mut config = default_config_without_key();
        let content = format!(
            "[server]\nauth_token = \"tok\"\nauth_enabled = true\n{}{}[tokens]\nanthropic = \"sk-old\"\n",
            api_key_toml("1", "sk-good", "true"),
            api_key_toml("2", "sk-bad", "\"yes\""),
        );
        // An invalid TOML file gives nothing.
        assert_eq!(salvage_credentials("[tokens", &mut config), 0);
        assert_eq!(salvage_credentials(&content, &mut config), 2);
        assert_eq!(config.server.auth_token.as_deref(), Some("tok"));
        assert!(config.server.auth_enabled);
        assert_eq!(config.tokens.keys.len(), 1);
        assert_eq!(config.tokens.keys[0].value, "sk-good");

        let mut legacy = default_config_without_key();
        let n = salvage_credentials(
            "[tokens]\nanthropic = \"sk-a\"\nopenai = \"\"\ngoogle = \"sk-g\"\n",
            &mut legacy,
        );
        assert_eq!(n, 2);
        let providers: Vec<&str> = legacy
            .tokens
            .keys
            .iter()
            .map(|k| k.provider.as_str())
            .collect();
        assert_eq!(providers, ["anthropic", "google"]);
        assert!(legacy.tokens.keys.iter().all(|k| k.active));
    }

    /// KT-1513 — a file with no Kronn section in it (a foreign file) has
    /// nothing to salvage: it is kept aside whole and the notice says the
    /// settings start over.
    #[tokio::test]
    #[serial]
    async fn a_file_without_any_known_section_is_kept_aside_and_starts_over() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("foreign-file");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        let vault_key = install_key(&tmp);
        std::fs::write(tmp.join(CONFIG_FILE), "future_only = 1\n").unwrap();
        let loaded = load().await.unwrap().expect("a config, not a first run");
        assert_eq!(loaded.server.port, default_config().server.port);
        assert!(loaded.encryption_secret.is_none());
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(notice.contains("not a configuration"), "{notice}");
        assert!(notice.contains("settings start over"), "{notice}");
        assert!(!notice.contains("credential"), "{notice}");
        assert!(!tmp.join(CONFIG_FILE).exists());
        assert_eq!(aside_text(&tmp, &vault_key), "future_only = 1\n");
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a file broken in structure that also holds a value this build
    /// does not know: the readable sections come back, and the notice names
    /// the value it left out next to the set-aside copy.
    #[tokio::test]
    #[serial]
    async fn a_broken_file_with_an_unknown_value_names_it_in_the_notice() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("broken-and-unknown");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        install_key(&tmp);
        std::fs::write(
            tmp.join(CONFIG_FILE),
            "broken = [\n[server]\nport = 4242\n[comfyui]\nimage_family = \"flux9_future\"\n",
        )
        .unwrap();
        let loaded = load().await.unwrap().expect("settings, not a first run");
        assert_eq!(loaded.server.port, 4242);
        assert_eq!(loaded.comfyui.image_family, None);
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(notice.contains("comfyui.image_family"), "{notice}");
        assert!(notice.contains("config.toml.corrupt."), "{notice}");
        // The live file keeps the value for the next save.
        let live = std::fs::read_to_string(tmp.join(CONFIG_FILE)).unwrap();
        assert!(live.contains("flux9_future"), "{live}");
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-1513 — a file with no readable line at all has nothing to salvage:
    /// kept aside whole, the settings start over, and the notice says why.
    #[tokio::test]
    #[serial]
    async fn a_file_that_is_not_toml_at_all_is_kept_aside_and_starts_over() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("not-toml");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(tmp.join(CONFIG_FILE), "=== not a config ===\n").unwrap();
        let loaded = load().await.unwrap().expect("a config, not a first run");
        assert_eq!(loaded.server.port, default_config().server.port);
        let notice = set_aside_notice(&tmp).expect("recorded");
        assert!(notice.contains("not valid TOML"), "{notice}");
        assert!(notice.contains("settings start over"), "{notice}");
        assert!(!tmp.join(CONFIG_FILE).exists());
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        release_disk_key(&tmp);
        preserve(&tmp, Default::default());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A config.toml that cannot be moved aside is an error, never a silent
    /// success: the original stays where it is.
    #[test]
    fn a_config_that_cannot_be_set_aside_is_an_error() {
        let tmp = scratch_dir("aside-fails");
        let err = set_aside_unreadable_config(&tmp, &tmp.join(CONFIG_FILE)).unwrap_err();
        assert!(format!("{err:#}").contains("move the unreadable config.toml aside"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_disk_key_is_read_only_from_a_file_that_parses() {
        let tmp = scratch_dir("disk-key");
        assert!(read_disk_key(&tmp).is_err());
        std::fs::write(tmp.join(CONFIG_FILE), "[tokens\n").unwrap();
        assert!(read_disk_key(&tmp).is_err());
        std::fs::write(tmp.join(CONFIG_FILE), "encryption_secret = \"ab\"\n").unwrap();
        assert_eq!(read_disk_key(&tmp).unwrap().as_deref(), Some("ab"));
        std::fs::write(tmp.join(CONFIG_FILE), "[server]\nport = 1\n").unwrap();
        assert_eq!(read_disk_key(&tmp).unwrap(), None);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// C2-31 — only an empty or key-only file counts as "key only".
    #[test]
    fn only_a_key_only_file_is_read_as_key_only() {
        assert_eq!(key_only_file("").unwrap(), Some(None));
        assert_eq!(
            key_only_file("encryption_secret = \"ab\"\n").unwrap(),
            Some(Some("ab".into()))
        );
        assert_eq!(
            key_only_file("[tokens]\nanthropic = \"sk\"\n").unwrap(),
            None
        );
        assert_eq!(key_only_file("language = \"fr\"\n").unwrap(), None);
    }

    /// KT-1528 — the errors of `key_only_file` and `read_disk_key` never carry the
    /// source line of a damaged file, however they are formatted (`{:#}`, `{:?}`):
    /// that line is the key or a token.
    #[test]
    fn a_damaged_file_errors_without_its_source_line() {
        let key = "0123456789abcdef".repeat(4);
        let damaged = [
            format!("encryption_secret = \"{key}\nlanguage = \"fr\"\n"),
            "[tokens]\nanthropic = \"sk-clear-d\n".to_string(),
        ];
        let tmp = scratch_dir("damaged-errors");
        for text in &damaged {
            let shown = |e: anyhow::Error| format!("{e:#} {e:?}");
            let err = key_only_file(text).unwrap_err();
            let shown_key_only = shown(err);
            std::fs::write(tmp.join(CONFIG_FILE), text).unwrap();
            let shown_disk = shown(read_disk_key(&tmp).unwrap_err());
            for shown in [&shown_key_only, &shown_disk] {
                assert!(!shown.contains(&key), "{shown}");
                assert!(!shown.contains("sk-clear"), "{shown}");
                assert!(shown.contains("line"), "kept the position: {shown}");
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn write_config_atomic_writes_and_leaves_no_temp() {
        let dir = scratch_dir("atomic");
        let path = dir.join(CONFIG_FILE);
        write_config_atomic(&dir, &path, b"port = 3140\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "port = 3140\n");
        let has_tmp = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".tmp"));
        assert!(!has_tmp, "atomic write must leave no .tmp behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    fn write_config_atomic_sets_file_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch_dir("atomic0600");
        let path = dir.join(CONFIG_FILE);
        write_config_atomic(&dir, &path, b"x = 1").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "config file must be 0600");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_config_atomic_errors_when_dir_missing() {
        // Covers the File::create error path (root-independent).
        let dir = scratch_dir("atomicmissing");
        let path = dir.join(CONFIG_FILE);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            write_config_atomic(&dir, &path, b"x = 1\n").is_err(),
            "writing into a missing dir must error, not panic"
        );
    }

    #[test]
    fn write_config_atomic_leaves_original_when_rename_fails() {
        // Make `path` a NON-EMPTY dir so rename(temp, path) fails — proves the
        // pre-existing target is untouched on failure and the temp is cleaned up.
        let dir = scratch_dir("atomicrename");
        let path = dir.join(CONFIG_FILE);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("marker"), b"keep").unwrap();
        assert!(
            write_config_atomic(&dir, &path, b"new = 1\n").is_err(),
            "rename over a non-empty dir must fail"
        );
        assert_eq!(
            std::fs::read_to_string(path.join("marker")).unwrap(),
            "keep",
            "the pre-existing target must be untouched on failure"
        );
        let has_tmp = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains(".tmp"));
        assert!(!has_tmp, "temp must be removed when the rename fails");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[serial] // lock path derives from KRONN_DATA_DIR — races the env-mutating tests
    fn data_dir_lock_is_exclusive() {
        let dir = scratch_dir("lock");
        let g1 = acquire_lock_in(&dir).expect("first exclusive lock must succeed");
        assert!(
            acquire_lock_in(&dir).is_err(),
            "a second exclusive lock on the same data dir must be refused"
        );
        drop(g1); // releasing lets a later acquire succeed
                  // Retry briefly: under full-suite load the re-open can hit transient
                  // resource errors (EMFILE from parallel git/sqlite fds). A genuinely
                  // stuck lock still fails after the window — with the REAL error shown.
        let mut last_err = None;
        for _ in 0..20 {
            match acquire_lock_in(&dir) {
                Ok(_) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
        assert!(
            last_err.is_none(),
            "lock must be re-acquirable after release: {last_err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[serial]
    fn data_dir_lock_resolves_the_configured_data_directory() {
        let dir = scratch_dir("configured-lock");
        let previous_data_dir = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", &dir);

        let first = acquire_data_dir_lock().expect("configured data-dir lock must succeed");
        assert!(
            acquire_data_dir_lock().is_err(),
            "the public lock entry point must protect the configured data directory"
        );
        drop(first);

        match previous_data_dir {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// I1 — `load()` must NEVER mint a key when the field is missing. That silent
    /// regeneration is exactly what orphaned every secret in the 2026-06-30
    /// incident. The DB-aware reconciler owns key resolution now.
    #[tokio::test]
    #[serial]
    async fn load_does_not_regenerate_a_missing_encryption_secret() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("noregen");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let mut cfg = default_config();
        cfg.server.auth_token = Some("tok".into()); // avoid the auth-gen re-save path
        cfg.encryption_secret = None; // simulate a config that lost its key
        save(&cfg).await.expect("save must succeed");

        let loaded = load().await.expect("load Ok").expect("Some after save");
        assert!(
            loaded.encryption_secret.is_none(),
            "load() MUST NOT generate a key when the field is missing (I1)"
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[serial]
    async fn load_keeps_an_existing_encryption_secret() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("keepsecret");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        // A 0.14.2 file carries the key; the struct never writes it.
        let mut cfg = default_config();
        let secret = cfg.encryption_secret.clone().expect("default has a secret");
        cfg.server.auth_token = Some("tok".into());
        let legacy = format!(
            "encryption_secret = \"{secret}\"\n{}",
            toml::to_string_pretty(&cfg).unwrap()
        );
        std::fs::write(tmp.join(CONFIG_FILE), legacy).unwrap();

        let loaded = load().await.expect("load Ok").expect("Some after save");
        assert_eq!(
            loaded.encryption_secret.as_deref(),
            Some(secret.as_str()),
            "an existing secret must be preserved verbatim across load"
        );
        // Kept on re-save until the reconciler releases it...
        save(&loaded).await.unwrap();
        let reread = load().await.unwrap().unwrap();
        assert_eq!(reread.encryption_secret.as_deref(), Some(secret.as_str()));
        // ...then gone from the file, although the live config still holds it.
        assert!(release_disk_key(&tmp));
        assert!(!release_disk_key(&tmp), "already released");
        save(&reread).await.unwrap();
        let text = std::fs::read_to_string(tmp.join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("encryption_secret"), "{text}");
        assert!(!text.contains(&secret));

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// KT-405 — the per-model context override must survive an actual
    /// save/load round trip through the real config file, not just serde's
    /// in-memory (de)serialization: an empty map is the common case and must
    /// not become `None`/error on an older config that never had the key.
    #[tokio::test]
    #[serial]
    async fn ollama_context_overrides_round_trip_through_the_real_config_file() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("ollama-ctx-overrides");
        let previous_data_dir = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let mut cfg = default_config();
        cfg.server
            .ollama_context_overrides
            .insert("qwen3.8:27b-mlx".to_string(), 100_000);
        cfg.server
            .ollama_context_overrides
            .insert("gemma4:12b-mlx".to_string(), 40_000);
        save(&cfg).await.unwrap();

        let loaded = load().await.unwrap().expect("config was just saved");
        assert_eq!(
            loaded
                .server
                .ollama_context_overrides
                .get("qwen3.8:27b-mlx"),
            Some(&100_000)
        );
        assert_eq!(
            loaded.server.ollama_context_overrides.get("gemma4:12b-mlx"),
            Some(&40_000)
        );

        // An older config.toml with no such key at all — not merely an empty
        // table — must still load: the field is genuinely new.
        let path = tmp.join("config.toml");
        let raw = std::fs::read_to_string(&path).unwrap();
        let stripped: String = raw
            .lines()
            .filter(|line| !line.contains("ollama_context_overrides"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !stripped.contains("ollama_context_overrides"),
            "sanity: the key is really gone from the written file"
        );
        std::fs::write(&path, stripped).unwrap();
        let reloaded = load().await.unwrap().expect("config still loads");
        assert!(reloaded.server.ollama_context_overrides.is_empty());

        match previous_data_dir {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Legacy single-key fields (`tokens.anthropic/openai/google`) must migrate
    /// into the multi-key `keys[]` on load, and the legacy fields get cleared.
    #[tokio::test]
    #[serial]
    async fn load_migrates_legacy_single_keys_to_multikey() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("legacymig");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        // The legacy fields are `skip_serializing`, so we can't round-trip them
        // through save(); write a raw config.toml with the legacy line injected
        // under [tokens] — exactly the shape an OLD Kronn wrote.
        let mut cfg = default_config();
        cfg.server.auth_token = Some("tok".into());
        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        let injected =
            toml_str.replacen("[tokens]\n", "[tokens]\nanthropic = \"sk-ant-legacy\"\n", 1);
        assert!(
            injected.contains("anthropic = \"sk-ant-legacy\""),
            "injection sanity"
        );
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(config_path().unwrap(), injected).unwrap();

        let loaded = load().await.expect("load Ok").expect("Some after save");
        assert_eq!(loaded.tokens.keys.len(), 1, "one legacy key must migrate");
        assert_eq!(loaded.tokens.keys[0].provider, "anthropic");
        assert_eq!(loaded.tokens.keys[0].value, "sk-ant-legacy");
        assert!(
            loaded.tokens.anthropic.is_none(),
            "legacy field must be cleared"
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[serial]
    async fn desktop_runtime_port_is_not_saved_for_the_next_cli_start() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = tempfile::tempdir().unwrap();
        let previous_dir = crate::core::child_env::var_os("KRONN_DATA_DIR");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.path());

        for saved_port in [3140, 4242] {
            let mut desktop = default_config();
            desktop.server.port = saved_port;
            desktop.server.runtime_port = Some(53591);
            desktop.server.pseudo = Some("Desktop setting retained".into());
            save(&desktop).await.unwrap();

            let cli = load().await.unwrap().unwrap();
            assert_eq!(cli.server.port, saved_port);
            assert_eq!(cli.server.listening_port(), saved_port);
            assert_eq!(cli.server.runtime_port, None);
            assert_eq!(cli.server.pseudo, desktop.server.pseudo);
            // The in-memory key is never serialized from the struct.
            assert_eq!(cli.encryption_secret, None);
            assert_eq!(desktop.server.listening_port(), 53591);
            let persisted = fs::read_to_string(config_path().unwrap()).await.unwrap();
            assert!(!persisted.contains("runtime_port"));
        }

        match previous_dir {
            Some(value) => crate::core::child_env::set_var("KRONN_DATA_DIR", value),
            None => crate::core::child_env::remove_var("KRONN_DATA_DIR"),
        }
    }

    /// Atomic rename guarantees a concurrent flurry of `save()` never yields a
    /// torn, unparseable config — `load()` always parses cleanly.
    #[tokio::test]
    #[serial]
    async fn concurrent_saves_never_produce_a_torn_config() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("concurrent");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let base = default_config();
        let mut handles = Vec::new();
        for i in 0..8u16 {
            let mut c = base.clone();
            c.server.port = 3000 + i;
            handles.push(tokio::spawn(async move { save(&c).await }));
        }
        for h in handles {
            h.await.expect("task join").expect("save must succeed");
        }

        // The payoff: the final file is always fully parseable (never torn).
        let loaded = load()
            .await
            .expect("load Ok")
            .expect("Some after concurrent saves");
        assert!(
            (3000..3008).contains(&loaded.server.port),
            "a complete config must be readable after concurrent saves"
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// A Batman unlock writes "batman" into config.unlocked_profiles AND
    /// persists — a backend restart must NOT reset it. Also checks
    /// secret_themes round-trips (operator-local plaintext overrides).
    #[tokio::test]
    #[serial]
    async fn secret_theme_fields_survive_save_and_reload() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!(
            "kronn-secret-fields-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let mut cfg = default_config();
        cfg.unlocked_profiles.push("batman".into());
        cfg.secret_themes
            .insert("matrix".into(), "some-local-code".into());
        save(&cfg).await.expect("save must succeed");

        let reloaded = load().await.expect("load Ok").expect("Some after save");
        assert!(
            reloaded.unlocked_profiles.iter().any(|p| p == "batman"),
            "unlocked_profiles lost across save/load: {:?}",
            reloaded.unlocked_profiles
        );
        assert_eq!(
            reloaded.secret_themes.get("matrix").map(String::as_str),
            Some("some-local-code"),
            "secret_themes.matrix lost across save/load: {:?}",
            reloaded.secret_themes
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// `load()` no longer mints an auth token nor resets `auth_enabled`: the
    /// token lives in the encrypted credential store, read after the DB opens
    /// (`credential_store::boot` generates one only when none exists anywhere).
    #[tokio::test]
    #[serial]
    async fn load_does_not_generate_an_auth_token_nor_touch_auth_enabled() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("noauthgen");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let mut cfg = default_config();
        cfg.server.auth_token = None;
        cfg.server.auth_enabled = true;
        save(&cfg).await.expect("save must succeed");

        let loaded = load().await.expect("load Ok").expect("Some after save");
        assert!(loaded.server.auth_token.is_none());
        assert!(loaded.server.auth_enabled, "the saved choice is kept");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn disk_toml_puts_a_retained_key_first_and_strips_credentials_on_request() {
        let dir = scratch_dir("disktoml");
        let mut cfg = default_config();
        cfg.server.auth_token = Some("tok-value".into());
        cfg.tokens.keys.push(ApiKey {
            id: "k".into(),
            name: "n".into(),
            provider: "anthropic".into(),
            value: "sk-value".into(),
            active: true,
        });
        let plain = disk_toml(&cfg, &dir, false).unwrap();
        assert!(plain.contains("tok-value") && plain.contains("sk-value"));
        assert!(!plain.contains("encryption_secret"));

        retain_disk_key(&dir, "abcd");
        let stripped = disk_toml(&cfg, &dir, true).unwrap();
        release_disk_key(&dir);
        assert!(stripped.starts_with("encryption_secret = \"abcd\"\n"));
        assert!(!stripped.contains("tok-value") && !stripped.contains("sk-value"));
        let parsed: AppConfig = toml::from_str(&stripped).unwrap();
        assert_eq!(parsed.encryption_secret.as_deref(), Some("abcd"));
        assert!(parsed.tokens.keys.is_empty());
        assert!(parsed.server.auth_token.is_none());
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    #[serial]
    async fn save_chmods_dir_700_and_file_600_on_unix() {
        let _lock = ENV_LOCK.lock().await;
        // Real save() round-trip via KRONN_DATA_DIR override so we don't
        // touch the user's real ~/.config/kronn during tests.
        use std::os::unix::fs::PermissionsExt;

        let tmp = std::env::temp_dir().join(format!("kronn-config-perms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let cfg = default_config();
        save(&cfg).await.expect("save must succeed");

        let dir_meta = std::fs::metadata(&tmp).unwrap();
        let dir_mode = dir_meta.permissions().mode() & 0o777;
        assert_eq!(
            dir_mode, 0o700,
            "config dir must be 0700 on Unix, got {:o}",
            dir_mode
        );

        let file_meta = std::fs::metadata(tmp.join("config.toml")).unwrap();
        let file_mode = file_meta.permissions().mode() & 0o777;
        assert_eq!(
            file_mode, 0o600,
            "config.toml must be 0600 on Unix (contains auth_token + encryption_secret), got {:o}",
            file_mode
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[serial]
    async fn load_returns_none_when_no_config_file() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!(
            "kronn-load-none-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let loaded = load().await.expect("load must succeed even with no file");
        assert!(
            loaded.is_none(),
            "absent config file must return None, got {loaded:?}"
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[serial]
    async fn is_first_run_true_before_any_save() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!(
            "kronn-first-run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let first = is_first_run().await.expect("first_run check");
        assert!(first, "with no config file, is_first_run must be true");

        let cfg = default_config();
        save(&cfg).await.expect("save");

        let still_first = is_first_run().await.expect("first_run after save");
        assert!(!still_first, "after a save, is_first_run must be false");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[serial]
    async fn save_then_load_preserves_default_scan_ignores() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!(
            "kronn-scan-ignore-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let cfg = default_config();
        save(&cfg).await.expect("save");
        let loaded = load().await.expect("load").expect("Some");

        // Default ignore list must roundtrip — these strings are checked
        // against during scans so a serialization drop would silently scan
        // node_modules / .git / target etc.
        for needle in [
            "node_modules",
            ".git",
            "target",
            "dist",
            ".cache",
            ".rustup",
        ] {
            assert!(
                loaded.scan.ignore.iter().any(|s| s == needle),
                "loaded scan.ignore must contain {needle:?} ; got {:?}",
                loaded.scan.ignore
            );
        }
        assert_eq!(loaded.scan.scan_depth, 4, "scan_depth must default to 4");

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[serial]
    async fn save_preserves_anti_hallucination_mode_and_default_tier() {
        // 0.8.7 + 0.8.6 fields that should NEVER be dropped on roundtrip.
        let _lock = ENV_LOCK.lock().await;
        let tmp = std::env::temp_dir().join(format!(
            "kronn-anti-hallu-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());

        let mut cfg = default_config();
        cfg.server.anti_hallucination_mode = "strict".into();
        cfg.server.default_model_tier = ModelTier::Reasoning;
        save(&cfg).await.expect("save");

        let loaded = load().await.expect("load").expect("Some");
        assert_eq!(loaded.server.anti_hallucination_mode, "strict");
        assert!(
            matches!(loaded.server.default_model_tier, ModelTier::Reasoning),
            "default_model_tier dropped on save/load: {:?}",
            loaded.server.default_model_tier
        );

        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn an_env_auth_token_enables_auth_through_the_config() {
        let mut server = default_config().server;
        server.auth_token = None;
        server.auth_enabled = false;
        adopt_env_auth_token(&mut server, Some("op-token".into()));
        assert_eq!(server.auth_token.as_deref(), Some("op-token"));
        assert!(server.auth_enabled);

        // The configured token wins over a differing env one.
        adopt_env_auth_token(&mut server, Some("other".into()));
        assert_eq!(server.auth_token.as_deref(), Some("op-token"));

        // Empty or absent: nothing changes.
        let mut untouched = default_config().server;
        untouched.auth_enabled = false;
        let before = untouched.auth_token.clone();
        adopt_env_auth_token(&mut untouched, Some(String::new()));
        adopt_env_auth_token(&mut untouched, None);
        assert_eq!(untouched.auth_token, before);
        assert!(!untouched.auth_enabled);
    }

    /// A secret pinned through the environment is flagged at start: its
    /// original environment block stays readable by same-user processes.
    #[test]
    fn env_pinned_secrets_are_warned_about() {
        assert!(env_secret_warnings(false, false).is_empty());
        let both = env_secret_warnings(true, true);
        assert_eq!(both.len(), 2);
        assert!(both[0].contains("KRONN_AUTH_TOKEN") && both[1].contains("KRONN_ENCRYPTION_KEK"));
        for main in [
            crate::core::test_mode::repository_source("src/main.rs"),
            crate::core::test_mode::repository_source("../desktop/src-tauri/src/main.rs"),
        ] {
            assert!(main.contains("warn_secrets_taken_from_env("));
        }
    }

    /// The backend no longer puts its admin token into its own environment,
    /// where every child process would inherit it (KT-1006).
    #[test]
    fn main_never_exports_the_admin_token() {
        let main = crate::core::test_mode::repository_source("src/main.rs");
        assert!(!main.contains("set_var(\"KRONN_AUTH_TOKEN\""));
        // `take_env_auth_token` reads and removes it (behaviour tested in
        // credential_store::tests::an_env_auth_token_is_stored_encrypted...).
        assert!(main.contains("take_env_auth_token()"));
    }

    /// Each agent reads its own `[agents.<key>]` table and no other one.
    #[test]
    fn every_agent_reads_only_its_own_full_access_table() {
        use crate::models::AgentType;
        let agents = [
            (AgentType::ClaudeCode, "claude_code"),
            (AgentType::Codex, "codex"),
            (AgentType::OpenCode, "open_code"),
            (AgentType::GeminiCli, "gemini_cli"),
            (AgentType::Kiro, "kiro"),
            (AgentType::Vibe, "vibe"),
            (AgentType::CopilotCli, "copilot_cli"),
            (AgentType::Ollama, "ollama"),
            (AgentType::LiteLlm, "lite_llm"),
            (AgentType::Nvidia, "nvidia"),
        ];
        for (_, key) in &agents {
            let content = format!("[agents.{key}]\nfull_access = true\n");
            for (agent, other) in &agents {
                assert_eq!(
                    saved_full_access_in(&content, agent),
                    key == other,
                    "{agent:?} reading [agents.{key}]"
                );
            }
            assert!(!saved_full_access_in(&content, &AgentType::Custom));
        }
    }

    /// A real config.toml is rewritten with its settings and the retained key;
    /// with no real config and no retained key, nothing is written.
    #[test]
    fn write_key_copy_now_keeps_a_real_config_and_never_writes_without_a_key() {
        let dir = scratch_dir("key-copy");
        let mut config = default_config_without_key();
        config.server.port = 4242;
        write_key_copy_now(&dir, &config).unwrap();
        assert!(!dir.join(CONFIG_FILE).exists(), "nothing to write");

        std::fs::write(dir.join(CONFIG_FILE), "[server]\nport = 3140\n").unwrap();
        let key = crate::core::crypto::generate_secret();
        retain_disk_key(&dir, &key);
        write_key_copy_now(&dir, &config).unwrap();
        assert_eq!(read_disk_key(&dir).unwrap().as_deref(), Some(key.as_str()));
        let written: AppConfig =
            toml::from_str(&std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap()).unwrap();
        assert_eq!(written.server.port, 4242, "the settings in memory are kept");
        release_disk_key(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Without a retained key, a reset removes config.toml, accepts an
    /// already-missing file, and reports a file it cannot remove.
    #[tokio::test]
    #[serial]
    async fn reset_without_a_retained_key_removes_the_config() {
        let _lock = ENV_LOCK.lock().await;
        let tmp = scratch_dir("reset-no-key");
        crate::core::child_env::set_var("KRONN_DATA_DIR", tmp.to_str().unwrap());
        std::fs::write(tmp.join(CONFIG_FILE), "[server]\nport = 3140\n").unwrap();
        reset_to_key_only().await.unwrap();
        assert!(!tmp.join(CONFIG_FILE).exists());
        reset_to_key_only().await.unwrap();

        std::fs::create_dir(tmp.join(CONFIG_FILE)).unwrap();
        std::fs::write(tmp.join(CONFIG_FILE).join("marker"), "keep").unwrap();
        let result = reset_to_key_only().await;
        crate::core::child_env::remove_var("KRONN_DATA_DIR");
        assert!(result.is_err(), "an unremovable config.toml is an error");
        assert!(tmp.join(CONFIG_FILE).join("marker").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
