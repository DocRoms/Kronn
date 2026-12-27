//! KT-1496 — the grant the screen obtains once the code is typed.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A code, to exchange for a grant on one route and one object.
#[derive(Clone, Deserialize, TS)]
#[ts(export)]
pub struct StrongGrantRequest {
    /// The HTTP method of the protected call, e.g. `DELETE`.
    pub method: String,
    /// The path of the protected call, e.g. `/api/mcps/configs/abc/reveal`.
    pub path: String,
    /// The current code of the authenticator, or a recovery code. The
    /// `X-Kronn-Confirm` header works as well.
    #[serde(default)]
    pub code: Option<String>,
}
crate::debug_without_secrets!(StrongGrantRequest { method, path; masked: code });

/// A single-use grant for the one call it names.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StrongGrant {
    /// Sent as `X-Kronn-Grant` on the protected call.
    pub grant: String,
    pub expires_in_secs: u32,
    /// KT-2152 — the code stays valid for this tab, when the setting says so and
    /// the call is one it covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code_window: Option<StrongCodeWindow>,
}
crate::debug_without_secrets!(StrongGrant { expires_in_secs, code_window; masked: grant });

/// KT-2152 — a code that stays valid for the tab that typed it.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StrongCodeWindow {
    /// Sent as `X-Kronn-Code-Window` on a covered call. Kept in memory only.
    pub token: String,
    pub valid_for_secs: u32,
    /// Its code was typed to approve a command, so it confirms the next ones.
    pub approves: bool,
}
crate::debug_without_secrets!(StrongCodeWindow { valid_for_secs, approves; masked: token });

/// KT-2152 — what a code is worth on one call, for the dialog that asks for it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StrongCodeWorth {
    /// Seconds a code stays valid; 0 when it is single use, by the setting.
    pub valid_for_secs: u32,
    /// `None`: this call takes a new code each time.
    pub covered: Option<StrongCodeCovered>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum StrongCodeCovered {
    /// Shows a value: passes with no dialog while the code is valid.
    Show,
    /// The user confirms it in the dialog, without typing the code.
    Confirm,
    /// The same, when the valid code was typed to approve a command.
    Approve,
}
