//! KT-2152 — a code that stays valid for a while, for the tab that typed it.
//!
//! Off by default (`server.strong_code_valid_secs`). A code typed on the screen
//! for a covered call opens a window and hands its token to that tab, which
//! keeps it in memory only. The token spares typing the code again, and nothing
//! else: showing a value passes directly, any other covered call still says it
//! was confirmed. A route that is not listed here always takes a new code.
//! A window ends at a fixed time, whatever is done with it, and lives in this
//! process's memory, so a restart ends it too.

use std::collections::HashMap;
use std::sync::Mutex;

/// The token of a window, on the call it proves.
pub const WINDOW_HEADER: &str = "x-kronn-code-window";
/// `1`: the user confirmed this very call in the dialog.
pub const CONFIRMED_HEADER: &str = "x-kronn-code-window-confirmed";
/// The longest a code can stay valid.
pub const MAX_VALID_SECS: u32 = 15 * 60;
/// Windows open at once, one per tab: the first to end is dropped.
const MAX_WINDOWS: usize = 16;
const PREFIX: &str = "kcw_";

/// What a valid window is worth on a route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Covered {
    /// Shows a value in the interface: nothing more is asked.
    Show,
    /// The user confirms the call, without the code.
    Confirm,
    /// Approves a command: confirmed too, and only by a code typed for one.
    /// A code typed to read a value never runs anything (KT-2713).
    Approve,
}

/// Every route a window covers. A route that can also widen what an agent
/// reaches, change where a credential is sent, destroy, or export the whole
/// configuration does not belong here.
const COVERED: &[(&str, &str, Covered)] = &[
    ("POST", "/api/mcps/configs/{id}/reveal", Covered::Show),
    (
        "POST",
        "/api/external-api/connections/{id}/reveal",
        Covered::Show,
    ),
    (
        "POST",
        "/api/execution-context/{run_kind}/{run_id}/reveal",
        Covered::Show,
    ),
    ("POST", "/api/mcps/bundles/export", Covered::Confirm),
    ("POST", "/api/exports/{approval}/kept", Covered::Confirm),
    ("POST", "/api/workflows", Covered::Approve),
    ("POST", "/api/workflows/bundle/human", Covered::Approve),
    ("PUT", "/api/workflows/{id}", Covered::Approve),
    ("PATCH", "/api/workflows/{id}/step", Covered::Approve),
    ("POST", "/api/workflows/approve-lines", Covered::Approve),
    ("POST", "/api/quick-execs", Covered::Approve),
    ("PUT", "/api/quick-execs/{id}", Covered::Approve),
    ("POST", "/api/quick-execs/{id}/activate", Covered::Approve),
    ("POST", "/api/quick-execs/activate-batch", Covered::Approve),
];

/// What a window is worth on `method` and `path`, a route pattern or the path
/// of a call; `None` when it always takes a new code.
pub fn covered(method: &str, path: &str) -> Option<Covered> {
    let same = |pattern: &str| {
        let (mut wanted, mut given) = (pattern.split('/'), path.split('/'));
        loop {
            match (wanted.next(), given.next()) {
                (None, None) => return true,
                (Some(part), Some(value))
                    if part == value || (part.starts_with('{') && !value.is_empty()) => {}
                _ => return false,
            }
        }
    };
    COVERED
        .iter()
        .find(|(of, pattern, _)| method.eq_ignore_ascii_case(of) && same(pattern))
        .map(|(_, _, covered)| *covered)
}

/// The windows open, by token: the time each was opened, and whether its code
/// was typed to approve a command.
#[derive(Default)]
struct Windows {
    opened: HashMap<String, (u64, bool)>,
    /// How many times every window was closed.
    closed: u64,
}

fn windows() -> std::sync::MutexGuard<'static, Windows> {
    static WINDOWS: std::sync::OnceLock<Mutex<Windows>> = std::sync::OnceLock::new();
    WINDOWS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Seconds left of a window opened at `opened`, with the setting as it is now:
/// shortening it shortens the windows already open. A clock set back ends it.
fn left(opened: u64, valid_secs: u32, now: u64) -> u32 {
    let lasts = u64::from(valid_secs.min(MAX_VALID_SECS));
    now.checked_sub(opened)
        .and_then(|spent| lasts.checked_sub(spent))
        .unwrap_or(0) as u32
}

impl Windows {
    fn open(&mut self, valid_secs: u32, now: u64, epoch: u64, approves: bool) -> Option<String> {
        if valid_secs == 0 || self.closed != epoch {
            return None;
        }
        let mut bytes = [0u8; 32];
        crate::core::crypto::fill_random(&mut bytes);
        let token = format!(
            "{PREFIX}{}",
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let all = &mut self.opened;
        all.retain(|_, (opened, _)| left(*opened, valid_secs, now) > 0);
        while all.len() >= MAX_WINDOWS {
            let Some(oldest) = all
                .iter()
                .min_by_key(|(_, (opened, _))| *opened)
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            all.remove(&oldest);
        }
        all.insert(token.clone(), (now, approves));
        Some(token)
    }

    fn remaining(&mut self, token: &str, valid_secs: u32, now: u64) -> u32 {
        let token = token.trim();
        let opened = self.opened.get(token);
        let left = opened.map_or(0, |(at, _)| left(*at, valid_secs, now));
        if left == 0 {
            self.opened.remove(token);
        }
        left
    }

    fn approves(&self, token: &str) -> bool {
        self.opened.get(token.trim()).is_some_and(|(_, yes)| *yes)
    }

    fn close(&mut self, token: &str) {
        self.opened.remove(token.trim());
    }

    fn close_all(&mut self) {
        self.opened.clear();
        self.closed += 1;
    }
}

/// Read before a code is checked and given to [`open`]: a code accepted before
/// [`close_all`] opens nothing after it.
pub fn epoch() -> u64 {
    windows().closed
}

/// Open a window at `now`; `None` when a code is single use, or when every
/// window was closed since `epoch`.
pub fn open(valid_secs: u32, now: u64, epoch: u64, approves: bool) -> Option<String> {
    windows().open(valid_secs, now, epoch, approves)
}

/// Whether the code of the window `token` names was typed to approve a command.
pub fn approves(token: &str) -> bool {
    windows().approves(token)
}

/// Seconds left of the window `token` names; 0 when there is none.
pub fn remaining(token: &str, valid_secs: u32, now: u64) -> u32 {
    windows().remaining(token, valid_secs, now)
}

/// End the window `token` names.
pub fn close(token: &str) {
    windows().close(token);
}

/// End every window: the authenticator, an access level, the API token or the
/// setting changed, or too many wrong codes were typed.
pub fn close_all() {
    windows().close_all();
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    // Each test has its own windows: another test's `close_all` ends none of them.

    #[test]
    fn a_code_accepted_before_everything_closed_opens_nothing() {
        let mut all = Windows::default();
        let before = all.closed;
        all.close_all();
        assert_eq!(all.open(60, 5, before, false), None);
        assert!(all.open(60, 5, all.closed, false).is_some());
    }

    #[test]
    fn a_window_ends_at_a_fixed_time_and_never_lasts_over_the_limit() {
        let mut all = Windows::default();
        assert_eq!(all.open(0, 100, 0, false), None, "single use");
        let token = all.open(120, 100, 0, false).unwrap();
        assert_eq!(all.remaining(&token, 120, 100), 120);
        assert_eq!(all.remaining(&token, 120, 219), 1, "using it adds nothing");
        assert_eq!(all.remaining("kcw_other", 120, 100), 0);
        assert_eq!(
            all.remaining(&token, 60, 219),
            0,
            "the setting was shortened"
        );
        assert_eq!(
            all.remaining(&token, 120, 101),
            0,
            "an ended one stays ended"
        );
        let token = all.open(u32::MAX, 100, 0, false).unwrap();
        assert_eq!(all.remaining(&token, u32::MAX, 100), MAX_VALID_SECS);
        assert_eq!(
            all.remaining(&token, u32::MAX, 99),
            0,
            "the clock was set back"
        );
    }

    #[test]
    fn closing_ends_one_window_or_all() {
        let mut all = Windows::default();
        let (one, two) = (
            all.open(60, 5, 0, false).unwrap(),
            all.open(60, 5, 0, false).unwrap(),
        );
        all.close(&one);
        assert_eq!(all.remaining(&one, 60, 5), 0);
        assert_eq!(all.remaining(&two, 60, 5), 60);
        all.close_all();
        assert_eq!(all.remaining(&two, 60, 5), 0);
    }

    #[test]
    fn a_tab_beyond_the_limit_drops_the_oldest_window() {
        let mut all = Windows::default();
        let first = all.open(60, 1, 0, false).unwrap();
        let others: Vec<_> = (0..MAX_WINDOWS)
            .map(|_| all.open(60, 2, 0, false).unwrap())
            .collect();
        assert_eq!(all.remaining(&first, 60, 2), 0);
        assert!(others.iter().all(|token| all.remaining(token, 60, 2) > 0));
    }

    #[test]
    fn only_the_listed_routes_are_covered() {
        for (method, pattern, worth) in COVERED {
            assert_eq!(covered(method, pattern), Some(*worth));
            assert_eq!(covered("DELETE", pattern), None);
        }
        assert_eq!(
            covered("post", "/api/mcps/configs/abc/reveal"),
            Some(Covered::Show)
        );
        for other in [
            "/api/mcps/configs//reveal",
            "/api/mcps/configs/a/b/reveal",
            "/api/mcps/configs/a/reveal/",
            "/api/mcps/configs/a",
        ] {
            assert_eq!(covered("POST", other), None, "{other}");
        }
        // Every other protected route takes a new code, the owner's list first.
        use crate::core::strong_confirm::{ALWAYS, CONDITIONAL, SENSITIVE_DELETES};
        let mut left: Vec<String> = Vec::new();
        for (method, pattern) in ALWAYS.iter().chain(CONDITIONAL) {
            if covered(method, pattern).is_some() {
                left.push(format!("{method} {pattern}"));
            }
        }
        left.sort();
        let mut listed: Vec<String> = COVERED
            .iter()
            .map(|(method, pattern, _)| format!("{method} {pattern}"))
            .collect();
        listed.sort();
        assert_eq!(left, listed);
        assert!(SENSITIVE_DELETES
            .iter()
            .all(|pattern| covered("DELETE", pattern).is_none()));
    }
}
