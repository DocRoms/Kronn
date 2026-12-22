//! KT-2634 — a sign of life for a Codex turn that reasons without printing.
//!
//! `codex exec --json` prints nothing for a reasoning item that has no summary,
//! but Codex appends every finished item to the thread's session file. Its growth
//! is reported as activity. Only the size is read, never the content.
//!
//! Limit: an item is written once finished, so a single one longer than the
//! inactivity delay stays invisible.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use super::AcpSessionEvent;

pub(super) const POLL: Duration = Duration::from_secs(5);
/// Polls that each search a missing file; later only one in [`SEARCH_EVERY`]
/// does, since a search lists the whole session history.
const EAGER_SEARCHES: u32 = 6;
const SEARCH_EVERY: u32 = 12;

/// Where the `codex` this process starts keeps its sessions.
pub(super) fn codex_home() -> Option<PathBuf> {
    let set = |name| crate::core::child_env::var_os(name).filter(|value| !value.is_empty());
    set("CODEX_HOME").map(PathBuf::from).or_else(|| {
        set("HOME")
            .or_else(|| set("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".codex"))
    })
}

/// What tells a file from the one that replaced it under the same name.
#[cfg(unix)]
type FileId = (u64, u64);
#[cfg(not(unix))]
type FileId = Option<std::time::SystemTime>;

/// Identity and size of the ordinary file at `path`; a link is not followed.
fn identity_and_size(path: &Path) -> Option<(FileId, u64)> {
    let meta = std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.is_file())?;
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(not(unix))]
    let id = meta.created().ok();
    Some((id, meta.len()))
}

/// The session file of one thread.
struct SessionFile {
    sessions: PathBuf,
    thread: String,
    path: Option<PathBuf>,
    polls: u32,
    /// Identity and size at the last poll: the reference growth is measured
    /// from.
    last: Option<(FileId, u64)>,
}

impl SessionFile {
    fn new(home: &Path, thread: &str) -> Self {
        Self {
            sessions: home.join("sessions"),
            thread: thread.to_owned(),
            path: None,
            polls: 0,
            last: None,
        }
    }

    /// Whether the file grew since the last poll. A first sight, a replaced or
    /// a shortened file only sets a new reference.
    fn grew(&mut self) -> bool {
        if self.path.is_none() {
            if self.polls < EAGER_SEARCHES || self.polls.is_multiple_of(SEARCH_EVERY) {
                self.path = self.find();
            }
            self.polls = self.polls.saturating_add(1);
        }
        let seen = self.path.as_deref().and_then(identity_and_size);
        if seen.is_none() && self.path.take().is_some() {
            // Gone: a resumed thread may continue in another file.
            self.polls = 0;
        }
        let grew = matches!(
            (&self.last, &seen),
            (Some((id, before)), Some((same, now))) if id == same && now > before
        );
        self.last = seen;
        grew
    }

    /// `rollout-<time>-<thread>.jsonl`, or `…-<thread>_<rollout>.jsonl` after a
    /// revert. Two files for one thread are ambiguous: none is followed.
    fn find(&self) -> Option<PathBuf> {
        if self.thread.is_empty() {
            return None;
        }
        let (exact, reverted) = (
            format!("-{}.jsonl", self.thread),
            format!("-{}_", self.thread),
        );
        let mut folders = vec![self.sessions.clone()];
        let mut found = None;
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    folders.push(entry.path());
                }
                if !kind.is_file() {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let ours = name.starts_with("rollout-")
                    && (name.ends_with(&exact)
                        || (name.contains(&reverted) && name.ends_with(".jsonl")));
                if ours && found.replace(entry.path()).is_some() {
                    return None;
                }
            }
        }
        found
    }
}

/// Follows a thread's session file until dropped, with the turn.
pub(super) struct SessionWatch(tokio::task::JoinHandle<()>);

impl SessionWatch {
    /// `following` tells whether a file is being followed, for the stall reason.
    pub(super) fn start(
        home: &Path,
        thread: &str,
        poll: Duration,
        following: Arc<AtomicBool>,
        events: mpsc::Sender<AcpSessionEvent>,
    ) -> Self {
        let mut file = SessionFile::new(home, thread);
        Self(tokio::spawn(async move {
            loop {
                let polled = tokio::task::spawn_blocking(move || {
                    let grew = file.grew();
                    (file, grew)
                })
                .await;
                let Ok((back, grew)) = polled else { return };
                file = back;
                following.store(file.last.is_some(), Ordering::Relaxed);
                if grew && events.send(AcpSessionEvent::Activity).await.is_err() {
                    return;
                }
                tokio::time::sleep(poll).await;
            }
        }))
    }
}

impl Drop for SessionWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const DAY: &str = "sessions/2026/12/22";

    fn session(home: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(home.join(DAY)).unwrap();
        home.join(DAY)
            .join(format!("rollout-2026-12-22T10-00-00-{name}.jsonl"))
    }

    fn append(path: &Path, text: &str) {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
    }

    #[test]
    fn only_growth_after_the_first_sight_counts() {
        let home = tempfile::tempdir().unwrap();
        // A resumed thread: what an earlier turn wrote proves nothing.
        let path = session(home.path(), "th-1");
        append(&path, "an earlier turn");
        let mut file = SessionFile::new(home.path(), "th-1");
        assert!(!file.grew(), "first sight");
        assert!(!file.grew(), "silence");
        append(&path, "more");
        assert!(file.grew());
        assert!(!file.grew(), "one growth counts once");
    }

    #[test]
    fn a_file_that_comes_late_is_found_then_followed() {
        let home = tempfile::tempdir().unwrap();
        let mut file = SessionFile::new(home.path(), "th-1");
        assert!(!file.grew(), "no sessions folder yet");
        let path = session(home.path(), "th-1");
        append(&path, "first");
        assert!(!file.grew());
        append(&path, "second");
        assert!(file.grew());
    }

    #[test]
    fn a_missing_file_is_searched_less_and_less() {
        let home = tempfile::tempdir().unwrap();
        let mut file = SessionFile::new(home.path(), "th-1");
        for _ in 0..EAGER_SEARCHES {
            file.grew();
        }
        append(&session(home.path(), "th-1"), "late");
        file.grew();
        assert!(file.path.is_none(), "not searched at every poll any more");
        for _ in 0..SEARCH_EVERY {
            file.grew();
        }
        assert!(file.path.is_some(), "but still searched");
    }

    #[test]
    fn another_thread_growing_is_not_ours() {
        let home = tempfile::tempdir().unwrap();
        append(&session(home.path(), "th-1"), "ours");
        let others = ["th-2", "th-10", "th-2_th-1", "xth-1"].map(|name| session(home.path(), name));
        let mut file = SessionFile::new(home.path(), "th-1");
        for other in &others {
            append(other, "theirs");
        }
        file.grew();
        for other in &others {
            append(other, "theirs");
        }
        assert!(!file.grew());
        assert_eq!(file.path, Some(session(home.path(), "th-1")));
    }

    #[test]
    fn a_shortened_or_replaced_file_is_a_new_reference() {
        let home = tempfile::tempdir().unwrap();
        let path = session(home.path(), "th-1");
        append(&path, "a long first content");
        let mut file = SessionFile::new(home.path(), "th-1");
        file.grew();
        std::fs::write(&path, "short").unwrap();
        assert!(!file.grew(), "shortened");
        append(&path, " and on");
        assert!(file.grew());
        std::fs::remove_file(&path).unwrap();
        assert!(!file.grew(), "gone");
        append(&path, "a new file, longer than the one it replaces");
        assert!(!file.grew(), "found again");
        append(&path, "x");
        assert!(file.grew());
    }

    #[test]
    fn a_longer_file_renamed_over_ours_between_two_polls_is_no_growth() {
        let home = tempfile::tempdir().unwrap();
        let path = session(home.path(), "th-1");
        append(&path, "short");
        let mut file = SessionFile::new(home.path(), "th-1");
        file.grew();
        let next = home.path().join("next");
        std::fs::write(&next, "much longer than the first").unwrap();
        std::fs::rename(&next, &path).unwrap();
        assert!(!file.grew(), "replaced");
        append(&path, "x");
        assert!(file.grew());
    }

    #[test]
    fn a_thread_that_moves_to_another_file_is_found_again() {
        let home = tempfile::tempdir().unwrap();
        let path = session(home.path(), "th-1");
        append(&path, "before");
        let mut file = SessionFile::new(home.path(), "th-1");
        file.grew();
        std::fs::remove_file(&path).unwrap();
        let next = session(home.path(), "th-1_ro-2");
        append(&next, "after");
        file.grew();
        file.grew();
        append(&next, "x");
        assert!(file.grew());
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_link_is_never_followed() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("elsewhere");
        append(&target, "a");
        let path = session(home.path(), "th-1");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert_eq!(SessionFile::new(home.path(), "th-1").find(), None);

        // Nor when the followed file becomes one.
        std::fs::remove_file(&path).unwrap();
        append(&path, "a");
        let mut file = SessionFile::new(home.path(), "th-1");
        file.grew();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        file.grew();
        append(&target, "more");
        assert!(!file.grew());
    }

    #[test]
    fn a_reverted_thread_is_followed_unless_it_has_two_files() {
        let home = tempfile::tempdir().unwrap();
        let reverted = session(home.path(), "th-1_ro-9");
        append(&reverted, "after the revert");
        assert_eq!(
            SessionFile::new(home.path(), "th-1").find(),
            Some(reverted.clone())
        );

        let first = session(home.path(), "th-1");
        append(&first, "before the revert");
        let mut file = SessionFile::new(home.path(), "th-1");
        file.grew();
        append(&first, "x");
        append(&reverted, "x");
        assert!(!file.grew(), "ambiguous: neither is followed");
        assert_eq!(SessionFile::new(home.path(), "").find(), None);
    }

    #[tokio::test]
    async fn growth_is_reported_until_the_turn_ends() {
        let home = tempfile::tempdir().unwrap();
        let path = session(home.path(), "th-1");
        append(&path, "start");
        let (events, mut seen) = mpsc::channel(8);
        let following = Arc::new(AtomicBool::new(false));
        let watch = SessionWatch::start(
            home.path(),
            "th-1",
            Duration::from_millis(20),
            following.clone(),
            events,
        );
        let wait = Duration::from_secs(60);
        tokio::time::timeout(wait, async {
            while !following.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the file is found");
        append(&path, "more");
        let event = tokio::time::timeout(wait, seen.recv()).await.unwrap();
        assert_eq!(event, Some(AcpSessionEvent::Activity));
        drop(watch);
        // The watcher held the only sender: the channel closes with it.
        let end = tokio::time::timeout(wait, seen.recv()).await.unwrap();
        assert_eq!(end, None);
    }
}
