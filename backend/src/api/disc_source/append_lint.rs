//! Compact feedback to the author. Full evidence stays on the stored message.
use crate::core::anti_halluc::{markers_at, LintReport, SourceStatus};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const MAX_DIAGNOSTICS: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppendLintDiagnostic {
    pub kind: String,
    pub reason: String,
    /// One-based line and Unicode scalar column in the submitted text.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub column: Option<usize>,
    /// One-based ordinal among formal, unquoted source markers.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub marker: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AppendLintSummary {
    pub fabricated_count: u32,
    pub unsourced_count: u32,
    pub note: String,
    #[serde(default)]
    pub diagnostics: Vec<AppendLintDiagnostic>,
    #[serde(default)]
    pub omitted_count: u32,
}

// An excerpt can be truncated or repeated. Never guess which occurrence the
// report refers to. In particular a code example might duplicate the prose.
fn unique(mut offsets: impl Iterator<Item = usize>) -> Option<usize> {
    let first = offsets.next()?;
    offsets.next().is_none().then_some(first)
}

fn diagnosis(
    kind: &str,
    reason: &str,
    marker: Option<usize>,
    prefix: Option<&str>,
) -> AppendLintDiagnostic {
    AppendLintDiagnostic {
        kind: kind.into(),
        reason: reason.into(),
        marker,
        line: prefix.map(|s| s.bytes().filter(|&b| b == b'\n').count() + 1),
        column: prefix.map(|s| {
            s.rsplit_once('\n')
                .map_or(s, |(_, tail)| tail)
                .chars()
                .count()
                + 1
        }),
    }
}

pub(super) fn summarize(text: &str, report: &LintReport) -> Option<AppendLintSummary> {
    let note = match (report.fabricated_count > 0, report.unsourced_count > 0) {
        (false, false) => return None,
        (false, true) => "Check whether the flagged claims need a source.",
        (true, false) => "Check the flagged citations.",
        (true, true) => "Check the flagged citations and whether the flagged claims need a source.",
    };
    let mut diagnostics = Vec::new();
    if report.fabricated_count > 0 {
        let markers = markers_at(text);
        // Keep room for a claim even when many markers failed. In the report
        // formal markers come first. Quoted and inline checks never count red.
        let limit = MAX_DIAGNOSTICS - usize::from(!report.flagged_spans.is_empty());
        for (index, source) in report.sources.iter().enumerate() {
            if diagnostics.len() == limit {
                break;
            }
            // SourceCheck.detail and raw may contain local paths or content.
            let reason = match source.status {
                SourceStatus::NotFound => "file not found",
                SourceStatus::OutOfBounds => "line outside file",
                SourceStatus::EmptyRef => "empty reference",
                SourceStatus::OutsideProject => "path outside project",
                SourceStatus::Rejected => "source type rejected",
                SourceStatus::Verified | SourceStatus::Unchecked => continue,
            };
            let offset = unique(
                markers
                    .iter()
                    .filter(|(_, raw)| *raw == source.raw)
                    .map(|(i, _)| *i),
            );
            let prefix =
                offset.and_then(|i| text.char_indices().nth(i).map(|(byte, _)| &text[..byte]));
            diagnostics.push(diagnosis("citation", reason, Some(index + 1), prefix));
        }
    }
    for span in report
        .flagged_spans
        .iter()
        .take(MAX_DIAGNOSTICS - diagnostics.len())
    {
        let excerpt = span.text.strip_suffix('…').unwrap_or(&span.text);
        let prefix =
            unique(text.match_indices(excerpt).map(|(byte, _)| byte)).map(|byte| &text[..byte]);
        diagnostics.push(diagnosis("claim", "no source detected", None, prefix));
    }
    Some(AppendLintSummary {
        fabricated_count: report.fabricated_count,
        unsourced_count: report.unsourced_count,
        note: note.into(),
        omitted_count: report
            .fabricated_count
            .saturating_add(report.unsourced_count)
            .saturating_sub(diagnostics.len() as u32),
        diagnostics,
    })
}
