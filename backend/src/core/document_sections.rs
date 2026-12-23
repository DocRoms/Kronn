//! Preserve human edits and recognize partial audit documents.
use crate::core::anti_halluc::{code_line_mask, parse_named_sections};
use crate::core::audit_run_state::{PARTIAL_CLOSE, PARTIAL_OPEN};

/// One human-owned section whose content an audit step changed (or deleted)
/// between the pre- and post-agent snapshot of the same file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanSectionDiff {
    pub name: String,
    pub pre_block: String,
    /// `None` when the agent deleted the section entirely (restored by
    /// appending it back).
    pub post_block: Option<String>,
}

/// `content` with every human-owned section blanked (line count kept), and
/// each of those sections as `(name, text)`, markers included.
pub fn split_human_owned_sections(content: &str) -> (String, Vec<(String, String)>) {
    let mut lines: Vec<&str> = content.split('\n').collect();
    let scan = code_line_mask(content, false);
    let mut human = Vec::new();
    for span in parse_named_sections(&lines, &scan.in_fence) {
        if span.is_human {
            human.push((span.name, lines[span.start..=span.end].join("\n")));
            for line in &mut lines[span.start..=span.end] {
                *line = "";
            }
        }
    }
    (lines.join("\n"), human)
}

pub fn contains_human_owned_section(content: &str) -> bool {
    let lines: Vec<&str> = content.split('\n').collect();
    let scan = code_line_mask(content, false);
    parse_named_sections(&lines, &scan.in_fence)
        .iter()
        .any(|span| span.is_human)
}

/// Lines of `content` an inserted block must not land on: inside a fenced
/// code block, or inside a named section (markers included). Index-aligned
/// with `content.split('\n')`, so it also covers `content.lines()`.
pub fn section_or_code_lines(content: &str) -> Vec<bool> {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut occupied = code_line_mask(content, false).in_fence;
    occupied.resize(lines.len(), false);
    let spans = parse_named_sections(&lines, &occupied);
    for span in spans {
        occupied[span.start..=span.end].fill(true);
    }
    occupied
}

/// KT-843 mechanical backstop: restore every human-owned section found in
/// `pre` to its exact original text wherever `post` changed or removed it,
/// and return the audit-proposed diff. Template v2 uses `owner="human"`;
/// legacy `curated="human"` sections receive the same protection.
///
/// Returns `None` when every human-owned section in `pre` survived
/// byte-identical in `post`, including the common case of no human
/// section at all. Runs independently of the anti-hallu citation gate: this
/// is an ownership guarantee, not a provenance one.
pub fn enforce_human_owned_sections(
    pre: &str,
    post: &str,
) -> Option<(String, Vec<HumanSectionDiff>)> {
    let pre_lines: Vec<&str> = pre.split('\n').collect();
    let post_lines: Vec<&str> = post.split('\n').collect();
    let pre_scan = code_line_mask(pre, false);
    let mut post_scan = code_line_mask(post, false);
    // An audit that leaves a fence open where the document had none turns
    // everything after it into one code block: read `post` the way a renderer
    // does, or a human section behind that fence would pass as untouched.
    if post_scan.unclosed && !pre_scan.unclosed {
        post_scan = code_line_mask(post, true);
    }
    let pre_spans = parse_named_sections(&pre_lines, &pre_scan.in_fence);
    let post_spans = parse_named_sections(&post_lines, &post_scan.in_fence);

    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut diffs: Vec<HumanSectionDiff> = Vec::new();
    let mut appended: Vec<String> = Vec::new();

    for pre_span in pre_spans.iter().filter(|s| s.is_human) {
        let pre_block_lines: Vec<String> = pre_lines[pre_span.start..=pre_span.end]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let pre_block = pre_block_lines.join("\n");
        match post_spans.iter().find(|s| s.name == pre_span.name) {
            Some(post_span) => {
                let post_block = post_lines[post_span.start..=post_span.end].join("\n");
                if post_block != pre_block {
                    replacements.push((post_span.start, post_span.end, pre_block_lines));
                    diffs.push(HumanSectionDiff {
                        name: pre_span.name.clone(),
                        pre_block,
                        post_block: Some(post_block),
                    });
                }
            }
            None => {
                appended.push(pre_block.clone());
                diffs.push(HumanSectionDiff {
                    name: pre_span.name.clone(),
                    pre_block,
                    post_block: None,
                });
            }
        }
    }

    if diffs.is_empty() {
        return None;
    }

    // Replace from the bottom up so an earlier range's indices stay valid
    // even when a restored block has a different line count than the text
    // it replaces.
    replacements.sort_by_key(|replacement| std::cmp::Reverse(replacement.0));
    let mut out_lines: Vec<String> = post_lines.iter().map(|s| s.to_string()).collect();
    for (start, end, lines) in replacements {
        out_lines.splice(start..=end, lines);
    }
    for block in appended {
        if out_lines.last().is_some_and(|l| !l.is_empty()) {
            out_lines.push(String::new());
        }
        out_lines.push(String::new());
        out_lines.extend(block.split('\n').map(String::from));
    }

    Some((out_lines.join("\n"), diffs))
}

/// `content` without its partial marker; `None` when it has none.
pub fn strip_partial_marker(content: &str) -> Option<String> {
    let trimmed = content.trim_start();
    if !trimmed.starts_with(PARTIAL_OPEN) {
        return None;
    }
    let after = trimmed
        .find(PARTIAL_CLOSE)
        .map(|at| &trimmed[at + PARTIAL_CLOSE.len()..])?;
    Some(after.trim_start_matches(['\n', '\r']).to_string())
}

/// Longest reason kept inside the marker, in characters.
pub const MAX_MARKER_REASON_CHARS: usize = 240;

/// The marker block a failed step's kept target starts with. One line of
/// reason, never the agent's text.
pub fn partial_banner(step: u32, reason: &str) -> String {
    let one_line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    // Square brackets become round ones: a gate reason that quotes a
    // `[src: …]` marker must neither read as a citation nor, cut at the limit,
    // leave an unclosed one in the doc.
    let one_line = one_line.replace('[', "(").replace(']', ")");
    let bounded: String = one_line.chars().take(MAX_MARKER_REASON_CHARS).collect();
    let bounded = bounded.replace("-->", "—>");
    format!(
        "{PARTIAL_OPEN}\n> ⚠️ **Partial document** — audit step {step} did not complete ({bounded}). \
Kronn kept what the agent wrote: retry the step, or accept it as it stands.\n{PARTIAL_CLOSE}\n\n"
    )
}
