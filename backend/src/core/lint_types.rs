//! Lint defaults and card diagnostics shared with configuration and message storage.
use ts_rs::TS;

/// The default mode when nothing has been configured yet.
pub const DEFAULT_MODE_STR: &str = "warn";

/// A `kronn-question` fence that no card could be recorded from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, TS)]
#[ts(export)]
pub struct InvalidCard {
    /// The fence's `key`, when it could still be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
    pub reason: String,
}
