// What the deterministic L0 scan (KT-2257) reports about an MCP server or a
// skill. There is no "safe" state on purpose: the scan only looks for known
// signals, so the best it can say is that it found none.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The state of one scanned subject. `NoSignal` is not a guarantee, and
/// `Unscanned` covers both "never scanned" and "not scanned completely".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ScanState {
    Blocked,
    Flagged,
    NoSignal,
    Unscanned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ScanSeverity {
    Flagged,
    Blocked,
}

/// One signal. `payload` is what the hidden or encoded content decodes to,
/// with every invisible code point written as `\u{…}`: plain text, to be
/// displayed escaped and never rendered as markup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ScanFinding {
    /// Stable rule id, e.g. `unicode.tag_chars`.
    pub rule: String,
    pub severity: ScanSeverity,
    /// Where: `SKILL.md`, `args[2]`, `tool "x" › description`…
    pub location: String,
    /// Byte offset in the located text, or in the decoded layer when `depth > 0`.
    pub offset: u32,
    /// 0 = the text itself; N = inside N layers of decoded base64.
    pub depth: u8,
    pub payload: String,
    /// Set where the reader is an agent: the payload is left out, so the scan
    /// never decodes hidden content for the model it is meant to protect.
    #[serde(default)]
    pub payload_withheld: bool,
}

/// KT-2340 — why part of a subject was not scanned, as a code the interface
/// words in its own language (`scan.reason.<code>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ScanReasonCode {
    TotalBudgetExceeded,
    TooManyFindings,
    InputTruncated,
    CommandLineTruncated,
    ValueTruncated,
    TooManyAddresses,
    EncodingTooDeep,
    JsonTooDeep,
    TooManyToolsToCompare,
    SkillLinkTooLong,
    BinaryFile,
    TooManyFiles,
    NotScannedCompletely,
    EnvironmentUnreadable,
    ToolsNotRead,
    ToolsListIncomplete,
    StoredScanUnreadable,
    SkillMdUnreadable,
    FolderBudgetExceeded,
    FolderFilePartial,
    FileUnreadable,
    FolderUnlisted,
    TooManyEntries,
    NestedTooDeep,
    LinkOrSpecialFile,
}

/// The stored `tools/list` answer, or its scan, no longer parses.
pub const STORED_SCAN_UNREADABLE_TEXT: &str =
    "the stored tools/list answer or its scan could not be read";

/// One coded reason and the values its sentence names: `location` (the
/// subject's own text, shown apart from the sentence), `max` (a limit) and
/// `detail` (an English detail for a developer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ScanIncompleteReason {
    pub code: ScanReasonCode,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[ts(optional, as = "Option<BTreeMap<String, String>>")]
    pub params: BTreeMap<String, String>,
}

impl ScanIncompleteReason {
    pub fn new(code: ScanReasonCode) -> Self {
        Self {
            code,
            params: BTreeMap::new(),
        }
    }

    pub fn at(mut self, location: impl Into<String>) -> Self {
        let location = location.into();
        if !location.is_empty() {
            self.params.insert("location".into(), location);
        }
        self
    }

    pub fn max(mut self, max: usize) -> Self {
        self.params.insert("max".into(), max.to_string());
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.params.insert("detail".into(), detail.into());
        self
    }

    fn param(&self, name: &str) -> &str {
        self.params.get(name).map(String::as_str).unwrap_or("")
    }

    /// The sentence an agent and the logs read.
    pub fn english(&self) -> String {
        let (location, max, detail) = (
            self.param("location"),
            self.param("max"),
            self.param("detail"),
        );
        match self.code {
            ScanReasonCode::TotalBudgetExceeded => {
                format!("more than {max} bytes to scan, {location} was not scanned")
            }
            ScanReasonCode::TooManyFindings => format!("more than {max} findings"),
            ScanReasonCode::InputTruncated => {
                format!("{location}: larger than {max} bytes, only the beginning was scanned")
            }
            ScanReasonCode::CommandLineTruncated => {
                format!("command line: larger than {max} bytes, only the beginning was scanned")
            }
            ScanReasonCode::ValueTruncated => format!(
                "{location}: a value larger than {max} bytes, only the beginning was scanned"
            ),
            ScanReasonCode::TooManyAddresses => {
                format!("{location}: more than {max} addresses, the others were not examined")
            }
            ScanReasonCode::EncodingTooDeep => format!(
                "{location}: more than {max} layers of encoding, the inner layers were not scanned"
            ),
            ScanReasonCode::JsonTooDeep => format!(
                "{location}: nested deeper than {max} levels, the inner levels were not scanned"
            ),
            ScanReasonCode::TooManyToolsToCompare => "too many tools to compare: the descriptions \
                 and the other servers' tools were not all compared"
                .into(),
            ScanReasonCode::SkillLinkTooLong => {
                format!("SKILL.md: a link longer than {max} bytes was not checked")
            }
            ScanReasonCode::BinaryFile => format!("{location}: a binary file, not scanned"),
            ScanReasonCode::TooManyFiles => {
                format!("more than {max} files, the others were not scanned")
            }
            // A reason stored before the codes keeps its own text.
            ScanReasonCode::NotScannedCompletely if !detail.is_empty() => detail.into(),
            ScanReasonCode::NotScannedCompletely => "not scanned completely".into(),
            ScanReasonCode::EnvironmentUnreadable => {
                "the stored environment values could not be read".into()
            }
            // The code itself: what an agent reads instead is set where it is served.
            ScanReasonCode::ToolsNotRead => "tools_not_read".into(),
            ScanReasonCode::ToolsListIncomplete => {
                format!("tools/list was not read completely: {detail}")
            }
            ScanReasonCode::StoredScanUnreadable => STORED_SCAN_UNREADABLE_TEXT.into(),
            ScanReasonCode::SkillMdUnreadable => "the SKILL.md file could not be read".into(),
            ScanReasonCode::FolderBudgetExceeded => format!(
                "more than {max} bytes in the folder, {location} and the files after it were not read"
            ),
            ScanReasonCode::FolderFilePartial => {
                format!("more than {max} bytes in the folder, {location} was read in part")
            }
            ScanReasonCode::FileUnreadable => format!("{location}: could not be read"),
            ScanReasonCode::FolderUnlisted => format!("{location}: the folder could not be listed"),
            ScanReasonCode::TooManyEntries => {
                format!("more than {max} entries, the others were not scanned")
            }
            ScanReasonCode::NestedTooDeep => format!("{location}: nested too deep, not scanned"),
            ScanReasonCode::LinkOrSpecialFile => {
                format!("{location}: a link or a special file, not scanned")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ScanReport {
    pub state: ScanState,
    pub findings: Vec<ScanFinding>,
    /// False when part of the input was not scanned; `incomplete_reasons` says why.
    pub complete: bool,
    #[serde(default)]
    pub incomplete_reasons: Vec<String>,
    /// KT-2340 — the same reasons, coded and in the same order: the interface
    /// words these. Empty in a report stored before them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ScanIncompleteReason>>")]
    pub incomplete_codes: Vec<ScanIncompleteReason>,
}

impl ScanReport {
    /// The report of a subject nothing could be read from.
    pub fn unscanned(reason: ScanIncompleteReason) -> Self {
        Self {
            state: ScanState::Unscanned,
            findings: Vec::new(),
            complete: false,
            incomplete_reasons: vec![reason.english()],
            incomplete_codes: vec![reason],
        }
    }
}

/// One tool as it was hashed: enough to show a diff of names and descriptions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PinnedTool {
    pub name: String,
    pub description: String,
    /// Hex sha256 of the tool's whole canonical JSON (schema included).
    pub hash: String,
    /// Hex sha256 of the canonical JSON without the description, so that a
    /// schema change is seen even when the description changed too.
    #[serde(default)]
    pub definition_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolDescriptionChange {
    pub name: String,
    pub before: String,
    pub after: String,
}

/// What changed between the pinned `tools/list` answer and a later one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolsDrift {
    pub added: Vec<PinnedTool>,
    pub removed: Vec<PinnedTool>,
    pub description_changed: Vec<ToolDescriptionChange>,
    /// Same name, another schema or annotation (whether or not the
    /// description changed too).
    pub definition_changed: Vec<String>,
    /// Entries left out of the lists above once they reached their cap.
    #[serde(default)]
    pub omitted: u32,
    /// The descriptions were left out: an agent gets the tool names only.
    #[serde(default)]
    pub text_withheld: bool,
}

/// The pinned `tools/list` answer of one MCP connection and what the latest
/// connection answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ToolsPin {
    /// Hex sha256 of the first canonical answer.
    pub pinned_hash: String,
    pub pinned_at: String,
    pub last_hash: String,
    pub last_seen_at: String,
    pub tool_count: u32,
    /// True from the first answer that differed from the pin.
    pub drifted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub drifted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub drift: Option<ToolsDrift>,
}

/// The security status of one MCP connection: its launch configuration and,
/// once Kronn connected to it, its `tools/list` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct McpSecurityStatus {
    pub config_id: String,
    pub server_id: String,
    /// Launch configuration and tools together: the worst of both.
    pub report: ScanReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tools: Option<ToolsPin>,
}

/// The security status of one skill version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SkillSecurityStatus {
    pub skill_id: String,
    /// What was hashed: `custom-x@N` for a versioned custom skill, else the id.
    pub subject: String,
    /// Hex sha256 of what was scanned: the skill file, and for a repository
    /// skill every file of its folder.
    pub hash: String,
    pub report: ScanReport,
    /// Set for a skill a repository holds: the project and its `SKILL.md`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub relative_path: Option<String>,
}
