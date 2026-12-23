//! The saved UI language, available before loading all settings.
use crate::core::data_dir::config_path;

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
