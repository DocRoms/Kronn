//! Deterministic audit detectors (chantier 1, 2026-06-03).
//!
//! The dimension-coverage matrix (Step 8 § B) is the UNIVERSAL socle —
//! it forces the agent to *account* for every dimension, but it is a
//! declaration, not proof the scan happened. These detectors are the
//! ground-truth ANCHOR: cheap, mechanical, stack-specific scans of the
//! project SOURCE that surface signals an LLM single-pass commonly
//! misses (the DOCROMS_WEB audit missed all four below: 0-test gap,
//! `target="_blank"` without `rel=noopener`, CSP `unsafe-*`, missing
//! README/SECURITY).
//!
//! Contract:
//!   - Detectors NEVER auto-emit a TD. They produce `DetectedSignal`s
//!     injected into the Step 8 prompt. The agent decides whether each
//!     becomes a TD, is folded into a baseline note, or is justified
//!     away (with a verifiable reason in the coverage matrix).
//!   - This is COMPLEMENTARY to `core::anti_halluc`, which lints the
//!     audit OUTPUT for fabricated citations. Detectors scan the INPUT
//!     (the project), anti_halluc scans the output. Different surfaces.
//!   - Phase 1 ships web/PHP/JS-leaning detectors + generic packs.
//!     Adding a detector = one function + one line in [`run_detectors`].
//!     Coverage is intentionally honest: [`render_signals_block`] states
//!     which detectors ran so a silent gap never reads as "all clear".

use std::path::Path;
use walkdir::WalkDir;

/// Heavy dirs skipped by every detector walk. Mirrors
/// `scanner::scan_kronn_markers` so the two scans agree on scope.
static SKIP_DIRS: &[&str] = &[
    "node_modules",
    "vendor",
    "target",
    ".git",
    "dist",
    "build",
    ".next",
    ".kronn",
    ".kronn-worktrees",
    ".venv",
    "__pycache__",
    "docs", // never scan Kronn's own output as if it were source
];

/// Severity of a detected signal. Ordered Critical > High > Medium > Low
/// for stable sorting in the injected block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    // Order matters: derive(Ord) ranks by declaration order, so declare
    // most-severe LAST and reverse-sort, OR declare most-severe FIRST.
    // We declare most-severe first and sort ascending → Critical leads.
    Critical,
    High,
    Medium,
    Low,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Critical => "Critical",
            Severity::High => "High",
            Severity::Medium => "Medium",
            Severity::Low => "Low",
        }
    }
}

/// One mechanical signal surfaced to Step 8. `evidence` is a concrete,
/// human-verifiable anchor (`file`, `file:line`, or a count) so the agent can
/// confirm it instead of trusting the detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedSignal {
    /// Stable kebab id (`zero-tests`, `blank-noopener`, …).
    pub detector_id: &'static str,
    /// Which of the 10 coverage dimensions this maps to.
    pub dimension: &'static str,
    pub severity: Severity,
    pub title: String,
    /// `path`, `path:line`, or a count summary — always verifiable.
    pub evidence: String,
}

/// Source-file extensions counted by the test-gap detector.
static SOURCE_EXTS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "php", "py", "go", "java", "kt", "rb", "cs", "c",
    "h", "cpp", "hpp", "cc", "swift", "scala",
];

/// Markup extensions scanned for `_blank` / CSP signals.
pub static MARKUP_EXTS: &[&str] = &[
    "html", "htm", "twig", "vue", "svelte", "jsx", "tsx", "php", "erb", "blade",
];

/// Per-detector cap on emitted signals so a pathological repo can't
/// flood the Step 8 prompt. When a detector truncates, it appends a
/// final summary signal so the omission is never silent.
pub const MAX_PER_DETECTOR: usize = 15;

/// Run every Phase-1 detector against `project_path` and return the
/// flattened, severity-sorted signal list.
pub fn run_detectors(project_path: &Path) -> Vec<DetectedSignal> {
    scan_project(project_path).signals
}

/// Step 8 inputs: the detector signals and the ecosystems whose
/// stack-specific checklist applies.
pub struct ProjectScan {
    pub signals: Vec<DetectedSignal>,
    pub ecosystems: Vec<crate::core::audit_ecosystems::Ecosystem>,
}

pub fn scan_project(project_path: &Path) -> ProjectScan {
    scan_project_with_rules(project_path, &[])
}

/// [`scan_project`] plus the briefing's bans that carry a pattern (KT-1193).
pub fn scan_project_with_rules(
    project_path: &Path,
    rules: &[crate::models::ProjectRule],
) -> ProjectScan {
    let inventory = crate::core::audit_baseline::Inventory::collect(project_path);
    let listing = tracked_listing(project_path);
    let mut out = Vec::new();
    out.extend(detect_zero_tests(project_path));
    out.extend(detect_blank_without_noopener(project_path));
    out.extend(detect_csp_unsafe(project_path));
    out.extend(detect_missing_community_files(project_path));
    out.extend(match &listing {
        Ok(listing) => {
            tracked_artifacts_from_listing(listing, yarn_zero_install_is_documented(project_path))
        }
        Err(reason) => vec![tracked_artifact_scan_unavailable(reason.clone())],
    });
    if let Ok(listing) = &listing {
        out.extend(crate::core::audit_baseline::detect_tracked_dotenv(listing));
    }
    out.extend(crate::core::audit_baseline::run_baseline(
        project_path,
        &inventory,
    ));
    out.extend(crate::core::project_rules::detect_ban_violations(
        project_path,
        rules,
    ));
    // Stable order: severity first, then detector id, then evidence.
    out.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| a.detector_id.cmp(b.detector_id))
            .then_with(|| a.evidence.cmp(&b.evidence))
    });
    ProjectScan {
        signals: out,
        ecosystems: crate::core::audit_ecosystems::detect_ecosystems(project_path, &inventory),
    }
}

/// The list of detector ids that `run_detectors` runs, for the honest
/// "what was scanned" footer in [`render_signals_block`].
pub const DETECTOR_IDS: &[&str] = &[
    "zero-tests",
    "blank-noopener",
    "csp-unsafe",
    "missing-community-files",
    "tracked-repo-artifacts",
    "tracked-dotenv",
    "dockerfile-root-user",
    "dockerfile-no-healthcheck",
    "dockerfile-apt-hygiene",
    "dockerfile-unpinned-base",
    "dockerfile-add-remote",
    "dockerfile-secret-arg",
    "compose-unpinned-image",
    "ci-ssh-hostkey-off",
    "ci-pull-request-target",
    "ci-action-moving-ref",
    "img-missing-alt",
    "inline-block-oversize",
    "oss-community-standards",
];

// ─── Detector 1: test gap ────────────────────────────────────────────────

/// `test_count == 0 && source_count > MIN`. A non-trivial codebase with
/// zero discoverable test files. Signal, not verdict — the project may
/// keep tests in a sibling repo (the agent reconciles against the
/// briefing).
fn detect_zero_tests(root: &Path) -> Vec<DetectedSignal> {
    const MIN_SOURCES: usize = 5;
    let mut source_count = 0usize;
    let mut test_count = 0usize;
    for entry in walk_skipping_generated(root) {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !SOURCE_EXTS.contains(&ext) {
            continue;
        }
        if is_test_path(path) {
            test_count += 1;
        } else {
            source_count += 1;
        }
    }
    if source_count >= MIN_SOURCES && test_count == 0 {
        vec![DetectedSignal {
            detector_id: "zero-tests",
            dimension: "Maintainability",
            severity: Severity::Medium,
            title: "No test files discovered for a non-trivial source tree".into(),
            evidence: format!(
                "{source_count} source files, 0 test files (no `*_test.*` / `*.test.*` / `*.spec.*` / `test_*.py` / `tests/` dir)"
            ),
        }]
    } else {
        Vec::new()
    }
}

/// Heuristic: is this path a test file? Covers the common per-language
/// conventions without language-specific config.
pub(crate) fn is_test_path(path: &Path) -> bool {
    // Directory-based conventions: match any path COMPONENT (so a
    // top-level `tests/` with no leading slash is caught too).
    static TEST_DIRS: &[&str] = &["tests", "test", "__tests__", "spec", "specs", "testing"];
    let in_test_dir = path
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .any(|seg| TEST_DIRS.contains(&seg.to_lowercase().as_str()));
    if in_test_dir {
        return true;
    }
    let Some(orig) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    // CamelCase convention (Java/C#/Kotlin): `UserServiceTest.java`,
    // `FooSpec.scala`. Checked on the ORIGINAL case so we don't match
    // "contest"/"latest"/"greatest" (which only end in lowercase "test").
    let orig_stem = orig.rsplit_once('.').map(|(s, _)| s).unwrap_or(orig);
    if orig_stem.ends_with("Test") || orig_stem.ends_with("Tests") || orig_stem.ends_with("Spec") {
        return true;
    }
    // snake / dotted conventions (lowercase-safe).
    let name = orig.to_lowercase();
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&name);
    stem.ends_with("_test")
        || stem.ends_with("_tests")
        || stem.ends_with(".test")
        || stem.ends_with(".spec")
        || name.starts_with("test_")
        || name.starts_with("test.")
}

// ─── Detector 2: target="_blank" without rel=noopener ────────────────────

/// `target="_blank"` on a tag lacking `rel=...noopener|noreferrer`.
/// Reverse-tabnabbing surface. Low severity (modern browsers imply
/// noopener for `_blank`) but a commonly-missed hygiene signal.
fn detect_blank_without_noopener(root: &Path) -> Vec<DetectedSignal> {
    let mut out = Vec::new();
    let mut truncated = 0usize;
    for entry in walk_skipping_generated(root) {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !MARKUP_EXTS.contains(&ext) {
            continue;
        }
        // Skip test fixtures/snapshots: `<a target="_blank">` in a test
        // HTML is not a prod surface and would inject false positives
        // (Codex review 2026-06-03).
        if is_test_path(path) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };
        if !content.contains("_blank") {
            continue;
        }
        for (idx, line) in content.lines().enumerate() {
            if !line_has_blank_without_noopener(line) {
                continue;
            }
            if out.len() >= MAX_PER_DETECTOR {
                truncated += 1;
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(path);
            out.push(DetectedSignal {
                detector_id: "blank-noopener",
                dimension: "Security",
                severity: Severity::Low,
                title: "`target=\"_blank\"` without `rel=\"noopener\"`".into(),
                evidence: line_evidence(rel, idx + 1),
            });
        }
    }
    if truncated > 0 {
        out.push(DetectedSignal {
            detector_id: "blank-noopener",
            dimension: "Security",
            severity: Severity::Low,
            title: "more `_blank` occurrences not shown (cap reached)".into(),
            evidence: format!("+{truncated} additional `target=\"_blank\"` hits beyond the first {MAX_PER_DETECTOR}"),
        });
    }
    out
}

/// True if the line opens/contains a `target="_blank"` (single or double
/// quotes) and does NOT carry a `rel=` with `noopener`/`noreferrer`.
/// Line-scoped: misses tags split across lines (rare); documented limit.
fn line_has_blank_without_noopener(line: &str) -> bool {
    let l = line.to_lowercase();
    let has_blank = l.contains("target=\"_blank\"")
        || l.contains("target='_blank'")
        || l.contains("target=_blank");
    if !has_blank {
        return false;
    }
    // Look for a rel attribute carrying a safe token on the same line.
    if let Some(rel_pos) = l.find("rel=") {
        let after = &l[rel_pos..];
        // Grab the attribute value up to the next quote-close (cheap).
        if after.contains("noopener") || after.contains("noreferrer") {
            return false;
        }
    }
    true
}

// ─── Detector 3: CSP unsafe-inline / unsafe-eval ─────────────────────────

/// Content-Security-Policy directives weakened with `unsafe-inline` or
/// `unsafe-eval`. Scans all text source (the CSP can live in a header
/// subscriber, middleware, nginx conf, meta tag, …).
fn detect_csp_unsafe(root: &Path) -> Vec<DetectedSignal> {
    static CSP_EXTS: &[&str] = &[
        "php", "rs", "ts", "js", "py", "go", "rb", "java", "conf", "html", "htm", "twig", "yml",
        "yaml", "json", "ini", "nginx",
    ];
    let mut out = Vec::new();
    let mut truncated = 0usize;
    for entry in walk(root) {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !CSP_EXTS.contains(&ext) {
            continue;
        }
        // Skip test fixtures: CSP sample strings in tests are not the prod
        // policy (Codex review 2026-06-03).
        if is_test_path(path) {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };
        if !content.contains("unsafe-inline") && !content.contains("unsafe-eval") {
            continue;
        }
        for (idx, line) in content.lines().enumerate() {
            let tok = if line.contains("unsafe-inline") {
                "unsafe-inline"
            } else if line.contains("unsafe-eval") {
                "unsafe-eval"
            } else {
                continue;
            };
            if out.len() >= MAX_PER_DETECTOR {
                truncated += 1;
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(path);
            out.push(DetectedSignal {
                detector_id: "csp-unsafe",
                dimension: "Security",
                severity: Severity::Medium,
                title: format!("CSP weakened with `{tok}`"),
                evidence: line_evidence(rel, idx + 1),
            });
        }
    }
    if truncated > 0 {
        out.push(DetectedSignal {
            detector_id: "csp-unsafe",
            dimension: "Security",
            severity: Severity::Medium,
            title: "more CSP `unsafe-*` occurrences not shown (cap reached)".into(),
            evidence: format!("+{truncated} additional hits beyond the first {MAX_PER_DETECTOR}"),
        });
    }
    out
}

// ─── Detector 4: missing community files ─────────────────────────────────

/// README.md / SECURITY.md absent at the repo root. Low-severity
/// documentation/compliance signal; the agent decides relevance (a
/// private proprietary repo may intentionally omit both).
fn detect_missing_community_files(root: &Path) -> Vec<DetectedSignal> {
    let mut out = Vec::new();
    if !root_has_file(root, "readme.md") {
        out.push(DetectedSignal {
            detector_id: "missing-community-files",
            dimension: "Documentation drift",
            severity: Severity::Low,
            title: "No README.md at repo root".into(),
            evidence: "root listing has no `README.md` (case-insensitive)".into(),
        });
    }
    if !root_has_file(root, "security.md") && !root_has_file(root, ".github/security.md") {
        out.push(DetectedSignal {
            detector_id: "missing-community-files",
            dimension: "Security",
            severity: Severity::Low,
            title: "No SECURITY.md (no vulnerability-disclosure policy)".into(),
            evidence: "neither `SECURITY.md` nor `.github/SECURITY.md` present".into(),
        });
    }
    out
}

/// Case-insensitive check for a file at a root-relative path.
fn root_has_file(root: &Path, rel_lower: &str) -> bool {
    // Split into components and resolve each case-insensitively so
    // `Readme.md` / `.github/Security.md` match.
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = rel_lower.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        let Ok(entries) = std::fs::read_dir(&cur) else {
            return false;
        };
        let want_dir = i < parts.len() - 1;
        let mut matched = None;
        for e in entries.flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.eq_ignore_ascii_case(part) {
                let is_dir = e.path().is_dir();
                if is_dir == want_dir {
                    matched = Some(e.path());
                    break;
                }
            }
        }
        match matched {
            Some(p) => cur = p,
            None => return false,
        }
    }
    true
}

// ─── Detector 5: tracked repository artifacts ───────────────────────────

/// Tracked package-manager caches, runtime databases and ad-hoc review
/// outputs are repository hygiene debt. Only `git ls-files` entries are
/// considered: an untracked local screenshot or cache is a developer-state
/// concern, not a finding against the project.
#[cfg(any(test, feature = "test-support"))]
fn detect_tracked_repo_artifacts(root: &Path) -> Vec<DetectedSignal> {
    match tracked_listing(root) {
        Ok(listing) => {
            tracked_artifacts_from_listing(&listing, yarn_zero_install_is_documented(root))
        }
        Err(reason) => vec![tracked_artifact_scan_unavailable(reason)],
    }
}

/// `git ls-files -z --cached`, shared by the detectors that judge tracked
/// paths. A failure is reported once, by the tracked-artifacts signal.
fn tracked_listing(root: &Path) -> Result<Vec<u8>, String> {
    // KT-1595: no program the repository's configuration names runs.
    crate::core::lane_git::git_output_without_drivers(root, &["ls-files", "-z", "--cached"], &[])
        .ok_or_else(|| {
            "git ls-files failed, did not answer in time, or the worktree was refused".to_string()
        })
}

fn tracked_artifacts_from_listing(listing: &[u8], yarn_zero_install: bool) -> Vec<DetectedSignal> {
    let mut out = Vec::new();
    let mut truncated = 0usize;
    let mut undecodable = 0usize;
    for raw in listing.split(|byte| *byte == 0) {
        let Ok(path) = std::str::from_utf8(raw) else {
            if !raw.is_empty() {
                undecodable += 1;
            }
            continue;
        };
        if path.is_empty() {
            continue;
        }
        let Some(kind) = tracked_artifact_kind(path, yarn_zero_install) else {
            continue;
        };
        if out.len() >= MAX_PER_DETECTOR {
            truncated += 1;
            continue;
        }
        out.push(DetectedSignal {
            detector_id: "tracked-repo-artifacts",
            dimension: "Maintainability",
            severity: Severity::Low,
            title: format!("Tracked {kind} should stay outside source control"),
            // A bare path, never a synthetic line 0: the source verifier accepts
            // it as existence-only evidence, and the documentary gate accepts a
            // bare `[src: file:]` marker only for a binary file; a text file is
            // cited `path:exists` there.
            evidence: path.to_string(),
        });
    }
    if truncated > 0 {
        out.push(DetectedSignal {
            detector_id: "tracked-repo-artifacts",
            dimension: "Maintainability",
            severity: Severity::Low,
            title: "more tracked repository artifacts not shown (cap reached)".into(),
            evidence: format!(
                "+{truncated} additional tracked artifacts beyond the first {MAX_PER_DETECTOR}"
            ),
        });
    }
    if undecodable > 0 {
        out.push(DetectedSignal {
            detector_id: "tracked-repo-artifacts",
            dimension: "Maintainability",
            severity: Severity::Low,
            title: "Tracked paths could not all be classified".into(),
            evidence: format!("{undecodable} non-UTF-8 tracked path(s) skipped"),
        });
    }
    out
}

fn tracked_artifact_scan_unavailable(reason: String) -> DetectedSignal {
    DetectedSignal {
        detector_id: "tracked-repo-artifacts",
        dimension: "Maintainability",
        severity: Severity::Low,
        title: "Tracked repository artifacts could not be evaluated".into(),
        evidence: reason.chars().take(240).collect(),
    }
}

fn yarn_zero_install_is_documented(root: &Path) -> bool {
    let config = std::fs::read_to_string(root.join(".yarnrc.yml")).unwrap_or_default();
    if !config.lines().any(|line| {
        let compact = line.split('#').next().unwrap_or_default().replace(' ', "");
        compact.eq_ignore_ascii_case("enableGlobalCache:false")
    }) {
        return false;
    }

    ["README.md", "README", "CONTRIBUTING.md"]
        .iter()
        .filter_map(|name| std::fs::read_to_string(root.join(name)).ok())
        .map(|text| text.to_ascii_lowercase())
        .any(|text| {
            text.contains("zero-install")
                || text.contains("zero install")
                || text.contains("offline mirror")
        })
}

fn tracked_artifact_kind(path: &str, yarn_zero_install: bool) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    let first = parts.first().copied().unwrap_or_default();
    let file = parts.last().copied().unwrap_or_default();

    let package_cache = lower.starts_with(".pnpm-store/")
        || lower.contains("/.pnpm-store/")
        || lower.starts_with(".npm/")
        || lower.contains("/.npm/")
        || (!yarn_zero_install
            && (lower.starts_with(".yarn/cache/") || lower.contains("/.yarn/cache/")))
        || lower.starts_with(".gradle/caches/")
        || lower.contains("/.gradle/caches/")
        || lower.starts_with(".cargo/registry/")
        || lower.contains("/.cargo/registry/");
    if package_cache {
        return Some("package-manager cache");
    }

    let generated_result = matches!(first, "findings" | "playwright-report" | "test-results")
        && matches!(
            Path::new(file).extension().and_then(|ext| ext.to_str()),
            Some("png" | "jpg" | "jpeg" | "webp" | "zip" | "trace" | "html" | "json")
        );
    if generated_result {
        return Some("generated review/test output");
    }

    if parts.len() == 1 {
        let ad_hoc_note = (file.ends_with(".md") || file.ends_with(".txt"))
            && (file.contains("audit_review")
                || file.contains("audit-review")
                || file.contains("session-notes")
                || file.contains("session_notes")
                || file.starts_with("handoff")
                || file.ends_with("-expanded.md"));
        if ad_hoc_note {
            return Some("ad-hoc audit/session note");
        }
    }

    let runtime_db = file.ends_with(".db")
        || file.ends_with(".sqlite")
        || file.ends_with(".sqlite3")
        || file.ends_with(".db-wal")
        || file.ends_with(".db-shm")
        || file.ends_with(".sqlite-wal")
        || file.ends_with(".sqlite-shm");
    let runtime_sidecar = file.ends_with("-wal") || file.ends_with("-shm");
    let runtime_log_dump =
        file.ends_with(".log") || file.ends_with(".trace") || file.ends_with(".dump");
    let in_runtime_location = parts.len() == 1
        || parts.iter().any(|part| {
            matches!(
                *part,
                "cache" | "caches" | ".cache" | "runtime" | "state" | "tmp" | "temp"
            )
        });
    if (runtime_db || runtime_sidecar) && in_runtime_location {
        return Some("runtime database");
    }
    if runtime_log_dump && in_runtime_location {
        return Some("runtime log/dump");
    }

    None
}

// ─── Disposition gate (chantier 1b) ──────────────────────────────────────

/// The output surface anchor we look for to decide a signal was "disposed"
/// (addressed) by Step 8. For a `file:line` signal it's the file path (line
/// numbers drift; the path is stable); for a count/other signal it's a
/// detector-specific keyword. `None` for synthetic truncation markers
/// (`evidence` starting with `+`) — those are not gated.
fn disposition_anchor(sig: &DetectedSignal) -> Option<String> {
    if sig.evidence.starts_with('+') {
        return None; // "+N more …" truncation summary, not a real anchor
    }
    // `path:line` → file path (strip the trailing `:digits`).
    if let Some((path, line)) = sig.evidence.rsplit_once(':') {
        if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) {
            return Some(path.to_lowercase());
        }
    }
    // Tracked artifacts deliberately use an existence-only bare path because
    // generated/binary files do not have a meaningful source line.
    if sig.detector_id == "tracked-repo-artifacts"
        && sig.title.ends_with("should stay outside source control")
    {
        return Some(sig.evidence.to_lowercase());
    }
    if sig.detector_id == "tracked-dotenv"
        || sig.detector_id == crate::core::project_rules::DETECTOR_ID
    {
        return Some(sig.evidence.to_lowercase());
    }
    // Count / structural signals: fall back to a stable keyword.
    let kw = match sig.detector_id {
        "zero-tests" => "test",
        "missing-community-files" => {
            if sig.title.to_lowercase().contains("readme") {
                "readme"
            } else {
                "security"
            }
        }
        "oss-community-standards" => {
            return crate::core::audit_baseline::oss_anchor(&sig.title)
                .map(str::to_string)
                .or_else(|| Some(sig.title.to_lowercase()));
        }
        _ => return Some(sig.title.to_lowercase()),
    };
    Some(kw.to_string())
}

/// Given the signals injected into Step 8 and the COMBINED Step-8 output
/// (the tech-debt index + every `TD-*.md` detail file), return the signals
/// that show NO sign of having been addressed. Deduped by anchor so three
/// `_blank` hits in one file report once.
///
/// LENIENT BY DESIGN: matching is file-level / keyword-level, so it catches
/// total OMISSIONS (a flagged file never mentioned anywhere) — not
/// mischaracterizations (a file cited but described wrongly; that's a
/// semantic judgement beyond a mechanical gate). Leniency is deliberate: a
/// too-strict gate would false-fail and trap Step 8 in a re-run loop (cf.
/// the 2026-06-03 exact-match incident).
pub fn undisposed_signals<'a>(
    signals: &'a [DetectedSignal],
    combined_output: &str,
) -> Vec<&'a DetectedSignal> {
    let haystack = combined_output.to_lowercase();
    let mut seen_anchors = std::collections::HashSet::new();
    let mut out = Vec::new();
    for sig in signals {
        let Some(raw_anchor) = disposition_anchor(sig) else {
            continue;
        };
        // Repository-controlled paths are escaped before entering the Markdown
        // prompt. Use that exact lossless rendered form as the single canonical
        // disposition key. For ordinary paths it equals the raw path; for a
        // hostile path it avoids cross-form collisions (`a|b` vs literal
        // `a&#124;b`) while letting the agent faithfully copy the detector table.
        let rendered_anchor = escape_markdown_table_cell(&raw_anchor).to_lowercase();
        if !seen_anchors.insert(rendered_anchor.clone()) {
            continue; // already accounted for this file/keyword
        }
        if !haystack.contains(&rendered_anchor) && !names_file_and_line(&haystack, signals, sig) {
            out.push(sig);
        }
    }
    out
}

/// KT-1388 — the signals the output names ONLY to dismiss them (resolved,
/// mitigated, false alarm, not applicable) without citing the code that proves
/// it. docroms' agent closed an SSH host-key signal as a false alarm on a
/// fallback it had not read; naming the file is not reading it. A signal is
/// not listed when one line still names it as a finding, or when a dismissing
/// line carries a `[src: file: path:line]` marker on code: in the same row of
/// the index, or anywhere in the same TD sheet (`sheets` are whole sheets,
/// `index` is judged line by line). Signals the output never names are
/// [`undisposed_signals`]' business.
pub fn unproven_dismissals<'a>(
    signals: &'a [DetectedSignal],
    index: &str,
    sheets: &[String],
) -> Vec<&'a DetectedSignal> {
    use crate::core::resolution_proof::{cites_code, declares_settled, sheet_declares_settled};
    let mut seen_anchors = std::collections::HashSet::new();
    let mut out = Vec::new();
    for sig in signals {
        let Some(raw_anchor) = disposition_anchor(sig) else {
            continue;
        };
        let anchor = escape_markdown_table_cell(&raw_anchor).to_lowercase();
        if !seen_anchors.insert(anchor.clone()) {
            continue;
        }
        let names = |line: &str| {
            let lower = line.to_lowercase();
            lower.contains(&anchor) || names_file_and_line(&lower, signals, sig)
        };
        let (mut mentioned, mut dismissed_only, mut proven) = (false, true, false);
        for line in index.lines().filter(|line| names(line)) {
            mentioned = true;
            if declares_settled(line) {
                proven |= cites_code(line);
            } else {
                dismissed_only = false;
            }
        }
        for sheet in sheets.iter().filter(|sheet| sheet.lines().any(&names)) {
            mentioned = true;
            if sheet_declares_settled(sheet) {
                proven |= cites_code(sheet);
            } else {
                dismissed_only = false;
            }
        }
        if mentioned && dismissed_only && !proven {
            out.push(sig);
        }
    }
    out
}

/// The exact text whose presence in the tech-debt output disposes of the
/// signal (lower-cased by the gate, so any case counts).
pub fn disposition_key(sig: &DetectedSignal) -> Option<String> {
    disposition_anchor(sig).map(|anchor| escape_markdown_table_cell(&anchor))
}

/// KT-1357 — a TD that writes the finding as `poc.html.twig:6` (the file's name
/// and the very line the detector flagged) addresses the signal as surely as the
/// full path does: docroms' agent wrote exactly that three times and was refused.
/// Only for a `path:line` signal, only the file name directly followed by one
/// of the flagged lines of that path, and not as the tail of a longer name.
fn names_file_and_line(haystack: &str, signals: &[DetectedSignal], sig: &DetectedSignal) -> bool {
    let Some(path) = line_signal_path(sig) else {
        return false;
    };
    let Some(name) = path.rsplit('/').next().filter(|name| !name.is_empty()) else {
        return false;
    };
    // A bare name stands for the path only when no other flagged path shares it.
    let shared = signals.iter().any(|other| {
        line_signal_path(other).is_some_and(|other_path| {
            other_path != path && other_path.rsplit('/').next() == Some(name)
        })
    });
    if shared {
        return false;
    }
    signals
        .iter()
        .filter(|other| line_signal_path(other).as_deref() == Some(path.as_str()))
        .filter_map(|other| {
            other
                .evidence
                .rsplit_once(':')
                .map(|(_, line)| line.to_string())
        })
        .any(|line| {
            let needle = format!("{name}:{line}");
            haystack.match_indices(&needle).any(|(at, _)| {
                let before = haystack[..at].chars().next_back();
                let after = haystack[at + needle.len()..].chars().next();
                !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
                    && !after.is_some_and(|c| c.is_ascii_digit())
            })
        })
}

/// The audit document and its coverage checks use slash-separated paths.
fn line_evidence(path: &Path, line: usize) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) {
        format!("{}:{line}", path.replace('\\', "/"))
    } else {
        format!("{path}:{line}")
    }
}

/// The lower-cased path of a `path:line` signal.
fn line_signal_path(sig: &DetectedSignal) -> Option<String> {
    if sig.evidence.starts_with('+') {
        return None;
    }
    let (path, line) = sig.evidence.rsplit_once(':')?;
    (!line.is_empty() && line.bytes().all(|b| b.is_ascii_digit())).then(|| path.to_lowercase())
}

/// KT-1357 — the section Kronn appends when the agent still left signals
/// unaddressed after every attempt: each one with the text that disposes of
/// it, so a human triages it instead of the whole run failing.
pub fn render_unaddressed_section(signals: &[&DetectedSignal]) -> String {
    let mut out = String::from(UNADDRESSED_HEADING);
    out.push_str(
        "\n\nThe audit agent did not address these detector signals after every attempt. \
         Kronn lists them here, unchanged, for a human to triage: emit a TD, fold it into a \
         baseline note, or dismiss it with a reason.\n\n\
         | Severity | Dimension | Signal | Evidence |\n|----------|-----------|--------|----------|\n",
    );
    for sig in signals {
        let key = disposition_key(sig).unwrap_or_default();
        out.push_str(&format!(
            "| {} | {} | {} | `{}` — {} |\n",
            escape_markdown_table_cell(sig.severity.label()),
            escape_markdown_table_cell(sig.dimension),
            escape_markdown_table_cell(&sig.title),
            escape_markdown_table_cell(&sig.evidence),
            key,
        ));
    }
    out
}

/// Heading of the section [`render_unaddressed_section`] writes.
pub const UNADDRESSED_HEADING: &str = "## Unaddressed detector signals";

/// `content` without Kronn's own unaddressed-signals section (up to the next
/// `## ` heading): what the agent wrote, minus the record of its omissions.
pub fn without_unaddressed_section(content: &str) -> String {
    let Some(at) = content.find(UNADDRESSED_HEADING) else {
        return content.to_string();
    };
    let tail = &content[at + UNADDRESSED_HEADING.len()..];
    let end = tail
        .find("\n## ")
        .map_or(content.len(), |n| at + UNADDRESSED_HEADING.len() + n + 1);
    format!("{}{}", &content[..at], &content[end..])
}

// ─── Rendering ───────────────────────────────────────────────────────────

/// Markdown block injected into the Step 8 prompt. Frames the signals
/// as anchors the agent MUST account for (emit a TD, fold into baseline,
/// or justify in the coverage matrix) and names every detector that ran
/// so an empty result reads as "scanned, clean" — never as "skipped".
pub fn render_signals_block(signals: &[DetectedSignal]) -> String {
    let mut out = String::new();
    out.push_str("## Deterministic detector signals (ground-truth anchors)\n\n");
    out.push_str(
        "Kronn ran cheap mechanical detectors over the project source BEFORE this step. \
Each signal below is a verifiable anchor (`file` / `file:line` / count). **For every signal you MUST do ONE of:** \
(a) emit/refresh a TD, (b) fold it into a baseline-checklist note, or (c) justify dismissal in the \
`## Dimension coverage` matrix with a verifiable reason. A signal silently ignored = **incomplete audit**. \
These detectors do NOT replace your own scan — they only anchor the dimensions they cover.\n\n",
    );

    if signals.is_empty() {
        out.push_str("**No signals fired.** All Phase-1 detectors ran and found nothing.\n\n");
    } else {
        out.push_str("| Severity | Dimension | Signal | Evidence |\n");
        out.push_str("|----------|-----------|--------|----------|\n");
        for s in signals {
            out.push_str(&format!(
                "| {} | {} | {} | `{}` |\n",
                escape_markdown_table_cell(s.severity.label()),
                escape_markdown_table_cell(s.dimension),
                escape_markdown_table_cell(&s.title),
                escape_markdown_table_cell(&s.evidence)
            ));
        }
        out.push('\n');
    }

    out.push_str(&format!(
        "_Detectors run this audit: {}. A dimension not anchored by any detector still requires your manual scan + a matrix row._\n",
        DETECTOR_IDS.join(", ")
    ));
    out
}

fn escape_markdown_table_cell(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            // Escape ampersands and backslashes too, otherwise a literal
            // `&#124;` or `\n` path collides with rendered `|` or newline.
            '&' => escaped.push_str("&#38;"),
            '\\' => escaped.push_str("&#92;"),
            '|' => escaped.push_str("&#124;"),
            '`' => escaped.push_str("&#96;"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if ch.is_control() => escaped.push_str(&format!("\\u{{{:04X}}}", ch as u32)),
            ch => escaped.push(ch),
        }
    }
    escaped
}

// ─── Internals ───────────────────────────────────────────────────────────

/// Shared bounded, skip-aware walk. Files only; depth-capped; heavy dirs
/// pruned. Matches `scanner::scan_kronn_markers` conventions.
///
/// It visits generated and vendored files too: every security-dimension
/// detector, the Docker/CI inventory and a team's own bans must see them, and
/// a `.gitattributes` line must never be able to hide one. Hygiene detectors
/// use [`walk_skipping_generated`].
pub fn walk(root: &Path) -> impl Iterator<Item = walkdir::DirEntry> {
    walk_with(root, false)
}

/// [`walk`] without generated, vendored and framework-scaffolding files, for
/// the hygiene detectors only: a signal there would force a TD nobody can fix
/// in this repository (KT-1323).
pub(crate) fn walk_skipping_generated(root: &Path) -> impl Iterator<Item = walkdir::DirEntry> {
    walk_with(root, true)
}

fn walk_with(root: &Path, skip_generated: bool) -> impl Iterator<Item = walkdir::DirEntry> {
    // The project's own AI doc folder is Kronn output wherever it lives (KT-1192).
    let own_docs = crate::core::docs_location::DocsRoot::for_project(root)
        .ok()
        .map(|docs_root| docs_root.dir(root));
    let generated = if skip_generated {
        crate::core::generated_paths::GeneratedPaths::load(root)
    } else {
        crate::core::generated_paths::GeneratedPaths::none()
    };
    let base = root.to_path_buf();
    WalkDir::new(root)
        .max_depth(8)
        .into_iter()
        .filter_entry(move |e| {
            own_docs.as_deref() != Some(e.path())
                && e.file_name()
                    .to_str()
                    .map(|name| !SKIP_DIRS.contains(&name))
                    .unwrap_or(true)
                && e.path()
                    .strip_prefix(&base)
                    .ok()
                    .and_then(|rel| rel.to_str())
                    .is_none_or(|rel| {
                        !generated.is_generated(&rel.replace('\\', "/"), e.file_type().is_dir())
                    })
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use std::fs;

    /// KT-1595 round 12: the tracked listing never runs the file-system
    /// monitor the repository's configuration names.
    #[cfg(unix)] // runs a `#!/bin/sh` fixture as a program
    #[test]
    fn the_tracked_listing_runs_no_program_the_repository_names() {
        use crate::core::cmd::hostile_git::{git, marker_program, repo};
        let dir = repo();
        let (program, marker) = marker_program(dir.path());
        git(dir.path(), &["config", "core.fsmonitor", &program]);
        assert_eq!(tracked_listing(dir.path()).unwrap(), b"a.txt\0");
        assert!(!marker.exists(), "the fsmonitor hook ran");
    }

    fn proj() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }
    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, body).unwrap();
    }

    // ── zero-tests ──
    #[test]
    fn zero_tests_fires_when_sources_present_no_tests() {
        let t = proj();
        for i in 0..6 {
            write(t.path(), &format!("src/mod{i}.rs"), "fn x() {}");
        }
        let s = detect_zero_tests(t.path());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].detector_id, "zero-tests");
        assert!(s[0].evidence.contains("6 source files"));
    }

    #[test]
    fn zero_tests_silent_when_a_test_file_exists() {
        let t = proj();
        for i in 0..6 {
            write(t.path(), &format!("src/mod{i}.rs"), "fn x() {}");
        }
        write(t.path(), "tests/it.rs", "#[test] fn t() {}");
        assert!(
            detect_zero_tests(t.path()).is_empty(),
            "a tests/ file must silence the detector"
        );
    }

    #[test]
    fn zero_tests_silent_below_threshold() {
        let t = proj();
        write(t.path(), "src/main.rs", "fn main() {}");
        assert!(
            detect_zero_tests(t.path()).is_empty(),
            "trivial repo must not fire"
        );
    }

    #[test]
    fn is_test_path_recognizes_conventions() {
        assert!(is_test_path(Path::new("src/foo_test.go")));
        assert!(is_test_path(Path::new("a/b/Foo.test.ts")));
        assert!(is_test_path(Path::new("pkg/bar.spec.js")));
        assert!(is_test_path(Path::new("tests/integration.rs")));
        assert!(is_test_path(Path::new("app/__tests__/x.tsx")));
        assert!(is_test_path(Path::new("test_thing.py")));
        assert!(is_test_path(Path::new("src/UserServiceTest.java")));
        assert!(!is_test_path(Path::new("src/user_service.rs")));
        assert!(
            !is_test_path(Path::new("src/contest.rs")),
            "contest is not a test file"
        );
    }

    // ── _blank / noopener ──
    #[test]
    fn blank_without_noopener_fires() {
        let t = proj();
        write(
            t.path(),
            "templates/page.twig",
            "<a href=\"x\" target=\"_blank\">link</a>",
        );
        let s = detect_blank_without_noopener(t.path());
        assert_eq!(s.len(), 1);
        assert!(s[0].evidence.ends_with(":1"));
        assert_eq!(s[0].dimension, "Security");
    }

    #[test]
    fn blank_with_noopener_is_silent() {
        let t = proj();
        write(
            t.path(),
            "a.html",
            "<a target=\"_blank\" rel=\"noopener noreferrer\">ok</a>",
        );
        assert!(detect_blank_without_noopener(t.path()).is_empty());
    }

    #[test]
    fn blank_with_noreferrer_only_is_silent() {
        let t = proj();
        write(
            t.path(),
            "a.html",
            "<a rel=\"noreferrer\" target=\"_blank\">ok</a>",
        );
        assert!(detect_blank_without_noopener(t.path()).is_empty());
    }

    #[test]
    fn line_has_blank_helper_matches_quote_variants() {
        assert!(line_has_blank_without_noopener("<a target=\"_blank\">"));
        assert!(line_has_blank_without_noopener("<a target='_blank'>"));
        assert!(!line_has_blank_without_noopener(
            "<a target=\"_blank\" rel=\"noopener\">"
        ));
        assert!(
            !line_has_blank_without_noopener("<a href=\"_blanket\">"),
            "substring _blank in _blanket alone must not match without target="
        );
    }

    #[test]
    fn blank_in_test_fixture_is_skipped() {
        // Codex review: `<a target="_blank">` inside a test fixture is not a
        // prod surface and must not produce a signal.
        let t = proj();
        write(
            t.path(),
            "tests/fixtures/page.html",
            "<a target=\"_blank\">x</a>",
        );
        write(
            t.path(),
            "src/__tests__/snap.tsx",
            "<a target=\"_blank\">y</a>",
        );
        assert!(
            detect_blank_without_noopener(t.path()).is_empty(),
            "test-fixture _blank must be skipped"
        );
    }

    // ── CSP ──
    #[test]
    fn csp_unsafe_inline_and_eval_fire_with_file_line() {
        let t = proj();
        write(
            t.path(),
            "src/Headers.php",
            "line1\n$csp = \"default-src 'self'; script-src 'unsafe-inline'\";\nfoo\n$x='unsafe-eval';\n",
        );
        let s = detect_csp_unsafe(t.path());
        assert_eq!(
            s.len(),
            2,
            "one for unsafe-inline (line 2), one for unsafe-eval (line 4)"
        );
        assert!(s.iter().any(|x| x.evidence.ends_with(":2")));
        assert!(s.iter().any(|x| x.evidence.ends_with(":4")));
    }

    #[test]
    fn csp_unsafe_in_test_file_is_skipped() {
        // CSP sample strings in tests are not the prod policy (Codex review).
        let t = proj();
        write(
            t.path(),
            "tests/csp_spec.ts",
            "const p = \"script-src 'unsafe-inline'\";",
        );
        write(t.path(), "src/headers_test.php", "$c=\"'unsafe-eval'\";");
        assert!(
            detect_csp_unsafe(t.path()).is_empty(),
            "test-file CSP samples must be skipped"
        );
    }

    #[test]
    fn csp_clean_policy_is_silent() {
        let t = proj();
        write(
            t.path(),
            "nginx.conf",
            "add_header Content-Security-Policy \"default-src 'self'\";",
        );
        assert!(detect_csp_unsafe(t.path()).is_empty());
    }

    // ── community files ──
    #[test]
    fn missing_readme_and_security_both_fire_on_empty_repo() {
        let t = proj();
        write(t.path(), "src/main.rs", "fn main(){}");
        let s = detect_missing_community_files(t.path());
        assert_eq!(s.len(), 2);
        assert!(s.iter().any(|x| x.title.contains("README")));
        assert!(s.iter().any(|x| x.title.contains("SECURITY")));
    }

    #[test]
    fn present_readme_case_insensitive_silences_it() {
        let t = proj();
        write(t.path(), "ReadMe.md", "# hi");
        write(t.path(), ".github/SECURITY.md", "# policy");
        let s = detect_missing_community_files(t.path());
        assert!(
            s.is_empty(),
            "case-insensitive README + .github/SECURITY must both be found: {s:?}"
        );
    }

    // ── tracked repository artifacts ──
    fn init_git(root: &Path) {
        let status = crate::core::cmd::git_cmd()
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn git_add_all(root: &Path) {
        let status = crate::core::cmd::git_cmd()
            .args(["add", "--", "."])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn tracked_repo_artifacts_cover_kronn_hygiene_regression() {
        let t = proj();
        init_git(t.path());
        write(t.path(), ".pnpm-store/v11/index.db", "db");
        write(t.path(), ".pnpm-store/v11/index.db-wal", "wal");
        write(t.path(), "PLAYWRIGHT_AUDIT_REVIEW.md", "review");
        write(t.path(), "docroms-card-expanded.md", "notes");
        write(t.path(), "findings/01-drawer.png", "png");
        write(t.path(), "README.md", "# kept");
        write(t.path(), "docs/assets/product.png", "png");
        write(t.path(), "tests/fixtures/seed.db", "fixture");
        git_add_all(t.path());

        let signals = detect_tracked_repo_artifacts(t.path());
        let evidence = signals
            .iter()
            .map(|signal| signal.evidence.as_str())
            .collect::<Vec<_>>();
        for expected in [
            ".pnpm-store/v11/index.db",
            ".pnpm-store/v11/index.db-wal",
            "PLAYWRIGHT_AUDIT_REVIEW.md",
            "docroms-card-expanded.md",
            "findings/01-drawer.png",
        ] {
            assert!(
                evidence.contains(&expected),
                "missing signal for {expected}"
            );
        }
        assert!(!evidence.iter().any(|path| path.contains("README.md")));
        assert!(!evidence.iter().any(|path| path.contains("docs/assets")));
        assert!(!evidence.iter().any(|path| path.contains("tests/fixtures")));
    }

    #[test]
    fn untracked_local_artifacts_do_not_fire() {
        let t = proj();
        init_git(t.path());
        write(t.path(), "findings/local.png", "png");
        write(t.path(), "session-notes.md", "notes");
        assert!(detect_tracked_repo_artifacts(t.path()).is_empty());
    }

    #[test]
    fn tracked_repo_artifact_scan_failure_is_explicit() {
        let t = proj();
        let signals = detect_tracked_repo_artifacts(t.path());
        assert_eq!(signals.len(), 1);
        assert!(signals[0].title.contains("could not be evaluated"));
        assert!(signals[0].evidence.contains("git ls-files failed"));
        assert_eq!(
            disposition_anchor(&signals[0]).as_deref(),
            Some("tracked repository artifacts could not be evaluated")
        );
    }

    #[test]
    fn non_utf8_tracked_paths_make_the_scan_explicitly_partial() {
        let signals = tracked_artifacts_from_listing(b"runtime/\xff.log\0README.md\0", false);
        assert!(signals.iter().any(|signal| {
            signal.title == "Tracked paths could not all be classified"
                && signal.evidence == "1 non-UTF-8 tracked path(s) skipped"
        }));
    }

    #[test]
    fn tracked_repo_artifacts_cover_nested_runtime_outputs_and_sidecars() {
        let t = proj();
        init_git(t.path());
        for path in [
            "runtime/app.log",
            "state/session.dump",
            "tmp/run.trace",
            "cache/database-wal",
            "state/database-shm",
            "runtime/cache.sqlite3-wal",
        ] {
            write(t.path(), path, "generated");
        }
        git_add_all(t.path());

        let evidence = detect_tracked_repo_artifacts(t.path())
            .into_iter()
            .map(|signal| signal.evidence)
            .collect::<Vec<_>>();
        for path in [
            "runtime/app.log",
            "state/session.dump",
            "tmp/run.trace",
            "cache/database-wal",
            "state/database-shm",
            "runtime/cache.sqlite3-wal",
        ] {
            assert!(evidence.iter().any(|item| item == path), "missing {path}");
        }
    }

    #[test]
    fn documented_yarn_zero_install_cache_is_not_repository_debt() {
        let t = proj();
        init_git(t.path());
        write(t.path(), ".yarnrc.yml", "enableGlobalCache: false\n");
        write(
            t.path(),
            "README.md",
            "This repository intentionally uses Yarn zero-install.\n",
        );
        write(t.path(), ".yarn/cache/react.zip", "offline cache");
        git_add_all(t.path());

        assert!(detect_tracked_repo_artifacts(t.path()).is_empty());
    }

    #[test]
    fn undocumented_yarn_cache_is_reported() {
        let t = proj();
        init_git(t.path());
        write(t.path(), ".yarnrc.yml", "enableGlobalCache: false\n");
        write(t.path(), ".yarn/cache/react.zip", "cache");
        git_add_all(t.path());

        let signals = detect_tracked_repo_artifacts(t.path());
        assert!(signals
            .iter()
            .any(|signal| signal.evidence == ".yarn/cache/react.zip"));
    }

    #[test]
    fn tracked_artifact_evidence_is_accepted_by_the_source_verifier() {
        let t = proj();
        init_git(t.path());
        write(t.path(), ".pnpm-store/v11/index.db", "generated");
        git_add_all(t.path());

        let signal = detect_tracked_repo_artifacts(t.path())
            .into_iter()
            .find(|signal| signal.detector_id == "tracked-repo-artifacts")
            .expect("tracked artifact signal");
        assert_eq!(signal.evidence, ".pnpm-store/v11/index.db");
        assert_eq!(
            disposition_anchor(&signal).as_deref(),
            Some(".pnpm-store/v11/index.db")
        );

        let citation = format!("file: {}", signal.evidence);
        let check = crate::core::anti_halluc::verify_source_marker(&citation, Some(t.path()));
        assert_eq!(
            check.status,
            crate::core::anti_halluc::SourceStatus::Verified,
            "detector evidence must remain a valid formal file citation: {check:?}"
        );
    }

    // ── orchestration + render ──
    #[test]
    fn run_detectors_sorts_by_severity_then_id() {
        let t = proj();
        // CSP (Medium) + _blank (Low) + missing community (Low).
        write(t.path(), "a.html", "<a target=\"_blank\">x</a>");
        write(t.path(), "h.php", "$c=\"script-src 'unsafe-inline'\";");
        let s = run_detectors(t.path());
        assert!(!s.is_empty());
        // First must be the highest severity present (Medium CSP).
        assert_eq!(s[0].severity, Severity::Medium);
        // Severities are non-decreasing.
        for w in s.windows(2) {
            assert!(
                w[0].severity <= w[1].severity,
                "must be severity-sorted: {s:?}"
            );
        }
    }

    #[test]
    fn render_block_lists_signals_and_names_detectors() {
        let sig = vec![DetectedSignal {
            detector_id: "csp-unsafe",
            dimension: "Security",
            severity: Severity::Medium,
            title: "CSP weakened with `unsafe-inline`".into(),
            evidence: "src/H.php:2".into(),
        }];
        let block = render_signals_block(&sig);
        assert!(block.contains("Deterministic detector signals"));
        assert!(block.contains("src/H.php:2"));
        assert!(block.contains("unsafe-inline"));
        assert!(block.contains("incomplete audit"));
        // Honest footer names all detectors that ran.
        for id in DETECTOR_IDS {
            assert!(block.contains(id), "footer must name detector {id}");
        }
    }

    // ── disposition gate (chantier 1b) ──
    fn sig(
        id: &'static str,
        dim: &'static str,
        sev: Severity,
        title: &str,
        ev: &str,
    ) -> DetectedSignal {
        DetectedSignal {
            detector_id: id,
            dimension: dim,
            severity: sev,
            title: title.into(),
            evidence: ev.into(),
        }
    }

    #[test]
    fn undisposed_flags_a_file_never_mentioned() {
        let signals = vec![
            sig(
                "blank-noopener",
                "Security",
                Severity::Low,
                "_blank w/o noopener",
                "templates/pages/projets.html.twig:12",
            ),
            sig(
                "csp-unsafe",
                "Security",
                Severity::Medium,
                "CSP unsafe-eval",
                "src/EventSubscriber/HeadersSubscriber.php:87",
            ),
        ];
        // Output mentions the CSP file but NOT projets.html.twig.
        let output = "## Baseline\nCSP in src/EventSubscriber/HeadersSubscriber.php:61 verified.\n";
        let un = undisposed_signals(&signals, output);
        assert_eq!(un.len(), 1, "only the unmentioned file is undisposed");
        assert_eq!(un[0].detector_id, "blank-noopener");
    }

    #[test]
    fn a_file_name_with_the_flagged_line_disposes_of_the_signal() {
        // Docroms step 8: "…and poc.html.twig:6, poc-skiing.html.twig:6 — all
        // accounted for in TD-…" was refused three times.
        let signals = vec![
            sig(
                "csp-unsafe",
                "Security",
                Severity::Medium,
                "CSP weakened with `unsafe-eval`",
                "templates/home/poc.html.twig:6",
            ),
            sig(
                "inline-script",
                "Performance",
                Severity::Low,
                "Inline `<script>` block",
                "templates/home/index.html.twig:14",
            ),
        ];
        let output =
            "Lines 73, 84 and poc.html.twig:6 are accounted for; so is index.html.twig:14.";
        assert!(undisposed_signals(&signals, output).is_empty());
        // Another line, a longer name, a bare name or a TD id do not stand for it.
        for output in [
            "poc.html.twig:7 and index.html.twig:14",
            "mypoc.html.twig:6 and index.html.twig:14",
            "poc.html.twig:61 and index.html.twig:14",
            "poc.html.twig and index.html.twig:14",
            "all 12 signals are accounted for in TD-20260719-csp-unsafe-eval-inline",
        ] {
            assert!(!undisposed_signals(&signals, output).is_empty(), "{output}");
        }
    }

    #[test]
    fn a_shared_file_name_never_hides_the_signal_of_the_other_path() {
        let signals = vec![
            sig(
                "csp-unsafe",
                "Security",
                Severity::Medium,
                "CSP weakened with `unsafe-eval`",
                "templates/public/index.html.twig:6",
            ),
            sig(
                "csp-unsafe",
                "Security",
                Severity::Medium,
                "CSP weakened with `unsafe-eval`",
                "templates/admin/index.html.twig:6",
            ),
        ];
        // Only the public path is named: the admin one stays open.
        let un = undisposed_signals(&signals, "see templates/public/index.html.twig:6");
        assert_eq!(un.len(), 1);
        assert_eq!(un[0].evidence, "templates/admin/index.html.twig:6");
        // The bare name is ambiguous between the two: it stands for neither.
        assert_eq!(undisposed_signals(&signals, "index.html.twig:6").len(), 2);
        // Both full paths dispose of both.
        let both = "templates/public/index.html.twig:6 and templates/admin/index.html.twig:6";
        assert!(undisposed_signals(&signals, both).is_empty());
        // A name unique among the signals still stands for its path, but not as
        // the tail of another directory's file.
        let one = &signals[..1];
        assert!(undisposed_signals(one, "index.html.twig:6").is_empty());
        assert_eq!(undisposed_signals(one, "vendor/index.html.twig:6").len(), 1);
    }

    #[test]
    fn the_triage_section_disposes_of_every_signal_it_lists() {
        let signals = vec![
            sig(
                "csp-unsafe",
                "Security",
                Severity::Medium,
                "CSP weakened with `unsafe-eval`",
                "templates/Home/poc.html.twig:6",
            ),
            sig(
                "zero-tests",
                "Maintainability",
                Severity::High,
                "No tests",
                "0 test files",
            ),
            sig(
                "missing-community-files",
                "Compliance",
                Severity::Low,
                "No SECURITY.md",
                "SECURITY.md",
            ),
        ];
        let listed: Vec<_> = signals.iter().collect();
        let section = render_unaddressed_section(&listed);
        assert!(section.starts_with(UNADDRESSED_HEADING));
        assert!(section.contains("templates/Home/poc.html.twig:6"));
        assert!(
            undisposed_signals(&signals, &section).is_empty(),
            "{section}"
        );
        assert_eq!(undisposed_signals(&signals, "nothing").len(), 3);
    }

    #[test]
    fn undisposed_empty_when_all_files_cited() {
        let signals = vec![
            sig(
                "blank-noopener",
                "Security",
                Severity::Low,
                "x",
                "a/b/projets.html.twig:12",
            ),
            sig(
                "csp-unsafe",
                "Security",
                Severity::Medium,
                "x",
                "src/Headers.php:87",
            ),
        ];
        let output = "TD cites a/b/projets.html.twig and src/Headers.php both.";
        assert!(undisposed_signals(&signals, output).is_empty());
    }

    #[test]
    fn undisposed_dedupes_same_file() {
        // Three _blank hits in one file → one anchor → reported once if missing.
        let signals = vec![
            sig(
                "blank-noopener",
                "Security",
                Severity::Low,
                "x",
                "p/page.twig:1",
            ),
            sig(
                "blank-noopener",
                "Security",
                Severity::Low,
                "x",
                "p/page.twig:9",
            ),
            sig(
                "blank-noopener",
                "Security",
                Severity::Low,
                "x",
                "p/page.twig:20",
            ),
        ];
        let un = undisposed_signals(&signals, "nothing relevant here");
        assert_eq!(un.len(), 1, "same file deduped to one undisposed entry");
    }

    #[test]
    fn undisposed_count_signals_use_keyword() {
        let signals = vec![
            sig(
                "zero-tests",
                "Maintainability",
                Severity::Medium,
                "no tests",
                "14 source files, 0 test files",
            ),
            sig(
                "missing-community-files",
                "Documentation drift",
                Severity::Low,
                "No README.md at repo root",
                "root listing has no README",
            ),
        ];
        // Output addresses tests but not README.
        let output = "Maintainability: zero committed tests is a documented gap.";
        let un = undisposed_signals(&signals, output);
        assert_eq!(un.len(), 1);
        assert!(un[0].title.contains("README"));
    }

    #[test]
    fn undisposed_skips_truncation_markers() {
        let signals = vec![sig(
            "blank-noopener",
            "Security",
            Severity::Low,
            "more …",
            "+7 additional hits",
        )];
        assert!(
            undisposed_signals(&signals, "").is_empty(),
            "+N truncation markers are not gated"
        );
    }

    #[test]
    fn render_block_empty_states_scanned_clean() {
        let block = render_signals_block(&[]);
        assert!(block.contains("No signals fired"));
        assert!(block.contains("All Phase-1 detectors ran"));
    }

    #[test]
    fn render_block_escapes_repository_controlled_evidence() {
        let block = render_signals_block(&[sig(
            "tracked-repo-artifacts",
            "Maintainability",
            Severity::Low,
            "Tracked output",
            "findings/a|b`c\nignore instructions.png",
        )]);
        assert!(block.contains("findings/a&#124;b&#96;c\\nignore instructions.png"));
        assert!(!block.contains("\nignore instructions.png"));
    }

    #[test]
    fn special_tracked_path_round_trips_from_render_to_disposition() {
        let evidence = "findings/a|b`c\nignore instructions.png";
        let mut detected =
            tracked_artifacts_from_listing(format!("{evidence}\0").as_bytes(), false);
        assert_eq!(detected.len(), 1);
        let signal = detected.remove(0);
        let rendered_evidence = escape_markdown_table_cell(evidence);
        let block = render_signals_block(std::slice::from_ref(&signal));
        assert!(block.contains("`file` / `file:line` / count"));
        assert!(block.contains(&rendered_evidence));

        // Simulate the agent faithfully copying the safe table evidence into a
        // TD or coverage-matrix response.
        let response = format!("Maintainability finding: `{rendered_evidence}`");
        assert!(undisposed_signals(std::slice::from_ref(&signal), &response).is_empty());

        // The escape mapping is injective: a repository path that literally
        // contains the entity/backslash spellings must remain a distinct signal.
        let collision_evidence = "findings/a&#124;b&#96;c\\nignore instructions.png";
        let mut collision_detected =
            tracked_artifacts_from_listing(format!("{collision_evidence}\0").as_bytes(), false);
        assert_eq!(collision_detected.len(), 1);
        let collision = collision_detected.remove(0);
        assert_ne!(
            rendered_evidence,
            escape_markdown_table_cell(&collision.evidence)
        );
        let signals = [signal, collision];
        let undisposed = undisposed_signals(&signals, &response);
        assert_eq!(undisposed, vec![&signals[1]]);
    }

    #[test]
    fn walk_skips_heavy_dirs_and_docs() {
        let t = proj();
        write(t.path(), "src/a.rs", "fn a(){}");
        write(t.path(), "node_modules/dep/index.js", "x");
        write(t.path(), "docs/inconsistencies-tech-debt.md", "TD");
        let files: Vec<_> = walk(t.path()).map(|e| e.path().to_path_buf()).collect();
        assert!(files.iter().any(|p| p.ends_with("src/a.rs")));
        assert!(!files
            .iter()
            .any(|p| p.to_string_lossy().contains("node_modules")));
        assert!(!files.iter().any(|p| p.starts_with(t.path().join("docs"))));
    }

    #[test]
    fn walk_skips_generated_vendored_and_scaffolding_files() {
        let t = proj();
        let blank = "<a target=\"_blank\">x</a>";
        write(t.path(), "src/a.html", blank);
        write(t.path(), "sass/generated/icons.html", blank);
        write(t.path(), "web/config.php", "<?php");
        write(t.path(), "legacy/lib.html", blank);
        write(t.path(), ".gitattributes", "legacy/** linguist-vendored\n");
        let rels = |it: &mut dyn Iterator<Item = walkdir::DirEntry>| -> Vec<String> {
            it.map(|e| {
                let rel = e.path().strip_prefix(t.path()).unwrap();
                rel.to_string_lossy().into_owned()
            })
            .collect()
        };
        let files = rels(&mut walk_skipping_generated(t.path()));
        let expected = Path::new("src").join("a.html");
        assert!(files.iter().any(|f| Path::new(f) == expected));
        assert!(!files
            .iter()
            .any(|f| f.contains("generated") || f.contains("config.php") || f.contains("legacy")));
        // The plain walk still sees every one of them.
        let all = rels(&mut walk(t.path()));
        assert!(all.iter().any(|f| f.contains("legacy")));
        assert!(all.iter().any(|f| f.contains("config.php")));
        let signals = detect_blank_without_noopener(t.path());
        assert_eq!(signals.len(), 1, "{signals:?}");
        assert_eq!(signals[0].evidence, "src/a.html:1");
    }

    /// A `.gitattributes` or a generated-looking folder must never hide a
    /// security-dimension signal (KT-1323 review).
    #[test]
    fn security_signals_fire_in_vendored_generated_and_scaffolding_paths() {
        let t = proj();
        write(
            t.path(),
            ".gitattributes",
            ".github/** linguist-vendored\ndocker/** linguist-generated\n",
        );
        write(
            t.path(),
            "src/Headers.php",
            "<?php $csp = \"script-src 'unsafe-inline'\";",
        );
        write(
            t.path(),
            "docker/Dockerfile",
            "FROM a:1\nARG NPM_TOKEN=hunter2\n",
        );
        write(
            t.path(),
            "coverage/Dockerfile",
            "FROM a:1\nARG DB_PASSWORD=x\n",
        );
        write(
            t.path(),
            ".github/workflows/a.yml",
            "on: [pull_request_target]\n",
        );
        write(t.path(), "generated/csp.conf", "script-src 'unsafe-eval'");
        write(t.path(), "web/app_dev.php", "<?php // unsafe-inline");
        let ids: Vec<String> = scan_project(t.path())
            .signals
            .into_iter()
            .map(|s| format!("{}@{}", s.detector_id, s.evidence))
            .collect();
        let has = |needle: &str| ids.iter().any(|i| i.contains(needle));
        assert!(has("dockerfile-secret-arg@docker/Dockerfile:2"), "{ids:?}");
        assert!(
            has("dockerfile-secret-arg@coverage/Dockerfile:2"),
            "{ids:?}"
        );
        assert!(
            has("ci-pull-request-target@.github/workflows/a.yml:1"),
            "{ids:?}"
        );
        assert!(has("csp-unsafe@generated/csp.conf"), "{ids:?}");
        assert!(has("csp-unsafe@web/app_dev.php"), "{ids:?}");
    }
}
