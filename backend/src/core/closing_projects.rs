//! KT-2096 — the projects whose folder is being deleted: nothing new starts in
//! them until the deletion has ended or given up.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

static CLOSING: LazyLock<Mutex<HashMap<String, Vec<PathBuf>>>> = LazyLock::new(Default::default);

/// Keeps a project closed for as long as it lives.
#[must_use]
#[derive(Debug)]
pub struct ClosingProject(String);

impl ClosingProject {
    /// `None` when the project is already closing. `folders` are the forms its
    /// path is written in.
    pub fn close(project_id: &str, folders: Vec<PathBuf>) -> Option<Self> {
        let mut closing = CLOSING.lock().unwrap_or_else(PoisonError::into_inner);
        if closing.contains_key(project_id) {
            return None;
        }
        closing.insert(project_id.to_string(), folders);
        Some(Self(project_id.to_string()))
    }
}

impl Drop for ClosingProject {
    fn drop(&mut self) {
        CLOSING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Why nothing may start for this project, or in one of these folders. The
/// caller registers its work first, then asks: the deletion closes the project
/// first, then looks for registered work, so one of the two sees the other.
pub fn refusal(project_id: Option<&str>, folders: &[&str]) -> Option<&'static str> {
    let closing = CLOSING.lock().unwrap_or_else(PoisonError::into_inner);
    closing
        .iter()
        .any(|(id, closed)| {
            project_id == Some(id.as_str())
                || folders.iter().any(|folder| {
                    closed
                        .iter()
                        .any(|closed| Path::new(folder).starts_with(closed))
                })
        })
        .then_some("This project is being deleted with its folder: nothing starts in it.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closing_project_refuses_its_id_and_its_folder_until_dropped() {
        let folder = "/closing-test/site";
        let closing = ClosingProject::close("closing-test", vec![folder.into()]).unwrap();
        assert!(ClosingProject::close("closing-test", vec![]).is_none());
        assert!(refusal(Some("closing-test"), &[]).is_some());
        assert!(refusal(None, &["/closing-test/site/sub"]).is_some());
        assert!(refusal(Some("other"), &["/closing-test/site-2", ""]).is_none());
        drop(closing);
        assert!(refusal(Some("closing-test"), &[folder]).is_none());
    }
}
