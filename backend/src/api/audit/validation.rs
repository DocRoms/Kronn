//! Per-step output validation — validate and fail honestly, NEVER overwrite.
//!
//! 0.8.3 — Root cause of the empty-tech-debt bug on DOCROMS_WEB.
//!
//! The audit pipeline runs a CLI agent (Claude Code / Cursor / …) on
//! each step. The agent is responsible for writing the step's
//! `target_file` (e.g. `docs/inconsistencies-tech-debt.md`). Before
//! this module, the only signal we had at `step_done` was the CLI's
//! exit code: if the binary exited 0 we trusted that the file was
//! correctly filled. In practice the agent can:
//!
//!   - timeout mid-Write and leave a 0-byte file
//!   - hit a parse error in stream-json mode that surfaces as an
//!     empty Write() call
//!   - get sandbox-blocked from writing and never produce the file
//!     (Codex exec-mode) but still exit 0
//!
//! In all three cases the next audit's `copy_dir_nondestructive`
//! sees the 0-byte file, skips it, and Step 8 has nothing to fill —
//! producing 0 TDs even though the step "succeeded".
//!
//! This module checks each step's output AFTER the CLI exits:
//!   - target file exists
//!   - size is plausible vs the template source (≥ 25 %)
//!
//! If the check fails, we emit a `step_warning` SSE event and the
//! step fails honestly. The file is NEVER touched (Codex r7/r8): a
//! short file might be the agent's only partial output OR a
//! pre-existing user file this run does not own — template staging
//! belongs to Phase 1 (owner run start), never here. The historical
//! auto-repair path was removed; `repaired`/`repaired_from_template`
//! survive as legacy fields so old recap rows still render — new
//! runs always emit `false`.

use crate::core::docs_location::DocsRoot;
use std::path::{Path, PathBuf};

/// The minimum dest/template size ratio (in %) below which a step's
/// output is treated as suspicious. Pure suspicion heuristic local to
/// this validator: a legitimately-edited doc stays well above it,
/// while a mid-Write crash leaves a stub far below. Nothing repairs
/// the file — the step fails and re-running it is the only path.
const MIN_DEST_RATIO_PCT: u64 = 25;

/// Minimum template source size (in bytes) below which the
/// heuristic is disabled. Tiny templates produce too many false
/// positives (a short README, a one-line example file).
const MIN_TEMPLATE_SIZE_B: u64 = 200;

/// Snapshot of a step's target file for the rewrite proof (Codex lot 3).
/// Explicit Missing/Present — never a sentinel hash. The hash is NORMALIZED
/// (CRLF→LF, per-line trailing whitespace stripped) so a cosmetic touch
/// cannot masquerade as a rewrite; this normalizer is deliberately ISOLATED
/// from the source-drift checksums (`compute_sha256` stays byte-exact).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSnapshot {
    Missing,
    Present(String),
}

/// KT-1595: a UTF-8 file read through the rooted primitive from `project_path`
/// (a link at the file or in a parent is refused, never followed). A missing
/// file is `NotFound`, a refusal is `PermissionDenied`, non-UTF-8 is `InvalidData`.
fn read_text(project_path: &Path, path: &Path) -> std::io::Result<String> {
    match crate::core::fs_guard::guarded_read(project_path, path)? {
        Some(bytes) => String::from_utf8(bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        None => Err(std::io::ErrorKind::NotFound.into()),
    }
}

/// Take the snapshot of `target_file` under `project_path`. ONLY a true
/// NotFound maps to `Missing` — any other read error (permissions, invalid
/// UTF-8, a directory at the path) is an `Err` the caller must turn into a
/// FAILED step: the rewrite proof cannot equate "absent" and "unreadable".
pub fn target_snapshot(project_path: &Path, target_file: &str) -> Result<TargetSnapshot, String> {
    match read_text(project_path, &project_path.join(target_file)) {
        Ok(content) => Ok(TargetSnapshot::Present(normalized_content_hash(&content))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(TargetSnapshot::Missing),
        Err(e) => Err(format!("target unreadable for rewrite proof: {e}")),
    }
}

/// SHA-256 of the content after newline + trailing-whitespace normalization.
pub(crate) fn normalized_content_hash(content: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for line in content.replace("\r\n", "\n").lines() {
        hasher.update(line.trim_end().as_bytes());
        hasher.update(b"\n");
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

/// Outcome of a step-output validation.
pub struct StepValidationWarning {
    pub reason: String,
    pub repaired: bool,
}

const COVERAGE_WARNING_PREFIX: &str = super::step_guard::COVERAGE_FRAGMENT;

/// Recompute the coverage failure from the current index, including on resume.
/// This is feedback for the agent, never a relaxation or an in-place repair.
pub(crate) fn coverage_repair_feedback(project_path: &Path, target_file: &str) -> Option<String> {
    if DocsRoot::of(project_path).strip(target_file) != Some("inconsistencies-tech-debt.md") {
        return None;
    }
    let (_, warning) = validate_step_output(true, project_path, target_file);
    let reason = warning?.reason;
    // Missing/truncated output or an unfilled template still needs the full
    // step prompt; a matrix-only instruction would leave its index unfinished.
    if !reason.starts_with(COVERAGE_WARNING_PREFIX) {
        return None;
    }
    Some(format!(
        "## Coverage matrix — targeted correction required\n\n\
         Read `{target_file}` and correct this current failure: {reason}.\n\n\
         Keep all ten dimension rows and THREE cells per row: Dimension | Outcome | Evidence / reason. \
         An N/A outcome must also have a nonempty evidence/reason cell supported by the actual repository. \
         Preserve the existing TD detail files, index entries and human-owned sections. \
         Correct this matrix only; do not repeat the entire audit or invent supporting evidence.\n"
    ))
}

pub use crate::core::audit_steps::{companion_docs, companion_owner};

/// KT-2473 — the template pages a partial refresh step was asked to fill that
/// are not filled, or `None` when each is. Filled means read, non-empty and
/// free of what the validation refuses: a missing or emptied page is not.
pub(crate) fn unfilled_template_pages(project_path: &Path, pages: &[String]) -> Option<String> {
    let left: Vec<&str> = pages
        .iter()
        .filter(|page| {
            !read_text(project_path, &project_path.join(page.as_str())).is_ok_and(|content| {
                !content.trim().is_empty()
                    && !crate::core::anti_halluc::contains_placeholder(&content)
            })
        })
        .map(String::as_str)
        .collect();
    (!left.is_empty()).then(|| {
        format!(
            "step left template page(s) missing, empty or unfilled: `{}`",
            left.join("`, `")
        )
    })
}

/// What a partial refresh step is told about the template pages it fills
/// besides its target (KT-2473).
pub(crate) fn template_pages_block(pages: &[String]) -> String {
    if pages.is_empty() {
        return String::new();
    }
    let list: Vec<String> = pages.iter().map(|page| format!("- `{page}`")).collect();
    format!(
        "\n\n## TEMPLATE PAGES TO FILL\n\n\
         A template update added these pages and they are still the raw template; \
         this step also fills them:\n{}\n\n\
         For each page: replace every `{{{{...}}}}` slot with what the repository shows, \
         or with `Not formalized — ask before assuming.` where it establishes nothing \
         (never invent a value, never write a secret value). Remove the template banner \
         and the `<!-- Fill: -->` hints, and keep the page's structure.\n",
        list.join("\n")
    )
}

/// The targeted correction for [`unfilled_template_pages`], within the step's
/// attempt budget.
pub(crate) fn template_pages_repair_feedback(
    project_path: &Path,
    pages: &[String],
) -> Option<String> {
    let reason = unfilled_template_pages(project_path, pages)?;
    Some(format!(
        "## Template pages — targeted correction required\n\n\
         {reason}. Write each page in place, keeping its structure: fill every `{{{{...}}}}` \
         slot and `<!-- TODO: -->` line from the repository, or write `Not formalized — ask \
         before assuming.` in its place. Correct these pages only; do not repeat the rest of \
         the step.\n"
    ))
}

/// Marker of the template banner, and of the hint comments, a filled file drops.
const TEMPLATE_BANNER: &str = "**TEMPLATE FILE.**";
const FILL_HINT: &str = "<!-- Fill:";

/// Why a companion document of `target_file` is still the template (a raw
/// `{{...}}` placeholder, the template banner or a `<!-- Fill: -->` hint), or
/// `None` when each is filled or absent (a project without it owes nothing).
pub(crate) fn unfilled_companion(project_path: &Path, target_file: &str) -> Option<String> {
    let root = DocsRoot::of(project_path);
    let within = root.strip(target_file)?;
    for companion in companion_docs(within) {
        let Ok(content) = read_text(project_path, &root.file(project_path, companion)) else {
            continue;
        };
        let names = raw_placeholder_names(&content);
        let banner = content.contains(TEMPLATE_BANNER);
        let hints = content.matches(FILL_HINT).count();
        if names.is_empty() && !banner && hints == 0 {
            continue;
        }
        let mut left: Vec<String> = names
            .iter()
            .take(5)
            .map(|n| format!("{{{{{n}}}}}"))
            .collect();
        if banner {
            left.push("the template banner".into());
        }
        if hints > 0 {
            left.push(format!("{hints} `<!-- Fill: -->` hint(s)"));
        }
        return Some(format!(
            "step left `{}` as the template: {} still there",
            root.path(companion),
            left.join(", ")
        ));
    }
    None
}

/// The targeted correction for [`unfilled_companion`], given back to the step
/// within its attempt budget.
pub(crate) fn companion_repair_feedback(project_path: &Path, target_file: &str) -> Option<String> {
    let reason = unfilled_companion(project_path, target_file)?;
    Some(format!(
        "## Commit conventions — targeted correction required\n\n\
         {reason}. Read the document and fill it from the `Commit facts` block of this prompt: \
         the observed subject shape, the tooling and whether a CI step checks it (a local hook is not enforcement), the \
         trailer policy. Where the facts establish nothing, write `Not formalized — ask before \
         assuming.` in place of the placeholder. Remove the template banner and the `<!-- Fill: -->` \
         hints. Correct this document only; do not repeat the rest of the step.\n"
    ))
}

/// Whether a provider refused the model it was asked for. Nothing of the line is
/// kept: it may hold a prompt, a path or a secret. The `launched` identifier is
/// taken out first, so every wording reads « model is not supported ».
fn model_was_refused(line: &str, launched: Option<&str>) -> bool {
    let bare = match launched {
        Some(model) => line.replace(model, " "),
        None => line.to_string(),
    };
    let words = bare
        .to_ascii_lowercase()
        .replace(['\'', '`', '"'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    [
        "model is not supported",
        "model is not available",
        "model not found",
        "model was not found",
        "model does not exist",
        "model requires a newer version",
        "model_not_found",
        "refused model",
    ]
    .iter()
    .any(|refusal| words.contains(refusal))
}

/// Retain safe provider and tool-budget causes alongside the artifact failure.
/// A recovered ceiling or negotiated provider fallback does not fail a good step.
pub fn with_http_diagnostics(
    success: bool,
    warning: Option<StepValidationWarning>,
    stderr: &[String],
    launched_model: Option<&str>,
) -> Option<StepValidationWarning> {
    if success {
        return warning;
    }
    let mut causes = Vec::new();
    if let Some(summary) = crate::agents::http_diagnostics::failure_summary(stderr) {
        causes.push(summary);
    } else if let Some(line) = stderr
        .iter()
        .rev()
        .find(|line| !line.trim().is_empty())
        .filter(|line| crate::core::quota_text::is_quota_refusal(line))
    {
        // Keep only the classification and an absolute reset. CLI diagnostics
        // can contain prompts or secrets and are never safe to copy verbatim.
        let reset = crate::core::quota_text::announced_reset(line, chrono::Utc::now());
        let mut cause = String::from("Provider rate limit exceeded");
        if let Some(at) = reset {
            cause.push_str(&format!(" (reset at {})", at.to_rfc3339()));
        }
        causes.push(cause);
    } else if stderr
        .iter()
        .any(|line| model_was_refused(line, launched_model))
    {
        // Kronn names the model it asked for, never one read from the line.
        let model = launched_model.map_or_else(String::new, |model| format!(" `{model}`"));
        causes.push(format!(
            "The provider refused the model{model}: choose another one for this agent in Settings"
        ));
    }
    if let Some(report) = crate::agents::runner::parse_ceiling_report(stderr) {
        let mut limits: Vec<_> = report
            .tools
            .iter()
            .map(|hit| {
                format!(
                    "{}: {} calls ({} refused)",
                    hit.tool, hit.limit, hit.refused
                )
            })
            .collect();
        if let Some(rounds) = report.rounds {
            limits.push(format!("{rounds} tool rounds"));
        }
        causes.push(format!("HTTP tool budget reached: {}", limits.join(", ")));
    }
    if causes.is_empty() {
        return warning;
    }
    let reason = warning
        .map(|w| w.reason)
        .unwrap_or_else(|| "Agent did not complete the audit step".into());
    Some(StepValidationWarning {
        reason: format!("{reason}. {}. Partial files are preserved; resume this step to finish the missing output.", causes.join(". ")),
        repaired: false,
    })
}

/// Check that a step's target file is plausibly filled. If it's
/// missing or suspiciously small, the step FAILS with a warning —
/// the file itself is never modified. Returns `(success,
/// Option<warning>)` where `success` is the effective step status
/// the caller should report at `step_done`.
///
/// `cli_success` is the raw CLI exit-code success — if it's already
/// `false`, the failure is already loud and only the warning is added.
pub fn validate_step_output(
    cli_success: bool,
    project_path: &Path,
    target_file: &str,
) -> (bool, Option<StepValidationWarning>) {
    // Synthetic targets (the final "REVIEW" pseudo-step) have no
    // file on disk to check.
    if target_file == "REVIEW" || target_file.is_empty() {
        return (cli_success, None);
    }

    // We only validate paths that live under the project's docs root
    // (KT-1192) — other targets are out of scope.
    let Some(within_root) = DocsRoot::of(project_path).strip(target_file) else {
        return (cli_success, None);
    };

    let dst_path = project_path.join(target_file);
    let template_path = template_source_for(&DocsRoot::default_root().path(within_root));

    // Get the on-disk size, treating "missing" as 0.
    let dst_size = std::fs::metadata(&dst_path).map(|m| m.len()).unwrap_or(0);

    // Read template size when available; if there's no template
    // shipped with Kronn for this file, we can only flag "missing"
    // — sizing decisions need the template baseline.
    let template_size = template_path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0);

    if template_size < MIN_TEMPLATE_SIZE_B {
        // No usable template OR tiny template — only flag a totally
        // missing file in this branch.
        if dst_size == 0 {
            return (
                false,
                Some(StepValidationWarning {
                    reason: format!(
                        "step produced no output: `{}` is missing or empty",
                        target_file
                    ),
                    repaired: false,
                }),
            );
        }
        return (cli_success, None);
    }

    let ratio_pct = dst_size.saturating_mul(100) / template_size;
    if dst_size == 0 || ratio_pct < MIN_DEST_RATIO_PCT {
        // NO in-place repair (Codex r7/r8): the short file might be the
        // agent's only partial output OR a pre-existing user file this run
        // does not own — overwriting either destroys data, and template
        // staging belongs to Phase 1 (owner run start), never here. The
        // step fails honestly; the file stays byte-intact at its path.
        let repaired = false;
        let reason = if dst_size == 0 {
            format!(
                "step produced no output: `{}` is empty (0 B) after CLI completed",
                target_file
            )
        } else {
            truncated_reason(target_file, dst_size, template_size)
        };
        return (false, Some(StepValidationWarning { reason, repaired }));
    }

    // 0.8.3 (#310) — Placeholder leakage check.
    //
    // The size heuristic above passes when dest >= 25% of template,
    // which is correct for legitimately-edited content. BUT it ALSO
    // passes when the dest is the EXACT template byte-for-byte —
    // exactly what happens when claude rate-limits / crashes before
    // touching the file: copy_dir_nondestructive seeded the template
    // in Phase 1, then claude was supposed to fill in placeholders,
    // but never ran. Result: file is identical to template, size is
    // 100% of template, validation thinks step succeeded, audit
    // marches on producing nothing useful for 5 more steps.
    //
    // Detection: scan target_file for raw `{{TOKEN}}` placeholders.
    // Real templates ship with these; a successful agent run replaces
    // every one. If ANY survive, the step did not produce its output
    // — treat as failure (no auto-repair since the file IS the
    // template; re-running the step is the only path forward).
    //
    // Note for Step 8 (tech-debt): the index file
    // `docs/inconsistencies-tech-debt.md` may carry leaked placeholders
    // even when the agent already created several `docs/tech-debt/TD-*.md`
    // detail files (partial success). That's fine: the audit resume
    // mechanism (#311) re-runs Step 8; the prompt's anti-repetition
    // rules preserve the detail files and just finalize the index. So
    // we keep the detection binary — partial progress is recovered by
    // the resume layer, not by relaxing the leak check here.
    if let Ok(content) = read_text(project_path, &dst_path) {
        let leaked_names = raw_placeholder_names(&content);
        let leaked = leaked_names.len();
        if leaked > 0 {
            // Name what is left: one forgotten field in a written document is
            // not an untouched template, and the two need different fixes.
            let template_count = template_path
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|t| count_raw_placeholders(&t))
                .unwrap_or(0);
            let untouched = template_count > 0 && leaked >= template_count;
            let shown = leaked_names
                .iter()
                .take(5)
                .map(|n| format!("{{{{{n}}}}}"))
                .collect::<Vec<_>>()
                .join(", ");
            return (
                false,
                Some(StepValidationWarning {
                    reason: if untouched {
                        format!(
                            "step did not fill `{}`: {} raw `{{{{...}}}}` placeholders remain (the file is still the template — agent likely crashed / rate-limited before writing)",
                            target_file, leaked
                        )
                    } else {
                        format!(
                            "step left {} placeholder(s) unfilled in `{}`: {} (the rest of the file was written)",
                            leaked, target_file, shown
                        )
                    },
                    repaired: false, // file IS the template; nothing to restore
                }),
            );
        }
        // Step 8 — structural gate on the `## Dimension coverage` matrix
        // (Codex re-review). BLOCKING (`success=false`): a missing/short/
        // ill-formed matrix marks Step 8 incomplete so the resume layer
        // re-runs it (anti-repetition preserves the TD detail files). A
        // non-blocking warning would let `full.rs` mark the step `success`
        // + advance `last_completed_step` → the "incomplete audit" promise
        // would be cosmetic. Re-run cost < validating a knowingly-broken run.
        if target_file.ends_with("inconsistencies-tech-debt.md") {
            if let Err(reason) = validate_dimension_coverage(&content) {
                return (
                    false,
                    Some(StepValidationWarning {
                        reason: coverage_reason(target_file, &reason),
                        repaired: false,
                    }),
                );
            }
        }
    }

    if let Some(reason) = unfilled_companion(project_path, target_file) {
        return (
            false,
            Some(StepValidationWarning {
                reason,
                repaired: false,
            }),
        );
    }

    (cli_success, None)
}

/// chantier 1b (2026-06-03) — detector disposition gate.
///
/// After Step 8, every deterministic detector signal injected into the
/// prompt MUST show up addressed somewhere in the Step-8 output surface
/// (the tech-debt index + the `TD-*.md` detail files): emitted as a TD,
/// folded into a baseline note, or cited in the coverage matrix. A signal
/// whose anchor (flagged file / keyword) appears NOWHERE = the agent
/// silently ignored a ground-truth signal → Step 8 is incomplete.
///
/// Returns a blocking `StepValidationWarning` (so the resume layer re-runs
/// Step 8) when ≥1 signal is undisposed; `None` when all are addressed or
/// no signals fired. Lenient by design (see `undisposed_signals`): catches
/// omissions, not mischaracterizations — and never auto-repairs (re-running
/// is the only path; the file content is the agent's, not the template's).
pub fn check_detector_disposition(
    project_path: &Path,
    signals: &[crate::core::audit_detectors::DetectedSignal],
) -> Option<StepValidationWarning> {
    detector_disposition_gap(project_path, signals).map(|gap| gap.warning)
}

/// An undisposed-signals failure with the targeted correction the agent gets
/// on a bounded retry (KT-1323), like every other Step-8 gate.
pub struct DispositionGap {
    pub warning: StepValidationWarning,
    pub feedback: String,
    pub count: usize,
}

/// The Step-8 output surface: the current index + ONLY the TD detail files
/// still listed in it. On an in-place re-audit, an orphan historical `TD-*.md`
/// (no longer referenced in the freshly-written index) must NOT count as
/// "disposing" a signal — that's exactly the masking-by-history we're fighting
/// (Codex 1b review 2026-06-04). We gate the detail files through
/// `parse_index_td_ids` so only the current run's live findings contribute.
///
/// Kronn's own `## Unaddressed detector signals` section never disposes of
/// anything (KT-1357): it is the record of what the agent left open, so it is
/// read only when `count_fallback` is set, to verify a section just written.
fn step8_surface(project_path: &Path, count_fallback: bool) -> (String, Vec<String>) {
    let docs_root = DocsRoot::of(project_path);
    let mut index_content = read_text(
        project_path,
        &docs_root.file(project_path, "inconsistencies-tech-debt.md"),
    )
    .unwrap_or_default();
    if !count_fallback {
        index_content = crate::core::audit_detectors::without_unaddressed_section(&index_content);
    }
    let listed_ids = super::reconciliation::parse_index_td_ids(&index_content);
    let mut sheets = Vec::new();
    let td_dir = docs_root.file(project_path, "tech-debt");
    // KT-1595: listed and read through the rooted primitive; a linked folder
    // or sheet is refused (no sheet), never followed to an outside file.
    if let Ok(Some(entries)) = crate::core::fs_guard::guarded_list(project_path, &td_dir) {
        for entry in entries {
            let p = td_dir.join(&entry);
            let Some(name) = entry.to_str() else {
                continue;
            };
            if !name.starts_with("TD-") || !name.ends_with(".md") {
                continue;
            }
            let id = name.trim_end_matches(".md");
            if !listed_ids.contains(id) {
                continue; // orphan history — not part of this run's output
            }
            if let Ok(body) = read_text(project_path, &p) {
                sheets.push(body);
            }
        }
    }
    (index_content, sheets)
}

/// The signals the Step-8 output surface does not address.
fn undisposed_in_output<'a>(
    project_path: &Path,
    signals: &'a [crate::core::audit_detectors::DetectedSignal],
    count_fallback: bool,
) -> Vec<&'a crate::core::audit_detectors::DetectedSignal> {
    if signals.is_empty() {
        return Vec::new();
    }
    let (index, sheets) = step8_surface(project_path, count_fallback);
    let mut combined = index;
    for sheet in &sheets {
        combined.push('\n');
        combined.push_str(sheet);
    }
    crate::core::audit_detectors::undisposed_signals(signals, &combined)
}

/// KT-1388 — the signals the output names only to dismiss them (resolved,
/// mitigated, false alarm, not applicable), without the code that proves it.
fn unproven_in_output<'a>(
    project_path: &Path,
    signals: &'a [crate::core::audit_detectors::DetectedSignal],
    count_fallback: bool,
) -> Vec<&'a crate::core::audit_detectors::DetectedSignal> {
    if signals.is_empty() {
        return Vec::new();
    }
    let (index, sheets) = step8_surface(project_path, count_fallback);
    crate::core::audit_detectors::unproven_dismissals(signals, &index, &sheets)
}

/// Every signal the output leaves open: never named, or dismissed unproven.
fn unaddressed_in_output<'a>(
    project_path: &Path,
    signals: &'a [crate::core::audit_detectors::DetectedSignal],
    count_fallback: bool,
) -> Vec<&'a crate::core::audit_detectors::DetectedSignal> {
    let undisposed = undisposed_in_output(project_path, signals, count_fallback);
    let unproven = unproven_in_output(project_path, signals, count_fallback);
    signals
        .iter()
        .filter(|sig| {
            undisposed.iter().any(|other| std::ptr::eq(*other, *sig))
                || unproven.iter().any(|other| std::ptr::eq(*other, *sig))
        })
        .collect()
}

/// [`check_detector_disposition`] with the retry feedback naming the signals
/// still to dispose of.
pub(crate) fn detector_disposition_gap(
    project_path: &Path,
    signals: &[crate::core::audit_detectors::DetectedSignal],
) -> Option<DispositionGap> {
    let undisposed = undisposed_in_output(project_path, signals, false);
    let unproven = unproven_in_output(project_path, signals, false);
    if undisposed.is_empty() && unproven.is_empty() {
        return None;
    }
    if undisposed.is_empty() {
        return Some(unproven_gap(project_path, &unproven));
    }
    let list = undisposed
        .iter()
        .map(|s| format!("{} (`{}`)", s.title, s.evidence))
        .collect::<Vec<_>>()
        .join("; ");
    // KT-1357 — each signal with the exact text the check looks for: docroms'
    // agent wrote `poc.html.twig:6` and "all accounted for in TD-…" three times.
    let wanted = undisposed
        .iter()
        .map(|s| match crate::core::audit_detectors::disposition_key(s) {
            Some(key) => format!("- {} (`{}`): write `{key}`", s.title, s.evidence),
            None => format!("- {} (`{}`)", s.title, s.evidence),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let feedback = format!(
        "## Detector signals — targeted correction required\n\n\
         Read `{index}` and the TD sheets it lists, then dispose of each detector signal \
         below that is still unaddressed: {list}.\n\n\
         For each one do ONE of: emit or refresh a TD, fold it into a baseline note, or cite \
         its file path in the `## Dimension coverage` matrix with a verifiable reason. Keep the \
         existing TD sheets and human-owned sections; correct only the missing dispositions, \
         do not repeat the entire audit.\n\n\
         The check reads the index and the TD sheets the index lists (a sheet missing from the \
         index is not read) and looks for this text, in any case. A count (\"all 12 signals\"), \
         a TD id or a bare file name does not stand for it; the file name followed by the \
         flagged line (`name.ext:12`) does:\n{wanted}\n",
        index = DocsRoot::of(project_path).path("inconsistencies-tech-debt.md"),
    );
    let mut gap = DispositionGap {
        warning: StepValidationWarning {
            reason: undisposed_reason(undisposed.len(), &list),
            repaired: false,
        },
        feedback,
        count: undisposed.len(),
    };
    if !unproven.is_empty() {
        let more = unproven_gap(project_path, &unproven);
        gap.warning.reason = format!("{}; {}", gap.warning.reason, more.warning.reason);
        gap.feedback = format!("{}\n{}", gap.feedback, more.feedback);
        gap.count += more.count;
    }
    Some(gap)
}

/// KT-1388 — signals the output dismisses (resolved / mitigated / false alarm /
/// not applicable) without citing the code that proves it. The agent is asked
/// for the evidence or to keep the item open, never to close it on a word.
fn unproven_gap(
    project_path: &Path,
    unproven: &[&crate::core::audit_detectors::DetectedSignal],
) -> DispositionGap {
    let list = unproven
        .iter()
        .map(|s| format!("{} (`{}`)", s.title, s.evidence))
        .collect::<Vec<_>>()
        .join("; ");
    let feedback = format!(
        "## Detector signals dismissed without proof — targeted correction required\n\n\
         Read `{index}` and the TD sheets it lists. These detector signals are only named to be \
         dismissed (resolved, mitigated, false alarm, not applicable), and no line cites the code \
         that proves it: {list}.\n\n\
         For each one, read the flagged code, then {request}. A citation of the flagged line that \
         shows the problem is absent is the proof; a comment, a documentation page or a file you \
         did not read is not. If a fallback or a branch of that code still leaves the risk open, \
         the finding stays open: emit or keep its TD instead of closing it. Correct only these \
         dispositions, do not repeat the entire audit.\n",
        index = DocsRoot::of(project_path).path("inconsistencies-tech-debt.md"),
        request = crate::core::resolution_proof::EVIDENCE_REQUEST,
    );
    DispositionGap {
        warning: StepValidationWarning {
            reason: unproven_reason(unproven.len(), &list),
            repaired: false,
        },
        feedback,
        count: unproven.len(),
    }
}

/// KT-1357 — the attempts are spent and the agent still left signals
/// unaddressed: Kronn appends a deterministic `## Unaddressed detector signals`
/// section to the tech-debt index, listing each one for a human to triage, and
/// the step stands instead of failing the whole run over an omission. Returns
/// how many signals it listed; `None` when nothing was left unaddressed or the
/// index could not be written (the caller then keeps the failure).
pub(crate) fn settle_unaddressed_signals(
    project_path: &Path,
    signals: &[crate::core::audit_detectors::DetectedSignal],
) -> Option<usize> {
    // Every current signal still lacking a disposition from the agent, whatever
    // an earlier settlement listed: the section is rebuilt, never accumulated.
    let undisposed = unaddressed_in_output(project_path, signals, false);
    if undisposed.is_empty() {
        return None;
    }
    let index = DocsRoot::of(project_path).file(project_path, "inconsistencies-tech-debt.md");
    // Read and written through the rooted primitive: this runs right after the
    // agent, which may have left a link where the index or its folder was.
    let content =
        String::from_utf8(crate::core::fs_guard::guarded_read(project_path, &index).ok()??).ok()?;
    let kept = crate::core::audit_detectors::without_unaddressed_section(&content);
    let section = crate::core::audit_detectors::render_unaddressed_section(&undisposed);
    let written = format!("{}\n\n{section}", kept.trim_end());
    if written != content {
        crate::core::fs_guard::guarded_replace(project_path, &index, written.as_bytes()).ok()?;
    }
    // The listing must actually dispose of them, or the failure stands.
    unaddressed_in_output(project_path, signals, true)
        .is_empty()
        .then_some(undisposed.len())
}

/// The reason of a step whose output is cut short (size floor).
pub(crate) fn truncated_reason(target_file: &str, dst_size: u64, template_size: u64) -> String {
    format!(
        "step output {}: `{}` is {} B but template is {} B (< {}% threshold)",
        super::step_guard::TRUNCATED_FRAGMENT,
        target_file,
        dst_size,
        template_size,
        MIN_DEST_RATIO_PCT
    )
}

/// The reason of a step whose dimension coverage matrix is incomplete.
pub(crate) fn coverage_reason(target_file: &str, detail: &str) -> String {
    format!("{COVERAGE_WARNING_PREFIX} in `{target_file}`: {detail} (Step 8 will be re-run)")
}

/// The reason of a step that left detector signals undisposed.
pub(crate) fn undisposed_reason(count: usize, list: &str) -> String {
    format!(
        "{} {} in the tech-debt output: {} — emit a TD, a baseline note, or a matrix citation for each (Step 8 will be re-run)",
        count,
        super::step_guard::DETECTOR_FRAGMENT,
        list
    )
}

/// The reason of a step that dismissed detector signals without proof. It
/// carries the detector fragment so the accept flow reads it as an
/// undisposed signal too.
pub(crate) fn unproven_reason(count: usize, list: &str) -> String {
    format!(
        "{} {} with proof: dismissed as resolved / mitigated / false alarm / not applicable without citing the code, in the tech-debt output: {} — {} (Step 8 will be re-run)",
        count,
        super::step_guard::DETECTOR_FRAGMENT,
        list,
        crate::core::resolution_proof::EVIDENCE_REQUEST
    )
}

pub use crate::core::anti_halluc::{count_raw_placeholders, raw_placeholder_names};

/// Placeholders whose value Kronn knows for certain, not the model: filled
/// by the pipeline so a step never fails on a date it could not see.
pub(crate) fn fill_kronn_owned_placeholders(content: &str, today: &str) -> String {
    content
        .replace("{{DATE}}", today)
        .replace("{{ DATE }}", today)
}

/// Apply [`fill_kronn_owned_placeholders`] to this step's own target file.
///
/// Runs right after the agent, which can leave a swap behind (KT-1595): the
/// read and the replace go through the rooted primitive under the project, so
/// a link at the name or in a parent (swapped in or pre-planted) is refused,
/// never read nor written through. The replace is optimistic on the bytes read.
pub(crate) fn fill_step_owned_placeholders(project_path: &Path, target_file: &str, today: &str) {
    if !DocsRoot::of(project_path).contains(target_file) {
        return;
    }
    let path = project_path.join(target_file);
    let bytes = match crate::core::fs_guard::guarded_read(project_path, &path) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(target_file, %error, "could not read the document to fill Kronn-owned placeholders");
            return;
        }
    };
    let Ok(content) = std::str::from_utf8(&bytes) else {
        return;
    };
    // Only a document the agent otherwise finished: filling the date of an
    // untouched template would pass it off as rewritten.
    if raw_placeholder_names(content)
        .iter()
        .any(|name| name != "DATE")
    {
        return;
    }
    let filled = fill_kronn_owned_placeholders(content, today);
    if filled != content {
        if let Err(error) = crate::core::fs_guard::guarded_replace_if_unchanged_keeping_mode(
            project_path,
            &path,
            &filled,
            &bytes,
        ) {
            tracing::warn!(target_file, %error, "could not fill Kronn-owned placeholders");
        }
    }
}

/// The 10 dimensions Step 8 § B must account for in the coverage matrix.
const COVERAGE_DIMENSIONS: &[&str] = &[
    "Dependencies",
    "Security",
    "Code quality",
    "Scalability",
    "Maintainability",
    "Accessibility",
    "Observability",
    "Compliance",
    "Performance",
    "Documentation drift",
];

/// A table cell without its markdown emphasis: agents bold the label column
/// (`**Security**`), which is still the Security row.
fn plain_cell(cell: &str) -> &str {
    cell.trim()
        .trim_matches(|c| matches!(c, '*' | '_' | '`'))
        .trim()
}

/// Structural validation of the `## Dimension coverage` matrix in
/// `inconsistencies-tech-debt.md` (Codex review #26, 2026-06-03). Cheap, and
/// does NOT prove the scan actually happened — it just catches a missing /
/// short / ill-formed matrix so the prompt's "incomplete audit" promise is
/// mechanically backed (the future detectors anchor ground truth). Returns
/// `Err(reason)` naming EVERY structural problem found (KT-1364): a retry that
/// is told about one row per attempt runs out of attempts before the rows.
fn validate_dimension_coverage(content: &str) -> Result<(), String> {
    let Some(body) = coverage_section(content) else {
        return Err("`## Dimension coverage` matrix is missing".to_string());
    };

    // N/A reasons we refuse when they stand alone (no verifiable content).
    const TRIVIAL: &[&str] = &[
        "not relevant",
        "pas pertinent",
        "n/a",
        "na",
        "unknown",
        "none",
        "-",
        "",
    ];

    let mut problems: Vec<String> = Vec::new();
    let mut missing: Vec<&str> = Vec::new();
    for dim in COVERAGE_DIMENSIONS {
        let rows = dimension_rows(body, dim);
        let row = match rows.as_slice() {
            [] => {
                missing.push(dim);
                continue;
            }
            [r] => *r,
            _ => {
                problems.push(format!(
                    "dimension `{}` appears {} times — exactly one row per dimension",
                    dim,
                    rows.len()
                ));
                continue;
            }
        };
        let cells: Vec<&str> = row
            .trim()
            .trim_matches('|')
            .split('|')
            .map(plain_cell)
            .collect();
        let outcome = cells.get(1).copied().unwrap_or("");
        let evidence = cells.get(2).copied().unwrap_or("");
        let o = outcome.to_ascii_lowercase();
        // `scanned` must be the full phrase (em-dash OR plain hyphen tolerated) —
        // a bare "scanned later" / "scanned?" must NOT pass (Codex re-review).
        let valid_prefix = o.starts_with("findings")
            || o.starts_with("scanned — nothing substantiable")
            || o.starts_with("scanned - nothing substantiable")
            || o.starts_with("scanned – nothing substantiable")
            || o.starts_with("scanned -- nothing substantiable")
            || o.starts_with("n/a");
        if outcome.is_empty() || !valid_prefix {
            problems.push(format!(
                "dimension `{}`: outcome must start with `findings` / `scanned — nothing substantiable` / `N/A:`, got `{}`",
                dim, outcome
            ));
            continue;
        }
        if evidence.is_empty() {
            problems.push(format!(
                "dimension `{}`: evidence/reason cell is empty",
                dim
            ));
            continue;
        }
        if *dim == "Dependencies" && !o.starts_with("n/a") && !states_version_source(row) {
            problems.push(format!(
                "dimension `Dependencies`: {DEPENDENCIES_SOURCE_FORMS}"
            ));
            continue;
        }
        if o.starts_with("n/a") {
            // Reason after `N/A:` (or, failing that, the evidence cell) must be non-trivial.
            let reason = outcome
                .split_once(':')
                .map(|(_, r)| r.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or(evidence);
            if TRIVIAL.contains(&reason.to_ascii_lowercase().trim()) {
                problems.push(format!(
                    "dimension `{}`: N/A needs a human-verifiable reason, got `{}`",
                    dim, reason
                ));
            }
        }
    }
    if !missing.is_empty() {
        problems.push(format!(
            "coverage matrix missing rows: {}",
            missing.join(", ")
        ));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// The `## Dimension coverage` section: from its heading until the next `## `
/// heading or EOF.
fn coverage_section(content: &str) -> Option<&str> {
    let sec_start = content.find("## Dimension coverage")?;
    let after = &content[sec_start..];
    Some(after.find("\n## ").map(|n| &after[..n]).unwrap_or(after))
}

/// The table rows of `body` whose first cell names `dim`.
///
/// Match the row by a case-insensitive PREFIX on the first cell, not an
/// exact equality: agents naturally embellish the canonical label
/// (e.g. `Accessibility (a11y)`, `Documentation drift / docs`) and an
/// exact match would mis-count those as a missing row and FAIL Step 8.
/// None of the 10 dimension names is a prefix of another, so a prefix
/// match stays unambiguous. (Fixes the 2026-06-03 self-inflicted
/// Step-8-red on DOCROMS_WEB: the agent wrote `Accessibility (a11y)`.)
fn dimension_rows<'a>(body: &'a str, dim: &str) -> Vec<&'a str> {
    let dim_lc = dim.to_ascii_lowercase();
    body.lines()
        .filter(|l| {
            let l = l.trim();
            l.starts_with('|') && {
                let first = l.trim_start_matches('|').split('|').next().unwrap_or("");
                plain_cell(first).to_ascii_lowercase().starts_with(&dim_lc)
            }
        })
        .collect()
}

/// KT-1364 — the canonical outcomes a merged cell may start with: the length of
/// the prefix to keep in the Outcome cell. `None` when the cell starts with
/// anything else (`Scanned — large modules found…` is not a canonical outcome).
fn canonical_outcome_prefix(cell: &str) -> Option<usize> {
    let lower = cell.to_ascii_lowercase();
    let boundary = |at: usize| {
        lower[at..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric())
    };
    if lower.starts_with("findings") && boundary("findings".len()) {
        return Some("findings".len());
    }
    for dash in ["—", "–", "--", "-"] {
        let phrase = format!("scanned {dash} nothing substantiable");
        if lower.starts_with(&phrase) && boundary(phrase.len()) {
            return Some(phrase.len());
        }
    }
    // `N/A` is the outcome only when a `:` or a dash follows it.
    if lower.starts_with("n/a") && lower[3..].trim_start().starts_with([':', '—', '–', '-']) {
        return Some(3);
    }
    None
}

/// `| Dimension | Outcome and evidence merged |` split into
/// `| Dimension | Outcome | Evidence |`, when the second cell starts with a
/// canonical outcome and something follows it. `None` for any other shape.
fn split_two_column_row(row: &str) -> Option<String> {
    let trimmed = row.trim();
    if !trimmed.starts_with('|') {
        return None;
    }
    let cells: Vec<&str> = trimmed.trim_matches('|').split('|').collect();
    let [first, merged] = cells.as_slice() else {
        return None;
    };
    let merged = merged.trim();
    let cut = canonical_outcome_prefix(merged)?;
    let (outcome, rest) = merged.split_at(cut);
    let evidence = rest
        .trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ':' | ';' | ',' | '—' | '–' | '-')
        })
        .trim();
    if evidence.is_empty() {
        return None;
    }
    Some(format!("| {} | {} | {} |", first.trim(), outcome, evidence))
}

/// KT-1364 — the matrix with its unambiguous 2-column rows split. `None` when
/// no row needed it.
pub(crate) fn repaired_coverage_matrix(content: &str) -> Option<String> {
    let sec_start = content.find("## Dimension coverage")?;
    let body = coverage_section(content)?;
    let body_end = sec_start + body.len();
    let mut output = String::with_capacity(content.len() + 32);
    output.push_str(&content[..sec_start]);
    let mut changed = false;
    for line in body.split_inclusive('\n') {
        let (text, newline) = match line.strip_suffix('\n') {
            Some(text) => (text, "\n"),
            None => (line, ""),
        };
        let is_dimension_row = COVERAGE_DIMENSIONS
            .iter()
            .any(|dim| !dimension_rows(text, dim).is_empty());
        let split = is_dimension_row
            .then(|| split_two_column_row(text))
            .flatten();
        let sourced = with_dependencies_source(split.as_deref().unwrap_or(text));
        match sourced.or(split) {
            Some(row) => {
                let indent = &text[..text.len() - text.trim_start().len()];
                output.push_str(indent);
                output.push_str(&row);
                output.push_str(newline);
                changed = true;
            }
            None => output.push_str(line),
        }
    }
    output.push_str(&content[body_end..]);
    changed.then_some(output)
}

/// The Dependencies row when it names no version source: Kronn says the
/// versions are not verified rather than failing the step (docroms A/B, 19/10).
/// `None` for any other row, an N/A row or a row that already states one.
fn with_dependencies_source(row: &str) -> Option<String> {
    let trimmed = row.trim();
    if dimension_rows(trimmed, "Dependencies").is_empty() || states_version_source(trimmed) {
        return None;
    }
    let cells: Vec<&str> = trimmed
        .trim_matches('|')
        .split('|')
        .map(plain_cell)
        .collect();
    if cells.len() < 3 || cells[1].to_ascii_lowercase().starts_with("n/a") || cells[2].is_empty() {
        return None;
    }
    let body = trimmed.strip_suffix('|')?.trim_end();
    Some(format!(
        "{body}; source used: not stated (versions not verified) |"
    ))
}

/// Apply [`repaired_coverage_matrix`] to the tech-debt index of this step.
/// Returns whether the file was rewritten.
pub(crate) fn repair_coverage_rows(project_path: &Path, target_file: &str) -> bool {
    if DocsRoot::of(project_path).strip(target_file) != Some("inconsistencies-tech-debt.md") {
        return false;
    }
    let path = project_path.join(target_file);
    let Ok(Some(bytes)) = crate::core::fs_guard::guarded_read(project_path, &path) else {
        return false;
    };
    let Ok(content) = String::from_utf8(bytes) else {
        return false;
    };
    let Some(repaired) = repaired_coverage_matrix(&content) else {
        return false;
    };
    match crate::core::fs_guard::guarded_replace(project_path, &path, repaired.as_bytes()) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(target_file, %error, "could not repair the coverage matrix rows");
            false
        }
    }
}

/// The forms a Dependencies row may state its source in, named in the refusal
/// so the retry knows exactly what to write (KT-1295).
const DEPENDENCIES_SOURCE_FORMS: &str = "evidence must state its source in one of these forms: \
`source used: …` or `source: …` (any case), a `[src: deps: <manager>/<package>@<YYYY-MM-DD>]` \
citation from the dependency watch table, or `not verified: no source`";

/// KT-1000 — a Dependencies verdict names where its versions came from. A
/// row Kronn's TD-index resync rewrote keeps the TDs, which carry the source.
/// KT-1295 — the wording is not the test: a `source:` label or a well-formed
/// `[src: deps: …]` citation states a source as well as `source used:` does.
/// The citation is only parsed here; the citation gate checks it against the
/// watch table and refuses a fabricated one.
fn states_version_source(row: &str) -> bool {
    let row_lc = row.to_lowercase();
    has_source_label(&row_lc, "source used:")
        || has_source_label(&row_lc, "source:")
        || row_lc.contains("not verified")
        || row_lc.contains("kronn resync:")
        || crate::core::anti_halluc::extract_source_markers(row)
            .iter()
            .any(|marker| crate::core::anti_halluc::dep_citation(marker).is_some())
}

/// `label` (`source:`, `source used:`) as a word of its own: `resource:`,
/// `resource used:` and `open-source:` are not a label.
fn has_source_label(row_lc: &str, label: &str) -> bool {
    row_lc.match_indices(label).any(|(at, _)| {
        row_lc[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '_'))
    })
}

/// Resolve the source-of-truth template path for a project-relative
/// docs path. Returns `None` if no template ships with that name
/// (e.g. a sub-audit's `inconsistencies-security.md` doesn't have a
/// pre-installed template).
fn template_source_for(target_file: &str) -> Option<PathBuf> {
    // Templates live under `templates/` relative to the repo root.
    // The resolver in `api::projects` handles WSL paths + Docker
    // container layouts; we reuse it so this module works in both
    // local-cargo and docker-prod paths.
    let template_dir = crate::api::projects::resolve_templates_dir();
    if !template_dir.exists() {
        return None;
    }
    let candidate = template_dir.join(target_file);
    if candidate.exists() {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serial_test::serial;
    use std::io::Write;

    // All tests that mutate the `KRONN_TEMPLATES_DIR` env var are
    // serialized under the `kronn_templates_env` key so they don't
    // race with each other or with mcp_scanner_test.rs (which touches
    // the same env var). Tests that don't read the env var are left
    // parallel.

    /// Puts `KRONN_TEMPLATES_DIR` back when it drops: a later test never reads a removed directory.
    #[must_use = "KRONN_TEMPLATES_DIR goes back when the guard drops"]
    struct TemplatesDirGuard(Option<std::ffi::OsString>);

    impl TemplatesDirGuard {
        fn capture() -> Self {
            Self(crate::core::child_env::var_os("KRONN_TEMPLATES_DIR"))
        }
    }

    impl Drop for TemplatesDirGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", value),
                None => crate::core::child_env::remove_var("KRONN_TEMPLATES_DIR"),
            }
        }
    }

    /// The fixture's temporary directory, and the guard that puts the variable back.
    struct Fixture {
        _templates: TemplatesDirGuard,
        _dir: tempfile::TempDir,
    }

    /// Build a fake project root with `target_file` written at the
    /// requested size, paired with a fake `templates/` directory
    /// containing a template of the requested size.
    fn fixture(target_file: &str, dst_bytes: usize, template_bytes: usize) -> (Fixture, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("project");
        let templates = tmp.path().join("templates");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&templates).unwrap();

        let dst = project.join(target_file);
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut f = std::fs::File::create(&dst).unwrap();
        if dst_bytes > 0 {
            f.write_all(&vec![b'x'; dst_bytes]).unwrap();
        }
        let tsrc = templates.join(target_file);
        if let Some(p) = tsrc.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut t = std::fs::File::create(&tsrc).unwrap();
        if template_bytes > 0 {
            t.write_all(&vec![b'y'; template_bytes]).unwrap();
        }
        // KRONN_TEMPLATES_DIR is consumed by resolve_templates_dir
        // when set; the function honors it as the override so tests
        // can point at our fake templates root.
        let guard = TemplatesDirGuard::capture();
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", &templates);
        let fixture = Fixture {
            _templates: guard,
            _dir: tmp,
        };
        (fixture, project)
    }

    #[test]
    fn review_pseudo_step_is_always_ok() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (success, warn) = validate_step_output(true, tmp.path(), "REVIEW");
        assert!(success);
        assert!(warn.is_none());
    }

    #[test]
    fn empty_target_file_path_is_passthrough() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (success, warn) = validate_step_output(true, tmp.path(), "");
        assert!(success);
        assert!(warn.is_none());
    }

    #[test]
    fn non_docs_path_is_passthrough() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (success, _) = validate_step_output(true, tmp.path(), "src/foo.rs");
        assert!(success);
    }

    #[test]
    fn already_failed_cli_is_preserved() {
        // If the CLI itself exited non-zero, we don't override the
        // success bit — the failure is already loud.
        let tmp = tempfile::TempDir::new().unwrap();
        let (success, _) = validate_step_output(false, tmp.path(), "REVIEW");
        assert!(!success);
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn healthy_dest_passes_through() {
        let (_tmp, project) = fixture("docs/foo.md", 1000, 1000);
        let (success, warn) = validate_step_output(true, &project, "docs/foo.md");
        assert!(success);
        assert!(warn.is_none());
    }

    // ── Dimension coverage matrix (Codex review) ──────────────────────────
    fn valid_coverage_matrix() -> String {
        let mut s = String::from(
            "## Dimension coverage\n\n| Dimension | Outcome | Evidence / reason |\n|---|---|---|\n",
        );
        for (dim, outcome, ev) in [
            (
                "Dependencies",
                "findings",
                "TD-x; source used: dependency watch dated 2026-10-04",
            ),
            ("Security", "findings", "TD-y"),
            (
                "Code quality",
                "scanned — nothing substantiable",
                "read src/, clean",
            ),
            ("Scalability", "N/A: no DB/ORM layer", "grep: no ORM import"),
            ("Maintainability", "scanned — nothing substantiable", "ok"),
            ("Accessibility", "N/A: no web surface", "CLI binary only"),
            ("Observability", "findings", "TD-z"),
            ("Compliance", "scanned — nothing substantiable", "MIT only"),
            (
                "Performance",
                "N/A: not perf-sensitive per README",
                "README says batch tool",
            ),
            ("Documentation drift", "findings", "TD-w"),
        ] {
            s.push_str(&format!("| {} | {} | {} |\n", dim, outcome, ev));
        }
        s
    }

    // ── detector disposition gate (chantier 1b) ──
    use crate::core::audit_detectors::{DetectedSignal, Severity};

    fn mk_signal(id: &'static str, ev: &str, title: &str) -> DetectedSignal {
        DetectedSignal {
            detector_id: id,
            dimension: "Security",
            severity: Severity::Medium,
            title: title.into(),
            evidence: ev.into(),
        }
    }

    #[test]
    fn disposition_gate_empty_signals_is_none() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert!(check_detector_disposition(tmp.path(), &[]).is_none());
    }

    #[test]
    fn disposition_gate_fails_on_unaddressed_signal() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        // Index cites the CSP file but never the _blank template.
        std::fs::write(
            docs.join("inconsistencies-tech-debt.md"),
            "## Baseline\nCSP in src/Headers.php reviewed.\n",
        )
        .unwrap();
        let signals = vec![
            mk_signal("csp-unsafe", "src/Headers.php:87", "CSP unsafe-eval"),
            mk_signal(
                "blank-noopener",
                "templates/pages/projets.html.twig:12",
                "_blank w/o noopener",
            ),
        ];
        let w = check_detector_disposition(tmp.path(), &signals)
            .expect("an unaddressed signal must produce a blocking warning");
        assert!(!w.repaired);
        assert!(
            w.reason.contains("projets.html.twig"),
            "warning names the undisposed file: {}",
            w.reason
        );
        assert!(
            !w.reason.contains("Headers.php"),
            "the cited file must NOT be flagged: {}",
            w.reason
        );
    }

    #[test]
    fn disposition_gate_passes_when_all_addressed() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        // Index LISTS the TD id (a disposed TD is referenced in the index)
        // so it counts toward the combined surface (Codex 1b #1).
        std::fs::write(
            docs.join("inconsistencies-tech-debt.md"),
            "## Current list\n- TD-20260603-blank — see detail\n",
        )
        .unwrap();
        // The TD detail file addresses the _blank template (combined surface).
        std::fs::write(
            docs.join("tech-debt/TD-20260603-blank.md"),
            "Tabnabbing in templates/pages/projets.html.twig — add rel=noopener.\n",
        )
        .unwrap();
        let signals = vec![mk_signal(
            "blank-noopener",
            "templates/pages/projets.html.twig:12",
            "x",
        )];
        assert!(
            check_detector_disposition(tmp.path(), &signals).is_none(),
            "signal addressed in a TD detail file (listed in the index) must pass the gate"
        );
    }

    #[test]
    fn disposition_gate_orphan_td_not_in_index_does_not_dispose() {
        // Codex 1b review (2026-06-04): an old TD file left on disk but NO
        // LONGER referenced in the freshly-written index must NOT satisfy
        // the gate — otherwise history masks an undisposed signal on an
        // in-place re-audit. Same content as the passing test above, but
        // the index does NOT list the TD id → the signal is undisposed.
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        std::fs::write(
            docs.join("inconsistencies-tech-debt.md"),
            "## Current list\nsee detail files\n", // no TD id referenced
        )
        .unwrap();
        std::fs::write(
            docs.join("tech-debt/TD-20260603-blank.md"),
            "Tabnabbing in templates/pages/projets.html.twig — add rel=noopener.\n",
        )
        .unwrap();
        let signals = vec![mk_signal(
            "blank-noopener",
            "templates/pages/projets.html.twig:12",
            "x",
        )];
        let w = check_detector_disposition(tmp.path(), &signals)
            .expect("orphan TD not in the index must NOT dispose the signal");
        assert!(w.reason.contains("projets.html.twig"), "got: {}", w.reason);
    }

    #[test]
    fn the_retry_feedback_names_each_signal_with_the_text_the_gate_looks_for() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        std::fs::write(docs.join("inconsistencies-tech-debt.md"), "## Baseline\n").unwrap();
        let signals = vec![
            mk_signal(
                "csp-unsafe",
                "templates/Home/poc.html.twig:6",
                "CSP unsafe-eval",
            ),
            mk_signal(
                "inline-script",
                "templates/home/index.html.twig:14",
                "Inline script",
            ),
        ];
        let gap = detector_disposition_gap(tmp.path(), &signals).expect("two signals");
        assert_eq!(gap.count, 2);
        assert!(gap
            .feedback
            .contains("CSP unsafe-eval (`templates/Home/poc.html.twig:6`): write `templates/home/poc.html.twig`"));
        assert!(gap
            .feedback
            .contains("Inline script (`templates/home/index.html.twig:14`): write `templates/home/index.html.twig`"));
        assert!(gap
            .feedback
            .contains("a sheet missing from the index is not read"));

        // The file name with the flagged line is the other form the gate reads.
        std::fs::write(
            docs.join("inconsistencies-tech-debt.md"),
            "- poc.html.twig:6 and index.html.twig:14 are covered by the CSP note\n",
        )
        .unwrap();
        assert!(detector_disposition_gap(tmp.path(), &signals).is_none());
    }

    #[test]
    fn unaddressed_signals_are_listed_for_triage_once_and_the_gate_then_passes() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        let index = docs.join("inconsistencies-tech-debt.md");
        let original = "# Debt\n\n## Dimension coverage\n\n| a | b | c |\n\n## Notes\nKept.\n";
        std::fs::write(&index, original).unwrap();
        let signals = vec![
            mk_signal("csp-unsafe", "src/Headers.php:87", "CSP unsafe-eval"),
            mk_signal("blank-noopener", "templates/projets.html.twig:12", "_blank"),
        ];
        assert_eq!(settle_unaddressed_signals(tmp.path(), &signals), Some(2));
        let written = std::fs::read_to_string(&index).unwrap();
        assert!(written.starts_with(original.trim_end()), "{written}");
        assert!(
            written.contains("## Unaddressed detector signals"),
            "{written}"
        );
        assert!(written.contains("src/Headers.php:87"), "{written}");
        // Kronn's own record of the omissions is not a disposition by the agent.
        assert!(check_detector_disposition(tmp.path(), &signals).is_some());
        // Settling again rebuilds the same section: nothing is rewritten.
        assert_eq!(settle_unaddressed_signals(tmp.path(), &signals), Some(2));
        assert_eq!(std::fs::read_to_string(&index).unwrap(), written);
        // A later signal replaces the section instead of stacking another.
        let more = vec![mk_signal(
            "csp-unsafe",
            "src/Other.php:3",
            "CSP unsafe-eval",
        )];
        assert_eq!(settle_unaddressed_signals(tmp.path(), &more), Some(1));
        let replaced = std::fs::read_to_string(&index).unwrap();
        assert_eq!(
            replaced.matches("## Unaddressed detector signals").count(),
            1
        );
        assert!(replaced.contains("src/Other.php:3"));
        assert!(!replaced.contains("src/Headers.php:87"));
        // No index to append to: the failure stands.
        let empty = tempfile::TempDir::new().unwrap();
        assert_eq!(settle_unaddressed_signals(empty.path(), &signals), None);
    }

    #[test]
    fn a_later_settlement_lists_every_signal_still_open_not_only_the_new_one() {
        // Review of 41b23d78d: settle([A]) then settle([A, B]) kept only B and
        // the recheck found A open again.
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        let index = docs.join("inconsistencies-tech-debt.md");
        std::fs::write(&index, "# Debt\n\n## Notes\nKept.\n").unwrap();
        let a = mk_signal("csp-unsafe", "src/Headers.php:87", "CSP unsafe-eval");
        let b = mk_signal("blank-noopener", "templates/p.html.twig:12", "_blank");
        assert_eq!(
            settle_unaddressed_signals(tmp.path(), std::slice::from_ref(&a)),
            Some(1)
        );
        let both = vec![a.clone(), b.clone()];
        assert_eq!(settle_unaddressed_signals(tmp.path(), &both), Some(2));
        let written = std::fs::read_to_string(&index).unwrap();
        assert_eq!(
            written.matches("## Unaddressed detector signals").count(),
            1
        );
        assert!(written.contains("src/Headers.php:87"), "{written}");
        assert!(written.contains("templates/p.html.twig:12"), "{written}");
        assert!(written.contains("## Notes\nKept."), "{written}");
        // The agent's own disposition of A still removes it from the listing.
        std::fs::write(
            &index,
            format!(
                "# Debt\n\nsrc/Headers.php:87 is a TD.\n\n{}",
                &written[written.find("## Unaddressed").unwrap()..]
            ),
        )
        .unwrap();
        assert_eq!(settle_unaddressed_signals(tmp.path(), &both), Some(1));
        let narrowed = std::fs::read_to_string(&index).unwrap();
        assert!(!narrowed.contains("| `src/Headers.php:87`"), "{narrowed}");
        assert!(narrowed.contains("templates/p.html.twig:12"), "{narrowed}");
    }

    #[test]
    fn coverage_matrix_valid_passes() {
        assert!(validate_dimension_coverage(&valid_coverage_matrix()).is_ok());
    }

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn coverage_feedback_rechecks_the_index_without_modifying_it() {
        let target = "docs/inconsistencies-tech-debt.md";
        let (_tmp, project) = fixture(target, 0, 512);
        let project = project.as_path();
        assert!(coverage_repair_feedback(project, target).is_none());
        let malformed = valid_coverage_matrix().replace(
            "| Accessibility | N/A: no web surface | CLI binary only |",
            "| Accessibility | N/A: no web surface |",
        );
        std::fs::write(project.join(target), &malformed).unwrap();
        let feedback = coverage_repair_feedback(project, target).unwrap();
        assert!(
            feedback.contains("Accessibility")
                && feedback.contains("evidence/reason cell is empty")
        );
        assert!(feedback.contains("THREE cells") && feedback.contains("human-owned"));
        assert_eq!(
            std::fs::read_to_string(project.join(target)).unwrap(),
            malformed
        );
        assert!(coverage_repair_feedback(project, "docs/AGENTS.md").is_none());
        std::fs::write(
            project.join(target),
            format!("{malformed}\n{{{{PROJECT_NAME}}}}\n"),
        )
        .unwrap();
        assert!(
            coverage_repair_feedback(project, target).is_none(),
            "an unfilled template needs the whole step, not only its matrix"
        );
        std::fs::write(project.join(target), valid_coverage_matrix()).unwrap();
        assert!(
            coverage_repair_feedback(project, target).is_none(),
            "a corrected index must not carry stale feedback"
        );
    }

    #[test]
    fn coverage_matrix_embellished_dimension_label_passes() {
        // Regression (2026-06-03 self-inflicted Step-8-red on DOCROMS_WEB):
        // the agent wrote `Accessibility (a11y)` as the row label. An exact
        // `eq_ignore_ascii_case` match mis-counted it as a missing row and
        // FAILED Step 8 → resume re-ran → run Interrupted. A prefix match
        // accepts the natural embellishment while staying unambiguous.
        let m = valid_coverage_matrix()
            .replace("| Accessibility |", "| Accessibility (a11y) |")
            .replace("| Documentation drift |", "| Documentation drift / docs |");
        assert!(
            validate_dimension_coverage(&m).is_ok(),
            "embellished labels must still match"
        );
    }

    #[test]
    fn coverage_matrix_with_bold_labels_and_outcomes_passes() {
        let mut m = valid_coverage_matrix();
        for dim in COVERAGE_DIMENSIONS {
            m = m.replace(&format!("| {dim} |"), &format!("| **{dim}** |"));
        }
        let m = m.replace("| findings |", "| *findings* |");
        assert!(
            validate_dimension_coverage(&m).is_ok(),
            "{:?}",
            validate_dimension_coverage(&m)
        );
    }

    /// KT-1000 — a Dependencies verdict without its version source is refused;
    /// N/A (no manifest) needs none.
    #[test]
    fn coverage_matrix_dependencies_row_must_state_its_version_source() {
        let row =
            "| Dependencies | findings | TD-x; source used: dependency watch dated 2026-10-04 |";
        let silent = valid_coverage_matrix().replace(row, "| Dependencies | findings | TD-x |");
        let err = validate_dimension_coverage(&silent).unwrap_err();
        assert!(
            err.contains("Dependencies") && err.contains("source used"),
            "{err}"
        );

        let unverified = valid_coverage_matrix().replace(
            row,
            "| Dependencies | scanned — nothing substantiable | Not verified: no source for latest versions |",
        );
        assert!(validate_dimension_coverage(&unverified).is_ok());

        let not_applicable = valid_coverage_matrix().replace(
            row,
            "| Dependencies | N/A: no package manifest | ls: no lockfile |",
        );
        assert!(validate_dimension_coverage(&not_applicable).is_ok());

        let resynced = valid_coverage_matrix().replace(
            row,
            "| Dependencies | findings | Kronn resync: 1 active TD on file after the dimension audits: TD-1 (previous outcome: scanned) |",
        );
        assert!(validate_dimension_coverage(&resynced).is_ok());
    }

    /// KT-1295 — the row the bench refused (a `source:` label, three `deps:`
    /// citations) passes; so does a bare citation or a `Source:` in any case;
    /// a cell with no source at all still fails, naming every accepted form.
    #[test]
    fn coverage_matrix_dependencies_source_is_accepted_in_every_stated_form() {
        let row =
            "| Dependencies | findings | TD-x; source used: dependency watch dated 2026-10-04 |";
        let with = |cells: &str| valid_coverage_matrix().replace(row, cells);

        let bench_row = "| Dependencies | findings: TD-20261016-outdated-dependencies | Declared dependencies significantly behind latest; source: [src: deps: JS / TS/argparse@2026-10-16], [src: deps: JS / TS/joi@2026-10-16], [src: deps: JS / TS/qs@2026-10-16] |";
        assert!(validate_dimension_coverage(&with(bench_row)).is_ok());

        for evidence in [
            "TD-x; Source: dependency watch dated 2026-10-16",
            "TD-x; SOURCE USED: dependency watch",
            "TD-x behind latest [src: deps: npm/react@2026-10-16]",
            "TD-x behind latest [SRC: deps: npm/@types/node@2026-10-16]",
        ] {
            let m = with(&format!("| Dependencies | findings | {evidence} |"));
            assert!(validate_dimension_coverage(&m).is_ok(), "{evidence}");
        }

        for evidence in [
            "TD-x behind latest",
            "TD-x; resource: the lockfile; open-source: yes",
            "TD-x; resource used: the lockfile",
            "TD-x; open-source used: yes",
            "TD-x [src: file: package.json:12]",
            "TD-x [src: deps: npm/react]",
            "TD-x; no source available",
        ] {
            let m = with(&format!("| Dependencies | findings | {evidence} |"));
            let err = validate_dimension_coverage(&m).unwrap_err();
            assert!(err.contains("Dependencies"), "{evidence}: {err}");
            for form in [
                "source used: …",
                "source: …",
                "[src: deps:",
                "not verified: no source",
            ] {
                assert!(err.contains(form), "{evidence}: {err}");
            }
        }
    }

    /// A Node service's step 8: the rows where the outcome and the evidence share one
    /// cell, as the matrix came out of the bench.
    fn node_service_matrix() -> String {
        let mut s = valid_coverage_matrix();
        for (dim, merged) in [
            ("Security", "Findings: [TD-20261016-apache-root-user](tech-debt/TD-20261016-apache-root-user.md) (root user…) [src: file: docs/AGENTS.md:1] ; no hardcoded secrets found"),
            ("Code quality", "Findings: [TD-20261016-large-modules](tech-debt/TD-20261016-large-modules.md) (modules over 800 lines)"),
            ("Scalability", "Scanned - nothing substantiable ; no queue, no shared state"),
            ("Maintainability", "findings — [TD-20261016-no-tests](tech-debt/TD-20261016-no-tests.md)"),
            ("Accessibility", "N/A — backend API service, no rendered UI"),
            ("Compliance", "N/A: no personal data processed"),
            ("Documentation drift", "Findings: [TD-20261016-stale-readme](tech-debt/TD-20261016-stale-readme.md)"),
        ] {
            let row = s
                .lines()
                .find(|l| l.starts_with(&format!("| {dim} |")))
                .unwrap()
                .to_string();
            s = s.replace(&row, &format!("| {dim} | {merged} |"));
        }
        s
    }

    /// KT-1364 — one feedback names every problem; one row per retry ran the
    /// attempts out on Node service.
    #[test]
    fn coverage_matrix_reports_every_problem_at_once() {
        let err = validate_dimension_coverage(&node_service_matrix()).unwrap_err();
        for dim in [
            "Security",
            "Code quality",
            "Scalability",
            "Maintainability",
            "Accessibility",
            "Compliance",
            "Documentation drift",
        ] {
            assert!(err.contains(&format!("dimension `{dim}`")), "{dim}: {err}");
        }
        // A missing row and a duplicated one are reported with the rest.
        let broken = valid_coverage_matrix()
            .replace("| Security | findings | TD-y |\n", "")
            .replace(
                "| Observability | findings | TD-z |\n",
                "| Observability | findings | TD-z |\n| Observability | findings | TD-z2 |\n",
            )
            .replace(
                "| Compliance | scanned — nothing substantiable | MIT only |",
                "| Compliance | scanned — nothing substantiable | |",
            );
        let err = validate_dimension_coverage(&broken).unwrap_err();
        assert!(err.contains("`Observability` appears 2 times"), "{err}");
        assert!(
            err.contains("`Compliance`: evidence/reason cell is empty"),
            "{err}"
        );
        assert!(err.contains("missing rows: Security"), "{err}");
    }

    /// KT-1364 — a Node service's 2-column rows are split on their canonical outcome.
    #[test]
    fn two_column_coverage_rows_are_split_on_their_canonical_outcome() {
        let repaired = repaired_coverage_matrix(&node_service_matrix()).unwrap();
        assert!(validate_dimension_coverage(&repaired).is_ok(), "{repaired}");
        assert!(repaired.contains("| Security | Findings | [TD-20261016-apache-root-user]"));
        assert!(repaired.contains(
            "| Scalability | Scanned - nothing substantiable | no queue, no shared state |"
        ));
        assert!(repaired.contains("| Accessibility | N/A | backend API service, no rendered UI |"));
        assert!(repaired.contains("| Compliance | N/A | no personal data processed |"));
        // The rows already in three cells are untouched.
        assert!(repaired.contains("| Observability | findings | TD-z |"));
        assert!(repaired_coverage_matrix(&valid_coverage_matrix()).is_none());
    }

    /// KT-1364 — nothing but a canonical outcome is split.
    #[test]
    fn a_dependencies_row_without_a_version_source_says_it_is_not_verified() {
        // docroms A/B (19/10): three retries never named the source.
        let silent = valid_coverage_matrix().replace(
            "| Dependencies | findings | TD-x; source used: dependency watch dated 2026-10-04 |",
            "| Dependencies | scanned — nothing substantiable | symfony 8.1 current |",
        );
        assert!(validate_dimension_coverage(&silent).is_err());
        let repaired = repaired_coverage_matrix(&silent).expect("the row is completed");
        assert!(
            repaired.contains("| Dependencies | scanned — nothing substantiable | symfony 8.1 current; source used: not stated (versions not verified) |"),
            "{repaired}"
        );
        assert!(validate_dimension_coverage(&repaired).is_ok());
        // A row that states its source, or an N/A row, is left alone.
        assert!(repaired_coverage_matrix(&valid_coverage_matrix()).is_none());
        let na = valid_coverage_matrix().replace(
            "| Dependencies | findings | TD-x; source used: dependency watch dated 2026-10-04 |",
            "| Dependencies | N/A: no manifest in the repo | ls shows none |",
        );
        assert!(repaired_coverage_matrix(&na).is_none());
    }

    #[test]
    fn two_column_rows_without_a_canonical_outcome_are_left_for_the_feedback() {
        for merged in [
            "Scanned — large modules found in src/",
            "Scanned later",
            "Findingsish TD-x",
            "N/A backend service",
            "Findings",
            "N/A —",
            "TD-x only",
        ] {
            let m = valid_coverage_matrix().replace(
                "| Security | findings | TD-y |",
                &format!("| Security | {merged} |"),
            );
            assert!(repaired_coverage_matrix(&m).is_none(), "{merged}");
            assert!(validate_dimension_coverage(&m).is_err(), "{merged}");
        }
    }

    /// KT-1364 — the repair is written to the index, only to the index.
    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn the_index_is_rewritten_with_its_two_column_rows_split() {
        let target = "docs/inconsistencies-tech-debt.md";
        let (_tmp, project) = fixture(target, 0, 512);
        std::fs::write(project.join(target), node_service_matrix()).unwrap();
        assert!(repair_coverage_rows(&project, target));
        let (_, warning) = validate_step_output(true, &project, target);
        assert!(warning.is_none_or(|w| !w.reason.contains("coverage")));
        assert!(!repair_coverage_rows(&project, target));
        assert!(!repair_coverage_rows(&project, "docs/decisions.md"));
    }

    /// KT-1595 — the repair runs right after the agent; an index folder swapped
    /// for a link between the walk and the write never receives the rewrite.
    #[cfg(unix)] // swaps a folder for a symlink (std::os::unix)
    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn a_docs_folder_swapped_after_the_walk_never_receives_the_repaired_index() {
        use crate::core::fs_guard::swap_probe;
        let target = "docs/inconsistencies-tech-debt.md";
        let (_tmp, project) = fixture(target, 0, 512);
        std::fs::write(project.join(target), node_service_matrix()).unwrap();
        let external = tempfile::TempDir::new().unwrap();
        swap_probe::arm(&project.join("docs"), external.path());
        let repaired = repair_coverage_rows(&project, target);
        assert!(swap_probe::fired(), "the swap really happened");
        assert!(!repaired, "a write refused is not reported as done");
        assert_eq!(std::fs::read_dir(external.path()).unwrap().count(), 0);
    }

    /// KT-1295 — the retry feedback carries the accepted forms.
    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn coverage_feedback_names_the_accepted_dependencies_source_forms() {
        let target = "docs/inconsistencies-tech-debt.md";
        let (_tmp, project) = fixture(target, 0, 512);
        let silent = valid_coverage_matrix().replace(
            "| Dependencies | findings | TD-x; source used: dependency watch dated 2026-10-04 |",
            "| Dependencies | findings | TD-x |",
        );
        std::fs::write(project.join(target), silent).unwrap();
        let feedback = coverage_repair_feedback(&project, target).unwrap();
        assert!(
            feedback.contains("`source: …`")
                && feedback.contains("[src: deps:")
                && feedback.contains("not verified: no source"),
            "{feedback}"
        );
    }

    /// KT-1295 — the dash of `scanned — nothing substantiable` may be an
    /// en-dash or a double hyphen; the phrase itself stays required.
    #[test]
    fn coverage_matrix_scanned_outcome_tolerates_dash_variants() {
        let canonical = "| Code quality | scanned — nothing substantiable | read src/, clean |";
        for dash in ["–", "--", "-"] {
            let m = valid_coverage_matrix().replace(
                canonical,
                &format!(
                    "| Code quality | scanned {dash} nothing substantiable | read src/, clean |"
                ),
            );
            assert!(validate_dimension_coverage(&m).is_ok(), "{dash}");
        }
    }

    #[test]
    fn coverage_matrix_missing_section_fails() {
        let err = validate_dimension_coverage("# tech debt\nno matrix here").unwrap_err();
        assert!(err.contains("missing"), "{err}");
    }

    #[test]
    fn coverage_matrix_missing_a_dimension_fails() {
        // Drop the "Performance" row.
        let m = valid_coverage_matrix().replace(
            "| Performance | N/A: not perf-sensitive per README | README says batch tool |\n",
            "",
        );
        let err = validate_dimension_coverage(&m).unwrap_err();
        assert!(err.contains("Performance"), "{err}");
    }

    #[test]
    fn coverage_matrix_trivial_na_reason_fails() {
        let m = valid_coverage_matrix()
            .replace("N/A: no web surface", "N/A: pas pertinent")
            .replace("CLI binary only", "");
        let err = validate_dimension_coverage(&m).unwrap_err();
        assert!(
            err.to_lowercase().contains("verifiable") || err.contains("Accessibility"),
            "{err}"
        );
    }

    #[test]
    fn coverage_matrix_bad_outcome_prefix_fails() {
        let m = valid_coverage_matrix().replace(
            "| Security | findings | TD-y |",
            "| Security | maybe later | TD-y |",
        );
        let err = validate_dimension_coverage(&m).unwrap_err();
        assert!(err.contains("Security"), "{err}");
    }

    #[test]
    fn coverage_matrix_duplicate_dimension_fails() {
        // Two Security rows — rejected even though all 10 dimensions are present.
        let m = valid_coverage_matrix() + "| Security | findings | TD-dup |\n";
        let err = validate_dimension_coverage(&m).unwrap_err();
        assert!(err.contains("Security") && err.contains("appears"), "{err}");
    }

    #[test]
    fn coverage_matrix_vague_scanned_fails() {
        // `scanned later` must NOT satisfy the `scanned — nothing substantiable` outcome.
        let m = valid_coverage_matrix().replace(
            "| Code quality | scanned — nothing substantiable | read src/, clean |",
            "| Code quality | scanned later | read src/, clean |",
        );
        let err = validate_dimension_coverage(&m).unwrap_err();
        assert!(err.contains("Code quality"), "{err}");
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn empty_dest_flagged_never_repaired() {
        // 0 B vs 1000 B template — must flag, and (Codex r8) NEVER write
        // in place: the file may not belong to this run.
        let (_tmp, project) = fixture("docs/inconsistencies-tech-debt.md", 0, 1000);
        let (success, warn) =
            validate_step_output(true, &project, "docs/inconsistencies-tech-debt.md");
        assert!(!success, "empty dest must be reported as failure");
        let w = warn.expect("a warning must be emitted for empty output");
        assert!(!w.repaired, "no in-place repair, ever");
        assert!(w.reason.contains("empty (0 B)"));
        // File untouched (still 0 B at its own path).
        let after = std::fs::read(project.join("docs/inconsistencies-tech-debt.md")).unwrap();
        assert_eq!(after.len(), 0);
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn truncated_dest_flagged_and_preserved() {
        // 100 B vs 1000 B = 10 % → below 25 % threshold: flagged, intact.
        let (_tmp, project) = fixture("docs/architecture/overview.md", 100, 1000);
        let (success, warn) = validate_step_output(true, &project, "docs/architecture/overview.md");
        assert!(!success);
        let w = warn.unwrap();
        assert!(!w.repaired, "no in-place repair, ever");
        assert!(w.reason.contains("truncated"));
        let after = std::fs::read(project.join("docs/architecture/overview.md")).unwrap();
        assert_eq!(after.len(), 100, "the short output stays byte-intact");
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn dest_at_threshold_is_preserved() {
        // 300 B vs 1000 B = 30 % → above 25 % threshold, must NOT
        // flag or touch the user's content.
        let (_tmp, project) = fixture("docs/foo.md", 300, 1000);
        let before = std::fs::read(project.join("docs/foo.md")).unwrap();
        let (success, warn) = validate_step_output(true, &project, "docs/foo.md");
        assert!(success);
        assert!(warn.is_none());
        let after = std::fs::read(project.join("docs/foo.md")).unwrap();
        assert_eq!(
            before, after,
            "user content must be untouched above threshold"
        );
    }

    const COMMITS_TEMPLATE: &str = "# Commits\n\n> **TEMPLATE FILE.** Fill `{{...}}`.\n\n\
         ## Message convention\n\n<!-- Fill: message format only. -->\n{{COMMIT_CONVENTION}}\n\n\
         ## Attribution\n\n{{COMMIT_ATTRIBUTION_POLICY}}\n\n## Sign-off\n\n{{SIGNOFF_POLICY}}\n";

    const COMMITS_FILLED: &str = "# Commits\n\n## Message convention\n\n\
         Subjects read `type(scope) subject`, without a colon, in French.\n\n\
         ## Attribution\n\nNot formalized — ask before assuming.\n\n\
         ## Sign-off\n\n`Signed-off-by` on every commit.\n";

    #[test]
    #[serial(kronn_templates_env)]
    fn an_unfilled_commits_template_fails_the_coding_rules_step() {
        // KT-1387 — one A/B sample left `workflow/commits.md` as the template.
        let (_tmp, project) = fixture("docs/coding-rules.md", 1000, 1000);
        std::fs::write(
            project.join("docs/coding-rules.md"),
            "# Rules\n".repeat(150),
        )
        .unwrap();
        std::fs::create_dir_all(project.join("docs/workflow")).unwrap();
        std::fs::write(project.join("docs/workflow/commits.md"), COMMITS_TEMPLATE).unwrap();

        let (success, warning) = validate_step_output(true, &project, "docs/coding-rules.md");
        assert!(!success, "an unfilled commits.md must fail the step");
        let reason = warning.expect("the failure says why").reason;
        assert!(reason.contains("docs/workflow/commits.md"), "{reason}");
        assert!(reason.contains("{{COMMIT_CONVENTION}}"), "{reason}");
        assert!(reason.contains("template banner"), "{reason}");
        assert!(reason.contains("`<!-- Fill: -->` hint"), "{reason}");

        // It is sent back to the step with the exact failure.
        let feedback = companion_repair_feedback(&project, "docs/coding-rules.md").unwrap();
        assert!(feedback.contains("Commit facts"));
        assert!(feedback.contains("Not formalized"));

        // Filled from the facts, the step passes and nothing is sent back.
        std::fs::write(project.join("docs/workflow/commits.md"), COMMITS_FILLED).unwrap();
        let (success, warning) = validate_step_output(true, &project, "docs/coding-rules.md");
        assert!(success, "{:?}", warning.map(|w| w.reason));
        assert!(companion_repair_feedback(&project, "docs/coding-rules.md").is_none());
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn only_the_coding_rules_step_answers_for_commits_md_and_only_when_it_exists() {
        let (_tmp, project) = fixture("docs/glossary.md", 1000, 1000);
        std::fs::write(project.join("docs/glossary.md"), "# Glossary\n".repeat(150)).unwrap();
        std::fs::create_dir_all(project.join("docs/workflow")).unwrap();
        std::fs::write(project.join("docs/workflow/commits.md"), COMMITS_TEMPLATE).unwrap();
        assert!(unfilled_companion(&project, "docs/glossary.md").is_none());
        // A project without the document owes nothing.
        std::fs::remove_file(project.join("docs/workflow/commits.md")).unwrap();
        assert!(unfilled_companion(&project, "docs/coding-rules.md").is_none());
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn placeholder_leakage_is_detected_even_when_size_matches_template() {
        // 0.8.3 (#310) — DOCROMS_WEB user hit this: claude rate-limited
        // BEFORE writing decisions.md, the file stayed at exact template
        // (1.8K, 100% of template size), validate passed → audit
        // continued to Step 9 producing nothing → marked Audited
        // wrongly. The new placeholder check rejects the step even
        // though the size is right.
        let template_body = "# Decisions\n\n## Real content the agent should fill\n\n\
             | {{DECISION_1}} | {{REASON}} | {{ANTI_PATTERN}} | {{FILE_OR_USER}} |\n\
             | {{DECISION_2}} | {{REASON}} | {{ANTI_PATTERN}} | {{FILE_OR_USER}} |\n\n\
             Lots of useful prose to push template size above 200 B and \
             enough body to satisfy the 25% size ratio. "
            .repeat(2);
        let (_tmp, project) = fixture(
            "docs/decisions.md",
            template_body.len(),
            template_body.len(),
        );
        // Overwrite both with the identical placeholder-laden content so
        // the size ratio is 100% but the placeholders remain.
        std::fs::write(project.join("docs/decisions.md"), &template_body).unwrap();
        // Also overwrite the template (the fixture wrote `y`-bytes).
        let tpl_dir = crate::core::child_env::var("KRONN_TEMPLATES_DIR").unwrap();
        std::fs::write(
            std::path::PathBuf::from(tpl_dir).join("docs/decisions.md"),
            &template_body,
        )
        .unwrap();

        let (success, warn) = validate_step_output(true, &project, "docs/decisions.md");
        assert!(
            !success,
            "step with leaked placeholders must fail validation"
        );
        let w = warn.expect("a warning must be emitted");
        assert!(
            w.reason.contains("placeholders remain"),
            "warning must call out the placeholder leakage explicitly (got: {})",
            w.reason
        );
        assert!(
            !w.repaired,
            "no auto-repair when the file IS the template (re-running the step is the only path)"
        );
    }

    #[test]
    fn kronn_fills_the_dates_it_owns_and_nothing_else() {
        // KT-967 — run O6: qwen3.6:35b wrote 1,321 words of AGENTS.md and
        // left only `{{DATE}}`; the step failed on a value Kronn knows.
        let filled = fill_kronn_owned_placeholders(
            "audit=\"{{DATE}}\" reviewed {{ DATE }} keep {{TASK_1}}",
            "2026-10-03",
        );
        assert_eq!(
            filled,
            "audit=\"2026-10-03\" reviewed 2026-10-03 keep {{TASK_1}}"
        );
    }

    #[test]
    fn the_date_is_filled_only_in_a_document_the_agent_finished() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("a.md"), "done, reviewed {{DATE}}").unwrap();
        std::fs::write(docs.join("b.md"), "{{TASK_1}} reviewed {{DATE}}").unwrap();
        fill_step_owned_placeholders(tmp.path(), "docs/a.md", "2026-10-03");
        fill_step_owned_placeholders(tmp.path(), "docs/b.md", "2026-10-03");
        assert_eq!(
            std::fs::read_to_string(docs.join("a.md")).unwrap(),
            "done, reviewed 2026-10-03"
        );
        assert_eq!(
            std::fs::read_to_string(docs.join("b.md")).unwrap(),
            "{{TASK_1}} reviewed {{DATE}}"
        );
    }

    /// KT-1595 — the date fill runs right after the agent: a docs folder
    /// swapped for a link between the read and the write never receives it.
    #[cfg(unix)] // swaps a folder for a symlink (std::os::unix)
    #[test]
    fn a_docs_folder_swapped_after_the_read_never_receives_the_filled_date() {
        use crate::core::fs_guard::swap_probe;
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(docs.join("a.md"), "done, reviewed {{DATE}}").unwrap();
        let external = tempfile::TempDir::new().unwrap();
        std::fs::write(external.path().join("a.md"), "outside {{DATE}}").unwrap();
        swap_probe::arm_after(&docs, external.path(), 1);
        fill_step_owned_placeholders(tmp.path(), "docs/a.md", "2026-10-03");
        assert!(swap_probe::fired(), "the swap really happened");
        assert_eq!(
            std::fs::read_to_string(external.path().join("a.md")).unwrap(),
            "outside {{DATE}}",
            "the file behind the link is untouched"
        );
        assert_eq!(std::fs::read_dir(external.path()).unwrap().count(), 1);
    }

    /// KT-1595 round 5 (NEW-3): the validation reads after an agent are no
    /// oracle on an outside file a planted link points at.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_link_at_the_target_is_an_unreadable_snapshot_not_the_outside_content() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("docs")).unwrap();
        let external = tempfile::TempDir::new().unwrap();
        std::fs::write(external.path().join("a.md"), "outside").unwrap();
        std::os::unix::fs::symlink(external.path().join("a.md"), tmp.path().join("docs/a.md"))
            .unwrap();
        assert!(target_snapshot(tmp.path(), "docs/a.md").is_err());
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_linked_companion_is_not_read_for_placeholders() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = DocsRoot::of(tmp.path());
        let companion = root.file(tmp.path(), "workflow/commits.md");
        std::fs::create_dir_all(companion.parent().unwrap()).unwrap();
        let external = tempfile::TempDir::new().unwrap();
        std::fs::write(
            external.path().join("c.md"),
            "**TEMPLATE FILE.** {{OUTSIDE_NAME}}",
        )
        .unwrap();
        // Control: the same content as a plain file is reported.
        std::fs::copy(external.path().join("c.md"), &companion).unwrap();
        assert!(unfilled_companion(tmp.path(), "docs/coding-rules.md").is_some());
        std::fs::remove_file(&companion).unwrap();
        std::os::unix::fs::symlink(external.path().join("c.md"), &companion).unwrap();
        assert_eq!(unfilled_companion(tmp.path(), "docs/coding-rules.md"), None);
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_linked_tech_debt_folder_contributes_no_sheet_to_the_step8_surface() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(
            docs.join("inconsistencies-tech-debt.md"),
            "| TD-20260603-linked-sheet | x |\n",
        )
        .unwrap();
        let external = tempfile::TempDir::new().unwrap();
        std::fs::write(
            external.path().join("TD-20260603-linked-sheet.md"),
            "OUTSIDE SHEET",
        )
        .unwrap();
        // Control: the same sheet in a real folder is part of the surface.
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        std::fs::copy(
            external.path().join("TD-20260603-linked-sheet.md"),
            docs.join("tech-debt/TD-20260603-linked-sheet.md"),
        )
        .unwrap();
        assert_eq!(step8_surface(tmp.path(), false).1.len(), 1);
        std::fs::remove_dir_all(docs.join("tech-debt")).unwrap();
        std::os::unix::fs::symlink(external.path(), docs.join("tech-debt")).unwrap();
        let (_, sheets) = step8_surface(tmp.path(), false);
        assert!(sheets.is_empty(), "{sheets:?}");
    }

    /// KT-1595 — no race needed: a link already at the target name is not
    /// read through nor rewritten.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_link_at_the_target_name_is_not_filled_through() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let external = tempfile::TempDir::new().unwrap();
        std::fs::write(external.path().join("a.md"), "outside {{DATE}}").unwrap();
        std::os::unix::fs::symlink(external.path().join("a.md"), docs.join("a.md")).unwrap();
        fill_step_owned_placeholders(tmp.path(), "docs/a.md", "2026-10-03");
        assert_eq!(
            std::fs::read_to_string(external.path().join("a.md")).unwrap(),
            "outside {{DATE}}"
        );
    }

    #[test]
    #[serial(kronn_templates_env)]
    fn a_written_doc_with_a_forgotten_field_is_named_not_called_a_template() {
        let target = "docs/AGENTS.md";
        let (_tmp, project) = fixture(target, 0, 0);
        let template = format!("# Doc\n{{{{ONE}}}}\n{{{{TWO}}}}\n{}", "padding ".repeat(40));
        let templates = crate::core::child_env::var_os("KRONN_TEMPLATES_DIR").unwrap();
        std::fs::write(std::path::Path::new(&templates).join(target), &template).unwrap();

        std::fs::write(project.join(target), template.replace("{{ONE}}", "written")).unwrap();
        let (success, warning) = validate_step_output(true, &project, target);
        assert!(!success);
        let reason = warning.unwrap().reason;
        assert!(
            reason.contains("{{TWO}}") && !reason.contains("still the template"),
            "{reason}"
        );

        // The untouched template keeps its own diagnosis.
        std::fs::write(project.join(target), &template).unwrap();
        let (_, warning) = validate_step_output(true, &project, target);
        assert!(warning.unwrap().reason.contains("still the template"));
    }

    #[test]
    fn count_raw_placeholders_recognizes_uppercase_snake_tokens() {
        // Pin the placeholder shape so a refactor doesn't widen / narrow
        // the regex unintentionally. Examples below cover (a) the
        // canonical `{{DECISION_1}}`, (b) spaced variants, (c) Twig
        // syntax that must NOT match.
        assert_eq!(count_raw_placeholders("| {{DECISION_1}} |"), 1);
        assert_eq!(count_raw_placeholders("{{ DECISION_1 }} and {{REASON}}"), 2);
        assert_eq!(count_raw_placeholders("nothing here"), 0);
        // Twig: don't false-positive — the inner expression has lowercase + parens.
        assert_eq!(count_raw_placeholders("{{ asset('app.css') }}"), 0);
        assert_eq!(count_raw_placeholders("{{ cspNonce }}"), 0);
        // Mixed body
        let body = "| {{ID}} | {{ asset('x') }} | {{SEVERITY}} |";
        assert_eq!(count_raw_placeholders(body), 2);
    }

    #[test]
    fn count_raw_placeholders_ignores_code_spans_and_fences() {
        // Benchmark run 1 (2026-07-21) false positive: the TD index
        // DOCUMENTED `{{DO_NOT_1}}`/`{{DO_NOT_2}}` in inline code while
        // describing a redirector stub — a 43-TD file read as "still the
        // template" and failed step 8. Documenting a placeholder in code
        // is content, not an unfilled slot.
        assert_eq!(
            count_raw_placeholders("mentions `{{DO_NOT_1}}` in prose"),
            0
        );
        assert_eq!(
            count_raw_placeholders("it carries `{{DO_NOT_1}}`/`{{DO_NOT_2}}` placeholders"),
            0
        );
        assert_eq!(
            count_raw_placeholders("```\n| {{ID}} |\n```\nafter the fence"),
            0
        );
        // CommonMark double-backtick spans strip too (a naive char toggle
        // would leave the inner token counted).
        assert_eq!(count_raw_placeholders("``{{ID}}``"), 0);
        // An UNCLOSED fence (truncated markdown) must never hide a real
        // slot sitting after it — fail-closed, like the stray backtick.
        assert_eq!(
            count_raw_placeholders("```text\nexemple tronqué\n| {{ID}} |"),
            1
        );
        // The OPENING line of an unclosed fence must not swallow a slot
        // sitting on it either.
        assert_eq!(count_raw_placeholders("```text {{ID}}\ntruncated"), 1);
        // A ```suffix line is NOT a valid closer: no closer before EOF ⇒
        // everything restored ⇒ the slot stays visible.
        assert_eq!(
            count_raw_placeholders("```text\n| {{ID}} |\n```still-code"),
            1
        );
        // A backtick inside the info string is NOT a valid opener — the
        // slot after it stays visible.
        assert_eq!(count_raw_placeholders("```lang`oops\n| {{ID}} |\n```"), 1);
        // A REAL unfilled slot outside code still counts — including next
        // to documented ones.
        assert_eq!(count_raw_placeholders("| {{ID}} |"), 1);
        assert_eq!(
            count_raw_placeholders("mentions `{{DOC}}` but leaves | {{ID}} | unfilled"),
            1
        );
        // An UNCLOSED backtick run keeps its text: a stray backtick (typo)
        // must never hide a real unfilled slot behind it.
        assert_eq!(count_raw_placeholders("stray ` then | {{ID}} |"), 1);
        assert_eq!(count_raw_placeholders("| {{ID}} | then stray `"), 1);
    }

    #[test]
    fn normalized_hash_ignores_cosmetic_touches_only() {
        // Matrix v2 — a cosmetic touch (CRLF, trailing ws) must not read as
        // a rewrite; a real change must. Isolated from source checksums.
        let a = normalized_content_hash("line one\nline two\n");
        let crlf = normalized_content_hash("line one\r\nline two\r\n");
        let trailing = normalized_content_hash("line one   \nline two\t\n");
        let real = normalized_content_hash("line one\nline TWO\n");
        assert_eq!(a, crlf, "CRLF vs LF is cosmetic");
        assert_eq!(a, trailing, "trailing whitespace is cosmetic");
        assert_ne!(a, real, "a content change must move the hash");
    }

    #[test]
    fn target_snapshot_is_explicit_missing_or_present() {
        let tmp = tempfile::TempDir::new().unwrap();
        assert_eq!(
            target_snapshot(tmp.path(), "docs/nope.md").unwrap(),
            TargetSnapshot::Missing
        );
        std::fs::create_dir_all(tmp.path().join("docs")).unwrap();
        std::fs::write(tmp.path().join("docs/a.md"), "content").unwrap();
        let s1 = target_snapshot(tmp.path(), "docs/a.md").unwrap();
        assert!(matches!(s1, TargetSnapshot::Present(_)));
        // Missing -> Present is a change, never equality with Missing.
        assert_ne!(s1, TargetSnapshot::Missing);
        // A DIRECTORY at the target path is unreadable — Err, never Missing.
        std::fs::create_dir_all(tmp.path().join("docs/dir.md")).unwrap();
        assert!(target_snapshot(tmp.path(), "docs/dir.md").is_err());
    }

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn missing_template_only_flags_empty_dest() {
        // No template on disk (sub-audit case): we can only flag a
        // total miss; we can't size-check.
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(project.join("docs")).unwrap();
        std::fs::write(project.join("docs/inconsistencies-security.md"), "").unwrap();
        // Force resolver away from real templates dir.
        let _templates = TemplatesDirGuard::capture();
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", tmp.path().join("nope"));
        let (success, warn) =
            validate_step_output(true, &project, "docs/inconsistencies-security.md");
        assert!(!success);
        let w = warn.unwrap();
        assert!(!w.repaired, "no template to repair from");
        assert!(w.reason.contains("missing or empty"));
    }

    #[test]
    #[serial]
    #[serial(kronn_templates_env)]
    fn short_output_is_never_overwritten() {
        // Codex r7 P0 — the repair used to copy the template OVER a
        // truncated agent output, destroying the only copy of the partial
        // work. It must sidecar the partial first.
        let tmp = tempfile::TempDir::new().unwrap();
        let templates = tmp.path().join("templates/docs");
        std::fs::create_dir_all(&templates).unwrap();
        std::fs::write(
            templates.join("inconsistencies-security.md"),
            "x".repeat(1000), // big template → 1% ratio below threshold
        )
        .unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(project.join("docs")).unwrap();
        let dest = project.join("docs/inconsistencies-security.md");
        std::fs::write(&dest, "partial agent output").unwrap();
        let _templates = TemplatesDirGuard::capture();
        crate::core::child_env::set_var("KRONN_TEMPLATES_DIR", tmp.path().join("templates"));
        let (success, warn) =
            validate_step_output(true, &project, "docs/inconsistencies-security.md");
        assert!(!success);
        assert!(!warn.unwrap().repaired, "no in-place repair, ever");
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "partial agent output",
            "the file must stay byte-intact at its own path"
        );
        assert!(
            !project
                .join("docs/inconsistencies-security.partial.bak")
                .exists(),
            "no sidecar noise either"
        );
    }

    #[test]
    fn failed_audit_preserves_quota_without_echoing_provider_output() {
        let trace = vec!["private: HTTP 429 Too Many Requests, retry-after: 180".into()];
        let warning = with_http_diagnostics(false, None, &trace, None).unwrap();
        assert!(warning.reason.contains("rate limit exceeded"));
        assert!(warning.reason.contains("reset at"));
        assert!(!warning.reason.contains("private"));
        assert!(with_http_diagnostics(true, None, &trace, None).is_none());
    }

    #[test]
    fn failed_audit_names_the_model_it_asked_for_and_nothing_of_the_line() {
        let asked = Some("vendor-9.1-big");
        for line in [
            "ACP prompt failed: private: The 'vendor-9.1-big' model is not supported with this account.",
            "private: Codex refused model `vendor-9.1-big`: it requires a newer version of the CLI",
            "error: private: model \"vendor-9.1-big\" not found",
            "private: the model `vendor-9.1-big` does not exist",
        ] {
            let warning = with_http_diagnostics(false, None, &[line.into()], asked).unwrap();
            assert!(warning.reason.contains("`vendor-9.1-big`"), "{line}");
            assert!(!warning.reason.contains("private"), "{line}");
            assert!(with_http_diagnostics(true, None, &[line.into()], asked).is_none());
        }
        // Kronn did not choose the model: it is not guessed from the line.
        let line = "The 'private-name' model is not supported";
        let warning = with_http_diagnostics(false, None, &[line.into()], None).unwrap();
        assert!(!warning.reason.contains("private-name") && !warning.reason.contains('`'));
        for line in [
            "file 'private.txt' model configuration not found",
            "the file 'notes.md' was not found by the model",
            "{\"model\":\"vendor-9\",\"error\":\"not found\"}",
            "The 'vendor-9.1-big' model answered",
        ] {
            assert!(
                with_http_diagnostics(false, None, &[line.into()], asked).is_none(),
                "{line}"
            );
        }
    }

    #[test]
    fn failed_artifact_retains_http_budget_cause_but_recovered_search_does_not_fail() {
        let trace = vec![format!(
            "{}{}",
            crate::agents::runner::CEILING_TRACE_PREFIX,
            serde_json::json!({"version":1,"tools":[{"tool":"write_file","limit":64,
                "refused":1,"refused_calls":["sensitive output must not be copied"]}]})
        )];
        let warning = with_http_diagnostics(
            false,
            Some(StepValidationWarning {
                reason: "docs/index.md is missing or empty".into(),
                repaired: false,
            }),
            &trace,
            None,
        )
        .unwrap();
        assert!(warning.reason.contains("docs/index.md is missing"));
        assert!(warning.reason.contains("write_file: 64 calls"));
        assert!(warning.reason.contains("resume this step"));
        assert!(!warning.reason.contains("sensitive output"));
        assert!(with_http_diagnostics(true, None, &trace, None).is_none());
        assert!(with_http_diagnostics(false, None, &[], None).is_none());
    }

    /// KT-1388 — docroms D04: the SSH host-key signals dismissed as a false
    /// alarm, the `ssh-keyscan` fallback unread.
    fn ssh_signal() -> Vec<DetectedSignal> {
        vec![mk_signal(
            "ci-ssh-hostkey",
            ".github/workflows/deploy.yml:186",
            "SSH StrictHostKeyChecking=no",
        )]
    }

    const FALSE_ALARM_ROW: &str = "| SSH `StrictHostKeyChecking=no` at deploy.yml:186 | FALSE ALARM | Line 186 is a comment. Actual SSH commands correctly use `StrictHostKeyChecking=yes`. |\n";

    fn index_only(row: &str) -> tempfile::TempDir {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        std::fs::write(docs.join("inconsistencies-tech-debt.md"), row).unwrap();
        tmp
    }

    #[test]
    fn a_signal_dismissed_as_a_false_alarm_without_the_code_is_sent_back() {
        let tmp = index_only(FALSE_ALARM_ROW);
        let gap = detector_disposition_gap(tmp.path(), &ssh_signal())
            .expect("a dismissal with no code is not a disposition");
        assert_eq!(gap.count, 1);
        assert!(
            gap.warning.reason.contains("without citing the code"),
            "{}",
            gap.warning.reason
        );
        assert!(gap
            .warning
            .reason
            .contains(super::super::step_guard::DETECTOR_FRAGMENT));
        assert!(
            gap.feedback.contains("keep the item open"),
            "{}",
            gap.feedback
        );
        assert!(gap.feedback.contains("`.github/workflows/deploy.yml:186`"));
        assert!(
            super::super::step_guard::AcceptBlocker::of_reason(&gap.warning.reason).is_some(),
            "the accept flow reads it as an undisposed signal"
        );
    }

    #[test]
    fn the_code_cited_in_the_same_row_disposes_of_the_signal() {
        let row = FALSE_ALARM_ROW.replace(
            " |\n",
            " [src: file: .github/workflows/deploy.yml:197-206] |\n",
        );
        let tmp = index_only(&row);
        assert!(detector_disposition_gap(tmp.path(), &ssh_signal()).is_none());
        // A documentation page is not the code.
        let docs_only = FALSE_ALARM_ROW.replace(
            " |\n",
            " [src: file: docs/inconsistencies-security.md:61] |\n",
        );
        let tmp = index_only(&docs_only);
        assert!(detector_disposition_gap(tmp.path(), &ssh_signal()).is_some());
    }

    #[test]
    fn a_line_that_still_names_the_signal_as_a_finding_keeps_it_disposed() {
        let tmp = index_only(&format!(
            "{FALSE_ALARM_ROW}- deploy.yml:186 still disables host-key checks on the fallback path\n"
        ));
        assert!(detector_disposition_gap(tmp.path(), &ssh_signal()).is_none());
    }

    #[test]
    fn a_sheet_that_closes_the_signal_needs_the_code_somewhere_in_the_sheet() {
        let tmp = tempfile::TempDir::new().unwrap();
        let docs = tmp.path().join("docs");
        std::fs::create_dir_all(docs.join("tech-debt")).unwrap();
        std::fs::write(
            docs.join("inconsistencies-tech-debt.md"),
            "| TD-20260719-ssh-stricthostkey-disabled | SSH | CI | High |\n",
        )
        .unwrap();
        let sheet = docs.join("tech-debt/TD-20260719-ssh-stricthostkey-disabled.md");
        let body = "---\nmetadata:\n  audit_history:\n    - date: 2026-10-19\n      status: Accepted decision\n      reviewer: Full audit\n      note: RESOLVED — issue fully mitigated, ssh-keyscan on first contact.\n---\n\n# TD-20260719-ssh-stricthostkey-disabled\n\n- **Status**: Accepted decision (RESOLVED)\n\nHost-key logic: .github/workflows/deploy.yml:186\n";
        std::fs::write(&sheet, body).unwrap();
        let gap = detector_disposition_gap(tmp.path(), &ssh_signal())
            .expect("closed on a word, not on the code");
        assert_eq!(gap.count, 1);
        std::fs::write(
            &sheet,
            format!("{body}\nFallback read: [src: file: .github/workflows/deploy.yml:197-201]\n"),
        )
        .unwrap();
        assert!(detector_disposition_gap(tmp.path(), &ssh_signal()).is_none());
    }

    #[test]
    fn an_unproven_dismissal_after_every_attempt_is_listed_for_triage() {
        let tmp = index_only(FALSE_ALARM_ROW);
        assert_eq!(
            settle_unaddressed_signals(tmp.path(), &ssh_signal()),
            Some(1)
        );
        let written =
            std::fs::read_to_string(tmp.path().join("docs/inconsistencies-tech-debt.md")).unwrap();
        assert!(
            written.contains("## Unaddressed detector signals"),
            "{written}"
        );
        assert!(
            written.contains(".github/workflows/deploy.yml:186"),
            "{written}"
        );
        // Rebuilt, never stacked.
        assert_eq!(
            settle_unaddressed_signals(tmp.path(), &ssh_signal()),
            Some(1)
        );
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("docs/inconsistencies-tech-debt.md")).unwrap(),
            written
        );
    }

    // KT-2473 — a page the step deleted or emptied is not a filled page.
    #[test]
    fn a_missing_or_empty_template_page_is_not_filled() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("docs")).unwrap();
        let page = vec!["docs/environments.md".to_string()];
        let write = |body: &str| std::fs::write(tmp.path().join(&page[0]), body).unwrap();
        assert!(
            unfilled_template_pages(tmp.path(), &page).is_some(),
            "missing"
        );
        for body in [
            "",
            " \n\n",
            "| {{ENV_1}} |\n",
            "<!-- TODO: which hosts? -->\n",
        ] {
            write(body);
            let reason = unfilled_template_pages(tmp.path(), &page).expect(body);
            assert!(reason.contains("docs/environments.md"), "{reason}");
        }
        write("| prod | Not formalized — ask before assuming. |\n");
        assert_eq!(unfilled_template_pages(tmp.path(), &page), None);
    }
}
