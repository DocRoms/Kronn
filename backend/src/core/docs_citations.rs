//! CI check of the `[src: file:]` citations in Kronn's own docs (KT-1059).
//!
//! Stricter than the runtime verifier it reuses: a doc citation must name a
//! regular file by its path from the repo root (no basename or suffix walk, no
//! absolute path) and identify a unique definition or a valid range. Only a
//! binary file may be cited by path alone. Fenced code and placeholder examples are skipped.
//! A `#symbol` anchor (KT-1074) must appear as a word inside the cited lines,
//! and open them when they contain its definition.
//!
//! KT-1195: CI scopes the gate per pull request ([`Scope`]) and
//! `make docs-reanchor` repairs moved anchors ([`reanchor_corpus`]).

mod diff_map;
pub mod merge;
#[cfg(test)]
mod merge_tests;

use crate::core::anti_halluc::{
    anchor_miss_detail, doc_anchor_miss, file_citation_anchored, is_binary_file,
    line_bounds_status, markers_at, partition_inline_code, resolve_in_root, scan_fences,
    secret_content_refusal, secret_line_refusal, strip_inline_code, AnchorMiss, DefinitionIndex,
    Jailed, SourceStatus,
};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Doc trees checked, relative to the repo root.
pub const DOC_ROOTS: &[&str] = &["docs", "backend/docs"];
/// Historical release notes describe the code of their time and are not repaired.
pub const EXCLUDED: &[&str] = &["docs/releases"];

/// Path of a file listing the paths a pull request changes, one per line.
/// Set by CI on pull requests only; unset means strict.
pub const CHANGED_ENV: &str = "KRONN_DOCS_CITATIONS_CHANGED";
/// Directory where CI collects `annotations.txt` and `summary.md`.
pub const REPORT_DIR_ENV: &str = "KRONN_DOCS_CITATIONS_REPORT_DIR";
/// `all`, or the docs to re-anchor, space-separated: `make docs-reanchor`.
pub const REANCHOR_ENV: &str = "KRONN_DOCS_REANCHOR";
/// Git revision whose old line numbers the re-anchor run maps to `HEAD`, or
/// [`REANCHOR_BASE_MERGE`].
pub const REANCHOR_BASE_ENV: &str = "KRONN_DOCS_REANCHOR_BASE";
/// The base of a re-anchor run inside an unfinished merge: no revision to name,
/// both sides of the merge are the evidence (KT-1321).
pub const REANCHOR_BASE_MERGE: &str = "merge";
/// A pull request that changes it is a release: every doc is checked.
const RELEASE_MARKER: &str = "VERSION";

/// One citation of a doc that does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocCitationFailure {
    /// 1-based line of the doc holding the marker's `[`.
    pub line: usize,
    /// The marker's inner text, after `src:`.
    pub citation: String,
    pub reason: String,
    /// Set when only the range is stale: the anchor still occurs in the file.
    pub moved: Option<MovedAnchor>,
}

/// A `#symbol` that left its cited range, or whose definition inside it no
/// longer opens it, but still occurs in the cited file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedAnchor {
    pub span: (usize, usize),
    /// Where a range for the symbol would start: the top of the doc comment
    /// and attributes of each definition, else every line holding it. None
    /// opens `span`.
    pub occurrences: Vec<usize>,
    /// The line each of `occurrences` stands for: where the symbol is. The
    /// definitions of the symbol when the file has any, else every line
    /// holding it.
    pub lines: Vec<usize>,
    /// Line count of the cited file.
    pub total: usize,
}

pub use crate::core::anti_halluc::is_placeholder;

/// `None` when the citation holds, else why it does not.
fn check_reference(
    path: &str,
    lines: Option<(usize, usize)>,
    anchor: Option<&str>,
    root: &Path,
    index: &mut DefinitionIndex,
) -> Option<(String, Option<MovedAnchor>)> {
    let rel = Path::new(path);
    if rel.has_root() {
        return Some((
            "absolute path: cite it relative to the repo root".into(),
            None,
        ));
    }
    if let (None, Some(symbol)) = (lines, anchor) {
        if let Jailed::Inside(literal) =
            resolve_in_root(root, Path::new(&format!("{path}#{symbol}")))
        {
            if literal.is_file() {
                if !matches!(resolve_in_root(root, rel), Jailed::Missing) {
                    return Some((
                        "ambiguous filename and symbol — cite a line range".into(),
                        None,
                    ));
                }
                if let Some((_, detail)) =
                    secret_content_refusal(root, Path::new(&format!("{path}#{symbol}")), &literal)
                {
                    return Some((detail, None));
                }
                return (!is_binary_file(&literal)).then(|| {
                    (
                        "no line: cite the literal file with a line range".into(),
                        None,
                    )
                });
            }
        }
    }
    let found = match resolve_in_root(root, rel) {
        Jailed::Inside(found) => found,
        Jailed::Missing => return Some((format!("file not found: {path}"), None)),
        Jailed::Escapes => return Some(("path leaves the repo root".into(), None)),
    };
    if !found.is_file() {
        return Some((format!("not a file: {path}"), None));
    }
    if let (None, Some(symbol)) = (lines, anchor) {
        if let Some((_, detail)) = secret_content_refusal(root, rel, &found) {
            return Some((detail, None));
        }
        return index
            .resolve(&found, symbol)
            .err()
            .map(|detail| (detail, None));
    }
    match lines {
        None if is_binary_file(&found) => None,
        None => Some(("no line: cite `path:line` or `path:start-end`".into(), None)),
        Some(span) => match secret_line_refusal(root, rel, &found, Some(span))
            .unwrap_or_else(|| line_bounds_status(&found, Some(span)))
        {
            (SourceStatus::Verified, _) => {
                let symbol = anchor?;
                let miss = doc_anchor_miss(&found, span, symbol)?;
                Some(moved_anchor_failure(&found, path, span, symbol, miss, None))
            }
            // A range past the end of the file is the same drift taken further:
            // the symbol it names is still placed by the file (KT-1684). The
            // secret and binary refusals carry no `beyond file length` and
            // stay refusals.
            (SourceStatus::OutOfBounds, bounds)
                if bounds.contains("beyond file length") && anchor.is_some() =>
            {
                let symbol = anchor?;
                match doc_anchor_miss(&found, span, symbol) {
                    Some(miss) => Some(moved_anchor_failure(
                        &found,
                        path,
                        span,
                        symbol,
                        miss,
                        Some(&bounds),
                    )),
                    None => Some((bounds, None)),
                }
            }
            (_, detail) => Some((detail, None)),
        },
    }
}

/// The failure of a citation whose `#symbol` is not where its range says, with
/// the `moved` evidence that lets a re-anchor place it. `bounds` is the reason
/// the range itself is wrong (past the end of the file), when it is.
fn moved_anchor_failure(
    found: &Path,
    path: &str,
    span: (usize, usize),
    symbol: &str,
    miss: AnchorMiss,
    bounds: Option<&str>,
) -> (String, Option<MovedAnchor>) {
    let detail = anchor_miss_detail(span, symbol, &miss);
    let detail = match bounds {
        Some(bounds) => format!("{bounds}; {detail}"),
        None => detail,
    };
    let total = std::fs::read_to_string(found).map_or(0, |t| t.lines().count());
    let moved = (!miss.lines.is_empty()).then(|| MovedAnchor {
        span,
        occurrences: miss.starts.clone(),
        lines: miss.lines.clone(),
        total,
    });
    let reason = match miss.lines.as_slice() {
        [] => format!("{detail} — rewrite the claim or cite where it lives"),
        [_] => match moved.as_ref().and_then(MovedAnchor::placement) {
            Some((start, end)) => {
                format!(
                    "{detail} — try `{path}:{}#{symbol}`",
                    span_label(start, end)
                )
            }
            None => detail,
        },
        // The nearest occurrence is often the wrong one: no suggestion.
        lines => {
            let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
            format!(
                "{detail} — ambiguous: pick by hand among lines {}",
                lines.join(", ")
            )
        }
    };
    (reason, moved)
}

/// The span a citation of `span`'s length takes for the symbol found at `line`,
/// opening at `start` (the top of its doc comment and attributes) and always
/// holding `line` itself, within the file.
fn placed_span(span: (usize, usize), line: usize, start: usize, total: usize) -> (usize, usize) {
    let end = (start + (span.1 - span.0)).max(line);
    (start, end.min(total.max(line)))
}

impl MovedAnchor {
    /// Where the citation belongs when the file alone settles it: the one line
    /// that defines the symbol (or, with no definition, the one that holds it),
    /// whatever the distance it moved. `None` when several lines qualify.
    pub fn placement(&self) -> Option<(usize, usize)> {
        match (self.lines.as_slice(), self.occurrences.as_slice()) {
            ([line], [start]) => Some(placed_span(self.span, *line, *start, self.total)),
            _ => None,
        }
    }
}

fn span_label(start: usize, end: usize) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

/// Every failing `file:` citation of one doc, prose and backticked alike.
pub fn check_doc(text: &str, root: &Path) -> Vec<DocCitationFailure> {
    check_indexed_doc(text, root, &mut DefinitionIndex::default())
}

fn check_indexed_doc(
    text: &str,
    root: &Path,
    index: &mut DefinitionIndex,
) -> Vec<DocCitationFailure> {
    let fences = scan_fences(text, &['`'], false);
    let visible: Vec<&str> = text
        .lines()
        .zip(&fences.in_fence)
        .map(|(line, fenced)| if *fenced { "" } else { line })
        .collect();

    let mut markers: Vec<(usize, String)> = Vec::new();
    // Inline-code stripping keeps one output line per input line.
    let prose = strip_inline_code(&visible.join("\n"));
    let mut line_of = Vec::with_capacity(prose.len());
    let mut line = 1usize;
    for ch in prose.chars() {
        line_of.push(line);
        if ch == '\n' {
            line += 1;
        }
    }
    for (offset, inner) in markers_at(&prose) {
        markers.push((line_of[offset], inner));
    }
    for (index, text_line) in visible.iter().enumerate() {
        if text_line.contains('`') {
            let quoted = partition_inline_code(text_line).1;
            markers.extend(markers_at(&quoted).into_iter().map(|(_, m)| (index + 1, m)));
        }
    }
    markers.sort_by_key(|(line, _)| *line);

    markers
        .into_iter()
        .filter_map(|(line, citation)| {
            // On the raw text: the path cleanup peels `<`/`>` off `<REAL_FILE>`.
            if is_placeholder(&citation) {
                return None;
            }
            let (path, lines, anchor) = file_citation_anchored(&citation)?;
            let (reason, moved) = check_reference(&path, lines, anchor.as_deref(), root, index)?;
            Some(DocCitationFailure {
                line,
                citation,
                reason,
                moved,
            })
        })
        .collect()
}

// Git addresses a document as e.g. HEAD:docs/api.md, including on Windows.
// On Unix a backslash belongs to the file name. Preserve non-Unicode names
// verbatim so the walk never opens a different file by lossy conversion.
fn corpus_name(relative: &Path, windows: bool) -> PathBuf {
    if windows {
        if let Some(name) = relative.to_str() {
            return PathBuf::from(name.replace('\\', "/"));
        }
    }
    relative.to_path_buf()
}

fn collect_docs(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap_or(&path);
        if EXCLUDED.iter().any(|ex| rel == Path::new(ex)) {
            continue;
        }
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect_docs(&path, root, out),
            Ok(t) if t.is_file() && path.extension().is_some_and(|e| e == "md") => {
                out.push(corpus_name(rel, cfg!(windows)))
            }
            _ => {}
        }
    }
}

/// The checked docs, relative to `root`, sorted.
fn corpus(root: &Path) -> Vec<PathBuf> {
    let mut docs = Vec::new();
    for dir in DOC_ROOTS {
        collect_docs(&root.join(dir), root, &mut docs);
    }
    docs.sort();
    docs
}

/// Every failing citation of the checked doc trees, as `(doc, failure)`.
pub fn check_corpus(root: &Path) -> Vec<(PathBuf, DocCitationFailure)> {
    let mut index = DefinitionIndex::default();
    let mut failures = Vec::new();
    for doc in corpus(root) {
        let Ok(text) = std::fs::read_to_string(root.join(&doc)) else {
            continue;
        };
        for failure in check_indexed_doc(&text, root, &mut index) {
            failures.push((doc.clone(), failure));
        }
    }
    failures
}

/// One line per failure: `doc:line  [src: …]  reason`.
pub fn report(failures: &[(PathBuf, DocCitationFailure)]) -> String {
    failures
        .iter()
        .map(|(doc, f)| {
            format!(
                "{}:{}  [src: {}]  {}\n",
                doc.display(),
                f.line,
                f.citation,
                f.reason
            )
        })
        .collect()
}

/// A repo-relative path the gate reads: a `.md` under a doc root, outside
/// the historical release notes.
pub(crate) fn is_checked_doc(path: &str) -> bool {
    let under = |dir: &str| path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
    path.ends_with(".md")
        && DOC_ROOTS.iter().any(|dir| under(dir))
        && !EXCLUDED.iter().any(|dir| under(dir))
}

/// Which failures fail the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Every failure blocks: local runs, releases, manual runs.
    Strict,
    /// Nothing blocks: a pull request that changes no doc.
    Warn,
    /// Only failures in these docs block, the docs a pull request changes.
    Files(BTreeSet<PathBuf>),
}

impl Scope {
    /// The scope of a pull request from the paths it changes, one per line.
    pub(crate) fn for_changes(changed: &str) -> Scope {
        let paths: Vec<&str> = changed
            .lines()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if paths.contains(&RELEASE_MARKER) {
            return Scope::Strict;
        }
        let docs: BTreeSet<PathBuf> = paths
            .into_iter()
            .filter(|p| is_checked_doc(p))
            .map(PathBuf::from)
            .collect();
        if docs.is_empty() {
            Scope::Warn
        } else {
            Scope::Files(docs)
        }
    }

    pub fn blocks(&self, doc: &Path) -> bool {
        match self {
            Scope::Strict => true,
            Scope::Warn => false,
            Scope::Files(docs) => docs.contains(doc),
        }
    }

    fn label(&self) -> String {
        match self {
            Scope::Strict => "strict, every doc".into(),
            Scope::Warn => "warning only, this pull request changes no doc".into(),
            Scope::Files(docs) => format!(
                "strict on the {} doc(s) this pull request changes",
                docs.len()
            ),
        }
    }
}

/// Failures split by the scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub scope: Scope,
    pub blocking: Vec<(PathBuf, DocCitationFailure)>,
    pub warnings: Vec<(PathBuf, DocCitationFailure)>,
}

/// `%`, CR and LF are the escapes of a workflow command's message.
fn escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Properties also escape their `:` and `,` separators.
fn escape_property(s: &str) -> String {
    escape_data(s).replace(':', "%3A").replace(',', "%2C")
}

impl Verdict {
    pub fn new(failures: Vec<(PathBuf, DocCitationFailure)>, scope: Scope) -> Self {
        let (blocking, warnings) = failures.into_iter().partition(|(doc, _)| scope.blocks(doc));
        Verdict {
            scope,
            blocking,
            warnings,
        }
    }

    /// The command that repairs what blocks, limited to the blocking docs
    /// when the scope is.
    pub(crate) fn repair_command(&self) -> String {
        match self.scope {
            Scope::Files(_) => {
                let docs: BTreeSet<String> = self
                    .blocking
                    .iter()
                    .map(|(doc, _)| doc.display().to_string())
                    .collect();
                let docs: Vec<String> = docs.into_iter().collect();
                format!("make docs-reanchor DOCS=\"{}\"", docs.join(" "))
            }
            _ => "make docs-reanchor".into(),
        }
    }

    /// One GitHub workflow command per failure: errors block, warnings do not.
    pub fn annotations(&self) -> String {
        let blocking = self.blocking.iter().map(|f| ("error", f));
        let warnings = self.warnings.iter().map(|f| ("warning", f));
        blocking
            .chain(warnings)
            .map(|(level, (doc, f))| {
                format!(
                    "::{level} file={},line={},title={}::{}\n",
                    escape_property(&doc.display().to_string()),
                    f.line,
                    escape_property("Doc citation"),
                    escape_data(&format!("[src: {}] {}", f.citation, f.reason))
                )
            })
            .collect()
    }

    /// The job summary: counts, scope, repair command and every failure.
    pub fn summary(&self) -> String {
        let total = self.blocking.len() + self.warnings.len();
        let mut out = String::from("### Doc citations\n\n");
        if total == 0 {
            out.push_str("Every doc citation resolves.\n");
            return out;
        }
        out.push_str(&format!(
            "**{total}** unresolved: {} blocking, {} warning(s). Scope: {}.\n\n\
             Repair: `{}` re-anchors a range by a unique `#symbol` or a verified \
             Git diff mapping; fix the rest by hand.\n\n",
            self.blocking.len(),
            self.warnings.len(),
            self.scope.label(),
            self.repair_command()
        ));
        let rows = self.blocking.iter().map(|f| ("blocking", f));
        let rows = rows.chain(self.warnings.iter().map(|f| ("warning", f)));
        for (level, (doc, f)) in rows {
            out.push_str(&format!(
                "- {level} `{}:{}` `[src: {}]` {}\n",
                doc.display(),
                f.line,
                f.citation,
                f.reason
            ));
        }
        out
    }

    /// The panic message of a blocking run.
    pub fn failure_message(&self) -> String {
        let mut out = format!(
            "{} doc citation(s) do not resolve ({}):\n{}\nRepair: `{}` re-anchors a range \
             by a unique #symbol or a verified Git diff mapping; fix the rest by hand (path, \
             line, or the claim).\n",
            self.blocking.len(),
            self.scope.label(),
            report(&self.blocking),
            self.repair_command()
        );
        if !self.warnings.is_empty() {
            out.push_str(&format!(
                "{} more outside the scope (warnings):\n{}",
                self.warnings.len(),
                report(&self.warnings)
            ));
        }
        out
    }

    fn write_report(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        // Overwritten, not appended: a rerun of the test repeats nothing.
        std::fs::write(dir.join("annotations.txt"), self.annotations())?;
        std::fs::write(dir.join("summary.md"), self.summary())
    }
}

/// The docs a re-anchor run may rewrite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReanchorTarget {
    All,
    Docs(BTreeSet<PathBuf>),
}

impl ReanchorTarget {
    /// `None` for an unset or blank value.
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        match value {
            "" => None,
            "all" | "1" => Some(ReanchorTarget::All),
            docs => Some(ReanchorTarget::Docs(
                docs.split_whitespace().map(PathBuf::from).collect(),
            )),
        }
    }

    fn includes(&self, doc: &Path) -> bool {
        match self {
            ReanchorTarget::All => true,
            ReanchorTarget::Docs(docs) => docs.contains(doc),
        }
    }
}

/// What a re-anchor run did, per doc and line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReanchorOutcome {
    /// `(doc, line, old citation, new citation)`.
    pub rewritten: Vec<(PathBuf, usize, String, String)>,
    /// A moved anchor whose symbol occurs on several lines: a human picks one.
    pub ambiguous: Vec<(PathBuf, usize, String, Vec<usize>)>,
    /// A rewritable citation the doc text could not be edited for (a marker
    /// split over two lines).
    pub skipped: Vec<(PathBuf, usize, String)>,
    /// Requested docs the gate does not read.
    pub unknown: Vec<PathBuf>,
}

impl ReanchorOutcome {
    pub fn report(&self) -> String {
        let mut out = format!(
            "docs-reanchor: {} rewritten, {} ambiguous, {} skipped\n",
            self.rewritten.len(),
            self.ambiguous.len(),
            self.skipped.len()
        );
        for (doc, line, old, new) in &self.rewritten {
            out.push_str(&format!(
                "  rewritten {}:{line}  [src: {old}] -> [src: {new}]\n",
                doc.display()
            ));
        }
        for (doc, line, citation, lines) in &self.ambiguous {
            let lines: Vec<String> = lines.iter().map(usize::to_string).collect();
            out.push_str(&format!(
                "  ambiguous {}:{line}  [src: {citation}]  the symbol occurs at lines {}: pick one by hand\n",
                doc.display(),
                lines.join(", ")
            ));
        }
        for (doc, line, citation) in &self.skipped {
            out.push_str(&format!(
                "  skipped {}:{line}  [src: {citation}]  the marker spans lines: edit it by hand\n",
                doc.display()
            ));
        }
        for doc in &self.unknown {
            out.push_str(&format!("  not a checked doc: {}\n", doc.display()));
        }
        out
    }
}

/// The citation with its line spec replaced, the path and `#symbol` kept
/// byte for byte. `None` unless it parses back to the same path and anchor.
fn respan(citation: &str, span: (usize, usize)) -> Option<String> {
    let hash = citation.rfind('#')?;
    let head = &citation[..hash];
    let colon = head.rfind(':')?;
    let spec = &head[colon + 1..];
    let lead = spec.len() - spec.trim_start().len();
    let trail = spec.len() - spec.trim_end().len();
    let new = format!(
        "{}{}{}{}",
        &citation[..colon + 1 + lead],
        span_label(span.0, span.1),
        &head[head.len() - trail..],
        &citation[hash..]
    );
    let (path, _, anchor) = file_citation_anchored(citation)?;
    let parsed = file_citation_anchored(&new)?;
    (parsed == (path, Some(span), anchor.clone()) && anchor.is_some()).then_some(new)
}

/// Byte range of 1-based `line` in `text`, without its newline.
fn line_range(text: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let mut start = 0usize;
    for (index, content) in text.split('\n').enumerate() {
        if index + 1 == line {
            return Some(start..start + content.len());
        }
        start += content.len() + 1;
    }
    None
}

/// Byte offset in `line` of the first `[src: …]` marker whose whole inner
/// text is `citation`: plain text or a longer marker holding it never matches.
/// Identical markers fail identically, so the first one left is the right one.
fn marker_inner_at(line: &str, citation: &str) -> Option<usize> {
    markers_at(line).into_iter().find_map(|(chars, inner)| {
        if inner != citation {
            return None;
        }
        let open = line.char_indices().nth(chars)?.0 + "[src:".len();
        Some(open + line[open..].find(citation)?)
    })
}

/// One way to project a cited range from its old place to HEAD.
type SpanStep<'c> =
    dyn for<'d> Fn(&mut diff_map::DiffMap<'d>) -> Result<Option<(usize, usize)>, String> + 'c;

fn reanchor_span(
    failure: &DocCitationFailure,
    doc: Option<&Path>,
    root: &Path,
    diff: &mut Option<diff_map::DiffMap<'_>>,
) -> Result<Option<(usize, usize)>, String> {
    let Some(moved) = &failure.moved else {
        return Ok(None);
    };
    // The diff is the evidence of where the cited lines went: a citation of a
    // mention stays on that mention, not on the symbol's definition, and a
    // range widened inside keeps its mapped end. The unique definition places
    // what the diff cannot, with no Git history at all.
    if let Some((path, Some(old), Some(anchor))) = file_citation_anchored(&failure.citation) {
        let plausible = |span: Option<(usize, usize)>| {
            // Mapping positions is not enough: the mapped range must still name
            // the cited whole-word anchor under the verifier's exact rule.
            span.filter(|span| doc_anchor_miss(&root.join(&path), *span, &anchor).is_none())
        };
        let mut project = |step: &SpanStep<'_>| match diff.as_mut().map(step).transpose() {
            Ok(mapped) => Ok(plausible(mapped.flatten())),
            Err(_) if moved.placement().is_some() => Ok(None),
            Err(error) => Err(error),
        };
        let from_base = project(&|mapper| mapper.span(Path::new(&path), old))?;
        let from_origin = match doc {
            Some(doc) => project(&|mapper| {
                mapper.origin_span(doc, &failure.citation, Path::new(&path), old, &anchor)
            })?,
            None => None,
        };
        match (from_origin, from_base) {
            // Two readings of the same numbers: guessing could cite a homonym.
            (Some(origin), Some(base)) if origin != base => return Ok(None),
            (Some(found), _) | (None, Some(found)) => return Ok(Some(found)),
            (None, None) => {}
        }
    }
    Ok(moved.placement())
}

/// Safe line moves in one doc: where the Git diff from `base` maps the cited
/// lines (still naming the anchor), else the symbol's unique definition.
pub fn suggested_reanchors(
    text: &str,
    root: &Path,
    base: Option<&str>,
) -> Result<Vec<crate::core::citation_drift::Reanchor>, String> {
    let mut diff = base.map(|base| diff_map::DiffMap::new(root, base));
    let mut moves = Vec::new();
    let mut conflicts = BTreeSet::new();
    for failure in check_doc(text, root) {
        let Some(span) = reanchor_span(&failure, None, root, &mut diff)? else {
            continue;
        };
        let Some((path, Some(from), Some(_))) = file_citation_anchored(&failure.citation) else {
            continue;
        };
        let from = crate::core::citation_drift::cite_label(&path, Some(from));
        if conflicts.contains(&from) {
            continue;
        }
        if let Some(existing) = moves
            .iter()
            .position(|existing: &crate::core::citation_drift::Reanchor| existing.from == from)
        {
            if (moves[existing].line, moves[existing].end_line) != span {
                moves.remove(existing);
                conflicts.insert(from);
            }
            continue;
        }
        moves.push(crate::core::citation_drift::Reanchor {
            from,
            to: crate::core::citation_drift::cite_label(&path, Some(span)),
            line: span.0,
            end_line: span.1,
        });
    }
    Ok(moves)
}

/// Default base for audited-project revalidation.
pub fn default_reanchor_base(root: &Path) -> Result<Option<String>, String> {
    diff_map::default_merge_base(root)
}

/// Where a moved citation now belongs, if the evidence proves it.
type SpanFor<'a> = dyn FnMut(&DocCitationFailure) -> Result<Option<(usize, usize)>, String> + 'a;

/// `text` with every safely located moved anchor re-pointed at it.
fn reanchor_doc(
    doc: &Path,
    text: &str,
    root: &Path,
    span_for: &mut SpanFor<'_>,
    outcome: &mut ReanchorOutcome,
) -> Result<String, String> {
    let mut out = text.to_string();
    for failure in check_doc(text, root) {
        let Some(moved) = &failure.moved else {
            continue;
        };
        let Some(span) = span_for(&failure)? else {
            // Several candidates and no proof from the diff: rewriting would
            // guess which one the claim means.
            outcome.ambiguous.push((
                doc.to_path_buf(),
                failure.line,
                failure.citation.clone(),
                moved.occurrences.clone(),
            ));
            continue;
        };
        let edited = respan(&failure.citation, span).and_then(|new| {
            let range = line_range(&out, failure.line)?;
            let at = marker_inner_at(&out[range.clone()], &failure.citation)? + range.start;
            out.replace_range(at..at + failure.citation.len(), &new);
            Some(new)
        });
        match edited {
            Some(new) => {
                outcome
                    .rewritten
                    .push((doc.to_path_buf(), failure.line, failure.citation, new))
            }
            None => outcome
                .skipped
                .push((doc.to_path_buf(), failure.line, failure.citation)),
        }
    }
    Ok(out)
}

/// Re-anchors the targeted docs of the corpus in place. Only files the gate
/// reads are ever written.
pub(crate) fn reanchor_corpus(
    root: &Path,
    target: &ReanchorTarget,
    base: Option<&str>,
) -> Result<ReanchorOutcome, String> {
    let mut outcome = ReanchorOutcome::default();
    let docs = corpus(root);
    if let ReanchorTarget::Docs(wanted) = target {
        outcome.unknown = wanted
            .iter()
            .filter(|d| !docs.contains(d))
            .cloned()
            .collect();
    }
    for doc in docs.iter().filter(|d| target.includes(d)) {
        let path = root.join(doc);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read {}: {error}", doc.display()))?;
        let mut diff = base.map(|base| diff_map::DiffMap::new(root, base));
        let mut span_for =
            |failure: &DocCitationFailure| reanchor_span(failure, Some(doc), root, &mut diff);
        let new = reanchor_doc(doc, &text, root, &mut span_for, &mut outcome)?;
        if new != text {
            std::fs::write(&path, new)
                .map_err(|error| format!("cannot write {}: {error}", doc.display()))?;
        }
    }
    Ok(outcome)
}

/// The gate's result plus what a re-anchor run printed.
#[derive(Debug)]
pub struct GateRun {
    pub verdict: Verdict,
    pub notes: String,
}

/// Runs the gate under the variables CI and `make docs-reanchor` set, read
/// through `env`. `Err` on a variable that cannot be honoured.
pub fn gate(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Result<GateRun, String> {
    let mut scope = match env(CHANGED_ENV) {
        None => Scope::Strict,
        Some(list) => {
            let text = std::fs::read_to_string(&list)
                .map_err(|e| format!("{CHANGED_ENV}={list}: cannot read the changed paths: {e}"))?;
            Scope::for_changes(&text)
        }
    };
    let mut notes = String::new();
    if let Some(target) = env(REANCHOR_ENV).as_deref().and_then(ReanchorTarget::parse) {
        let base = env(REANCHOR_BASE_ENV).filter(|base| !base.trim().is_empty());
        let outcome = match base.as_deref() {
            Some(REANCHOR_BASE_MERGE) => {
                merge::reanchor_merge_in_progress(root).map_err(|e| e.to_string())
            }
            base => reanchor_corpus(root, &target, base),
        }
        .map_err(|e| format!("docs-reanchor: {e}"))?;
        notes = outcome.report();
        if let ReanchorTarget::Docs(docs) = target {
            scope = Scope::Files(docs);
        }
    }
    let verdict = Verdict::new(check_corpus(root), scope);
    if let Some(dir) = env(REPORT_DIR_ENV) {
        verdict
            .write_report(Path::new(&dir))
            .map_err(|e| format!("{REPORT_DIR_ENV}={dir}: {e}"))?;
    }
    Ok(GateRun { verdict, notes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::process::Command;

    fn repo() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src/sub")).unwrap();
        std::fs::write(root.join("src/a.rs"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(root.join("logo.png"), b"\x89PNG\r\n\x1a\n\0\0body").unwrap();
        tmp
    }

    fn reasons(doc: &str, root: &Path) -> Vec<String> {
        check_doc(doc, root).into_iter().map(|f| f.reason).collect()
    }

    #[test]
    fn a_line_of_a_secret_file_fails_even_through_a_symlink() {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        std::fs::write(root.join(".ssh/review-key"), "k1\nk2\nk3\n").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".ssh/review-key", root.join("key-view.txt")).unwrap();
        let mut paths = vec![".ssh/review-key"];
        if cfg!(unix) {
            paths.push("key-view.txt");
        }
        for path in paths {
            for cite in [
                format!("{path}:2"),
                format!("{path}:1-3"),
                format!("{path}:1-3#PRIVATE"),
            ] {
                let found = reasons(&format!("[src: file: {cite}]"), root);
                assert_eq!(found.len(), 1, "{cite}: {found:?}");
                assert!(found[0].contains("path:exists"), "{cite}: {found:?}");
            }
        }
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_secret_written_name_remains_secret_after_resolving_to_an_ordinary_name() {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".ssh")).unwrap();
        std::fs::write(root.join("settings-data"), "a=1\nb=2\nc=3\n").unwrap();
        std::os::unix::fs::symlink("settings-data", root.join(".env")).unwrap();
        std::os::unix::fs::symlink("../settings-data", root.join(".ssh/settings-view")).unwrap();
        std::os::unix::fs::symlink(".env", root.join("view.txt")).unwrap();
        for path in [".env", ".ssh/settings-view", "view.txt"] {
            for cite in [
                format!("{path}:2"),
                format!("{path}:1-3"),
                format!("{path}:1-3#PRIVATE"),
            ] {
                let found = reasons(&format!("[src: file: {cite}]"), root);
                assert_eq!(found.len(), 1, "{cite}: {found:?}");
                assert!(found[0].contains("path:exists"), "{cite}: {found:?}");
            }
        }
        assert!(reasons("[src: file: settings-data:2]", root).is_empty());
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn chain_directory_component_keeps_secret_names() {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("vault")).unwrap();
        std::fs::write(root.join("vault/review-key"), "k1\nk2\nk3\n").unwrap();
        std::os::unix::fs::symlink("vault", root.join(".ssh")).unwrap();
        std::os::unix::fs::symlink(".ssh", root.join("keys")).unwrap();
        for cite in [
            "keys/review-key:2",
            "keys/review-key:1-3",
            "keys/review-key:1-3#PRIVATE",
        ] {
            let found = reasons(&format!("[src: file: {cite}]"), root);
            assert_eq!(found.len(), 1, "{cite}: {found:?}");
            assert!(found[0].contains("path:exists"), "{cite}: {found:?}");
        }
    }

    #[test]
    fn resolving_citations_pass() {
        let tmp = repo();
        let doc = "A [src: file: src/a.rs:2] B `[src: file: src/a.rs:1-3]`\n\
                   C [src: file: logo.png] D [src: url: https://x.y] E [src: user: 2026-10-11: ok]\n";
        assert_eq!(check_doc(doc, tmp.path()), vec![]);
    }

    #[test]
    fn missing_file_out_of_bounds_and_lineless_fail() {
        let tmp = repo();
        let root = tmp.path();
        assert_eq!(
            reasons("[src: file: src/gone.rs:1]", root),
            ["file not found: src/gone.rs"]
        );
        assert_eq!(
            reasons("[src: file: src/a.rs:2-5]", root),
            ["line 5 beyond file length 3"]
        );
        assert_eq!(
            reasons("[src: file: src/a.rs]", root),
            ["no line: cite `path:line` or `path:start-end`"]
        );
    }

    #[test]
    fn the_last_line_passes_and_the_next_one_fails() {
        let tmp = repo();
        assert!(reasons("[src: file: src/a.rs:3]", tmp.path()).is_empty());
        // Line 4 is the empty line a Read tool shows after the final newline.
        assert!(reasons("[src: file: src/a.rs:3-4]", tmp.path()).is_empty());
        assert_eq!(reasons("[src: file: src/a.rs:4]", tmp.path()).len(), 1);
        assert_eq!(reasons("[src: file: src/a.rs:5]", tmp.path()).len(), 1);
    }

    #[test]
    fn directories_absolute_paths_escapes_and_bare_names_fail() {
        let tmp = repo();
        let root = tmp.path();
        assert_eq!(
            reasons("[src: file: src/sub:1]", root),
            ["not a file: src/sub"]
        );
        let abs = format!("[src: file: {}:1]", root.join("src/a.rs").display());
        assert_eq!(
            reasons(&abs, root),
            ["absolute path: cite it relative to the repo root"]
        );
        assert_eq!(
            reasons("[src: file: ../a.rs:1]", root),
            ["path leaves the repo root"]
        );
        // The runtime verifier walks for a unique basename; docs must not rely on it.
        assert_eq!(
            reasons("[src: file: a.rs:1]", root),
            ["file not found: a.rs"]
        );
    }

    #[test]
    fn a_backticked_citation_is_checked() {
        let tmp = repo();
        let failures = check_doc("x\n`[src: file: src/a.rs:9]`\n", tmp.path());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].line, 2);
    }

    #[test]
    fn fenced_blocks_and_placeholders_are_skipped() {
        let tmp = repo();
        let doc = "```md\n[src: file: src/gone.rs:1]\n```\n\
                   `[src: file: <path>:<line>]` [src: file: <path>:<start-end>]\n\
                   `[src: file: src/{a,b}.rs:1]` `[src: file: .../x.rs:1]` [src: file: <REAL_FILE>:1]\n";
        assert_eq!(check_doc(doc, tmp.path()), vec![]);
    }

    #[test]
    fn failures_carry_the_doc_line_and_the_marker() {
        let tmp = repo();
        let doc = "intro\n\n```\ncode\n```\nsee [src:\nfile: src/a.rs:7] and `x`\n";
        let failures = check_doc(doc, tmp.path());
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].line, 6);
        assert_eq!(failures[0].citation, "file: src/a.rs:7");
        let text = report(&[(PathBuf::from("docs/x.md"), failures[0].clone())]);
        assert_eq!(
            text,
            "docs/x.md:6  [src: file: src/a.rs:7]  line 7 beyond file length 3\n"
        );
    }

    #[test]
    fn corpus_names_use_git_separators_without_changing_unix_file_names() {
        let relative = Path::new(r"backend/docs\guide\été.md");
        // Path equality on Windows would accept either separator.
        assert_eq!(
            corpus_name(relative, true).to_str(),
            Some("backend/docs/guide/été.md")
        );
        assert_eq!(
            corpus_name(relative, false).as_os_str(),
            relative.as_os_str()
        );
    }

    #[test]
    fn the_corpus_walk_skips_release_notes() {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("docs/releases")).unwrap();
        std::fs::create_dir_all(root.join("backend/docs/conventions")).unwrap();
        std::fs::write(root.join("docs/releases/0.1.md"), "[src: file: gone.rs:1]").unwrap();
        std::fs::write(root.join("docs/a.md"), "[src: file: src/a.rs:1]").unwrap();
        std::fs::write(
            root.join("backend/docs/conventions/b.md"),
            "ok\n[src: file: src/gone.rs:1]",
        )
        .unwrap();
        let failures = check_corpus(root);
        assert_eq!(failures.len(), 1);
        assert_eq!(
            failures[0].0.to_str(),
            Some("backend/docs/conventions/b.md")
        );
        assert_eq!(failures[0].1.line, 2);
    }

    #[test]
    fn an_anchor_inside_the_range_passes() {
        let tmp = repo();
        let doc = "[src: file: src/a.rs:1-2#two] `[src: file: src/a.rs:3#three]`";
        assert_eq!(check_doc(doc, tmp.path()), vec![]);
    }

    #[test]
    fn a_moved_anchor_fails_with_the_new_range() {
        let tmp = repo();
        let root = tmp.path();
        std::fs::write(root.join("src/u.rs"), "a\nb\nc\nd\nfn moved() {}\nf\n").unwrap();
        // A symbol that occurs once: the span keeps its length from it.
        assert_eq!(
            reasons("[src: file: src/u.rs:1-2#moved]", root),
            ["symbol `moved` not in lines 1-2; it is defined at line 5 — try `src/u.rs:5-6#moved`"]
        );
        assert_eq!(
            reasons("[src: file: src/u.rs:6#moved]", root),
            ["symbol `moved` not in line 6; it is defined at line 5 — try `src/u.rs:5#moved`"]
        );
        // Clamped to the file's last line.
        assert_eq!(
            reasons("[src: file: src/u.rs:1-3#moved]", root),
            ["symbol `moved` not in lines 1-3; it is defined at line 5 — try `src/u.rs:5-6#moved`"]
        );
    }

    /// KT-1688: the hint named the top of the attributes, a line the cited
    /// single line then still did not hold the definition at.
    #[test]
    fn the_hint_for_a_single_line_citation_holds_the_symbols_real_line() {
        let tmp = repo();
        let root = tmp.path();
        let mut file = "x\n".repeat(13);
        file.push_str("/// Docs.\n#[tokio::test]\nasync fn media_ok() {}\nz\n");
        std::fs::write(root.join("src/k.rs"), file).unwrap();
        let doc = "[src: file: src/k.rs:14#media_ok]";
        assert_eq!(
            reasons(doc, root),
            ["symbol `media_ok` not in line 14; it is defined at line 16 — try `src/k.rs:14-16#media_ok`"]
        );
        // What the hint says is what the re-anchor writes, and it resolves.
        let (new, _) = reanchor(root, "docs/k.md", &format!("{doc}\n"));
        assert_eq!(new, "[src: file: src/k.rs:14-16#media_ok]\n");
        assert_eq!(check_doc(&new, root), vec![]);
    }

    /// KT-1687: `lib.rs:288 -> 289 #lease_orphaned` and `setup.rs:896 -> 902
    /// #set_agent_tools` were bounced for a 1- and a 6-line move; the hint names
    /// the line the symbol is on and the re-anchor writes exactly that.
    #[test]
    fn a_symbol_that_moved_a_few_lines_is_named_at_its_real_line() {
        let tmp = repo();
        let root = tmp.path();
        for (name, cited, real, symbol) in [
            ("lib", 288, 289, "lease_orphaned"),
            ("setup", 896, 902, "set_agent_tools"),
        ] {
            let mut file = "x\n".repeat(real - 1);
            file.push_str(&format!("pub fn {symbol}() {{}}\nz\n"));
            std::fs::write(root.join(format!("src/{name}.rs")), file).unwrap();
            let doc = format!("[src: file: src/{name}.rs:{cited}#{symbol}]");
            assert_eq!(
                reasons(&doc, root),
                [format!(
                    "symbol `{symbol}` not in line {cited}; it is defined at line {real} — try `src/{name}.rs:{real}#{symbol}`"
                )]
            );
            let (new, outcome) = reanchor(root, "docs/m.md", &format!("{doc}\n"));
            assert_eq!(new, format!("[src: file: src/{name}.rs:{real}#{symbol}]\n"));
            assert_eq!(outcome.rewritten.len(), 1);
            assert_eq!(check_doc(&new, root), vec![]);
        }
    }

    #[test]
    fn a_unique_definition_is_re_anchored_however_far_it_moved() {
        let tmp = repo();
        let root = tmp.path();
        let mut file = "x\n".repeat(60);
        file.push_str("pub fn far() {}\nfar();\nz\n");
        std::fs::write(root.join("src/f.rs"), file).unwrap();
        // The call site is not where `far` belongs: the definition is.
        assert_eq!(
            reasons("[src: file: src/f.rs:5-6#far]", root),
            ["symbol `far` not in lines 5-6; it is defined at line 61 — try `src/f.rs:61-62#far`"]
        );
        let (new, outcome) = reanchor(root, "docs/f.md", "[src: file: src/f.rs:5-6#far]\n");
        assert_eq!(new, "[src: file: src/f.rs:61-62#far]\n");
        assert_eq!(outcome.rewritten.len(), 1);
        assert!(check_corpus(root).is_empty());
    }

    /// KT-1684: `Dashboard.tsx` shrank to 1223 lines and `<Outlet` sits once at
    /// 1214, while the doc still cites 1241-1244: past the end of the file.
    fn shrunk_dashboard(root: &Path, outlets: &[usize]) {
        let mut lines: Vec<String> = (1..=1223).map(|n| format!("const v{n} = {n};")).collect();
        for at in outlets {
            lines[at - 1] = "      <Outlet />".to_string();
        }
        std::fs::write(root.join("src/Dashboard.tsx"), lines.join("\n") + "\n").unwrap();
    }

    const OUTLET_DOC: &str = "[src: file: src/Dashboard.tsx:1241-1244#Outlet]\n";

    #[test]
    fn a_range_beyond_the_file_is_placed_by_the_symbol_defined_once() {
        let tmp = repo();
        let root = tmp.path();
        shrunk_dashboard(root, &[1214]);
        let failures = check_doc(OUTLET_DOC, root);
        assert_eq!(failures.len(), 1);
        assert_eq!(
            failures[0].reason,
            "line 1241 beyond file length 1223; symbol `Outlet` not in lines 1241-1244; \
             it appears at line 1214 — try `src/Dashboard.tsx:1214-1217#Outlet`"
        );
        assert_eq!(
            failures[0].moved.as_ref().and_then(MovedAnchor::placement),
            Some((1214, 1217))
        );
        let (new, outcome) = reanchor(root, "docs/ui.md", OUTLET_DOC);
        assert_eq!(new, "[src: file: src/Dashboard.tsx:1214-1217#Outlet]\n");
        assert_eq!(outcome.rewritten.len(), 1);
        assert!(check_corpus(root).is_empty());
    }

    #[test]
    fn a_range_beyond_the_file_with_the_symbol_on_several_lines_is_not_guessed() {
        let tmp = repo();
        let root = tmp.path();
        shrunk_dashboard(root, &[1214, 1220]);
        let failures = check_doc(OUTLET_DOC, root);
        assert!(
            failures[0]
                .reason
                .ends_with("ambiguous: pick by hand among lines 1214, 1220"),
            "{}",
            failures[0].reason
        );
        let (new, outcome) = reanchor(root, "docs/ui.md", OUTLET_DOC);
        assert_eq!(new, OUTLET_DOC);
        assert!(outcome.rewritten.is_empty());
        assert_eq!(outcome.ambiguous.len(), 1);
    }

    #[test]
    fn a_range_beyond_the_file_without_the_symbol_stays_a_plain_failure() {
        let tmp = repo();
        let root = tmp.path();
        shrunk_dashboard(root, &[]);
        let failures = check_doc(OUTLET_DOC, root);
        assert!(failures[0].moved.is_none());
        assert!(
            failures[0]
                .reason
                .starts_with("line 1241 beyond file length 1223; symbol `Outlet`"),
            "{}",
            failures[0].reason
        );
        // Without an anchor the bounds message is untouched.
        assert_eq!(
            reasons("[src: file: src/Dashboard.tsx:1241-1244]", root),
            ["line 1241 beyond file length 1223"]
        );
    }

    #[test]
    fn two_definitions_are_ambiguous_and_both_lines_are_listed() {
        let tmp = repo();
        let root = tmp.path();
        let mut file = "x\n".repeat(30);
        file.push_str("fn twin() {}\n");
        file.push_str(&"y\n".repeat(40));
        file.push_str("fn twin() {}\n");
        std::fs::write(root.join("src/t.rs"), file).unwrap();
        let found = reasons("[src: file: src/t.rs:2#twin]", root);
        assert_eq!(
            found,
            ["symbol `twin` not in line 2; it is defined at lines 31, 72 — ambiguous: pick by hand among lines 31, 72"]
        );
        let (new, outcome) = reanchor(root, "docs/t.md", "[src: file: src/t.rs:2#twin]\n");
        assert_eq!(new, "[src: file: src/t.rs:2#twin]\n");
        assert!(outcome.rewritten.is_empty());
    }

    #[test]
    fn a_repeated_moved_anchor_lists_every_candidate_without_a_suggestion() {
        let tmp = repo();
        let root = tmp.path();
        let text = "x\nmoved\nmoved\nmoved\ny\nmoved\nmoved\nmoved\nmoved\n";
        std::fs::write(root.join("src/m.rs"), text).unwrap();
        let reasons = reasons("[src: file: src/m.rs:1#moved]", root);
        assert_eq!(
            reasons,
            ["symbol `moved` not in line 1; it appears at lines 2, 3, 4, 6, 7 — ambiguous: pick by hand among lines 2, 3, 4, 6, 7, 8, 9"]
        );
        assert!(!reasons[0].contains("try"));
    }

    #[test]
    fn a_call_cannot_hide_a_moved_definition() {
        let tmp = repo();
        let root = tmp.path();
        let doc = "[src: file: src/d.rs:1#step]";
        std::fs::write(root.join("src/d.rs"), "fn step() {}\n").unwrap();
        assert!(check_doc(doc, root).is_empty());
        std::fs::write(
            root.join("src/d.rs"),
            "fn run() { step(); }\n// step\nfn step() {}\n",
        )
        .unwrap();
        assert_eq!(check_doc(doc, root).len(), 1);
        assert_eq!(check_doc("[src: file: src/d.rs:2#step]", root).len(), 1);
        let (new, outcome) = reanchor(root, "docs/a.md", doc);
        // The range opens with the comment and includes the definition.
        assert_eq!(new, "[src: file: src/d.rs:2-3#step]");
        assert_eq!(outcome.rewritten.len(), 1);
        assert!(check_corpus(root).is_empty());
    }

    #[test]
    fn a_definition_anchor_must_open_its_range_and_reanchor_proposes_that_range() {
        let tmp = repo();
        let root = tmp.path();
        let mut file = "x\n".repeat(12);
        file.push_str("/// Docs.\n#[inline]\nfn run() {\n    step();\n}\nfn step() {}\nz\n");
        std::fs::write(root.join("src/d.rs"), file).unwrap();
        // The doc comment and the attribute open the range; so do up to 5
        // sibling lines above them.
        for ok in ["13-17", "14-17", "15", "15-17", "8-17"] {
            let doc = format!("[src: file: src/d.rs:{ok}#run]");
            assert_eq!(check_doc(&doc, root), vec![], "{ok}");
        }
        // A deliberate call site stays citable while the file defines `step`.
        assert_eq!(
            check_doc("[src: file: src/d.rs:15-17#step@use]", root),
            vec![]
        );
        assert_eq!(check_doc("[src: file: src/d.rs:1#step@use]", root).len(), 1);
        // The definition sits well inside the range.
        assert_eq!(
            reasons("[src: file: src/d.rs:1-17#run]", root),
            ["symbol `run` is defined at line 15, not at the start of lines 1-17: a definition anchor must start the range — try `src/d.rs:13-19#run`"]
        );
        assert_eq!(reasons("[src: file: src/d.rs:7-17#run]", root).len(), 1);
        // The range holds neither the definition nor a call.
        assert_eq!(
            reasons("[src: file: src/d.rs:1#run]", root),
            ["symbol `run` not in line 1; it is defined at line 15 — try `src/d.rs:13-15#run`"]
        );
        let (new, outcome) = reanchor(
            root,
            "docs/a.md",
            "[src: file: src/d.rs:1-3#run] `[src: file: src/d.rs:1-17#run]`\n",
        );
        assert_eq!(
            new,
            "[src: file: src/d.rs:13-15#run] `[src: file: src/d.rs:13-19#run]`\n"
        );
        assert_eq!(outcome.rewritten.len(), 2);
        assert!(check_corpus(root).is_empty());
    }

    #[test]
    fn a_vanished_anchor_fails_without_a_suggestion() {
        let tmp = repo();
        assert_eq!(
            reasons("[src: file: src/a.rs:1-3#gone]", tmp.path()),
            ["symbol `gone` not in lines 1-3, nor anywhere in the file — rewrite the claim or cite where it lives"]
        );
    }

    /// The CI check and the runtime verifier (and so the badge) share the
    /// anchor rule: no tolerance window on either side of the range.
    #[test]
    fn the_ci_check_and_the_runtime_verifier_apply_one_anchor_rule() {
        use crate::core::anti_halluc::verify_source_marker;
        let tmp = repo();
        let root = tmp.path();
        let mut file = "a\n".repeat(8);
        file.push_str("fn edge() {}\nd\ne\n");
        std::fs::write(root.join("src/w.rs"), file).unwrap();
        for (citation, holds) in [
            ("file: src/w.rs:9#edge", true),
            ("file: src/w.rs:9-11#edge", true),
            // The sibling allowance: 5 lines above the definition.
            ("file: src/w.rs:4-11#edge", true),
            // Past it the definition is merely inside the range.
            ("file: src/w.rs:3-11#edge", false),
            ("file: src/w.rs:1-9#edge", false),
            ("file: src/w.rs:8#edge", false),
            ("file: src/w.rs:10-11#edge", false),
            ("file: src/w.rs:1-8#edge", false),
        ] {
            let ci = check_doc(&format!("[src: {citation}]"), root).is_empty();
            let runtime =
                verify_source_marker(citation, Some(root)).status == SourceStatus::Verified;
            assert_eq!((ci, runtime), (holds, holds), "{citation}");
        }
    }

    fn broken_repo() -> tempfile::TempDir {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("docs/sub")).unwrap();
        std::fs::create_dir_all(root.join("backend/docs")).unwrap();
        std::fs::write(root.join("docs/a.md"), "ok\n[src: file: src/a.rs:9]\n").unwrap();
        std::fs::write(root.join("docs/sub/b.md"), "[src: file: src/a.rs:1]\n").unwrap();
        std::fs::write(
            root.join("backend/docs/c.md"),
            "[src: file: src/gone.rs:1]\n",
        )
        .unwrap();
        tmp
    }

    fn run_gate(root: &Path, vars: &[(&str, String)]) -> Result<GateRun, String> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        gate(root, &|name: &str| vars.get(name).cloned())
    }

    fn changed(root: &Path, paths: &str) -> (&'static str, String) {
        let list = root.join("changed.txt");
        std::fs::write(&list, paths).unwrap();
        (CHANGED_ENV, list.display().to_string())
    }

    #[test]
    fn the_scope_follows_the_paths_a_pull_request_changes() {
        assert_eq!(
            Scope::for_changes("backend/src/agents/runner.rs\n"),
            Scope::Warn
        );
        assert_eq!(Scope::for_changes(""), Scope::Warn);
        // Release notes and non-Markdown files under docs are not read.
        assert_eq!(
            Scope::for_changes("docs/releases/0.15.0.md\ndocs/img.png\ndocsy/x.md\n"),
            Scope::Warn
        );
        assert_eq!(
            Scope::for_changes("src/x.rs\n docs/a.md \nbackend/docs/c.md\n\n"),
            Scope::Files(
                [
                    PathBuf::from("docs/a.md"),
                    PathBuf::from("backend/docs/c.md")
                ]
                .into_iter()
                .collect()
            )
        );
        assert_eq!(
            Scope::for_changes("docs/été.md\n"),
            Scope::Files([PathBuf::from("docs/été.md")].into_iter().collect())
        );
        // A release bumps VERSION: every doc is checked.
        assert_eq!(Scope::for_changes("VERSION\ndocs/a.md\n"), Scope::Strict);
        assert!(!is_checked_doc("backend/docsx/a.md"));
        assert!(is_checked_doc("backend/docs/a/b.md"));
    }

    #[test]
    fn a_code_only_pull_request_counts_warnings_and_never_fails() {
        let tmp = broken_repo();
        let root = tmp.path();
        let dir = root.join("report");
        let run = run_gate(
            root,
            &[
                changed(root, "backend/src/agents/runner.rs\n"),
                (REPORT_DIR_ENV, dir.display().to_string()),
            ],
        )
        .unwrap();
        assert_eq!(run.verdict.scope, Scope::Warn);
        assert!(run.verdict.blocking.is_empty());
        assert_eq!(run.verdict.warnings.len(), 2);
        let annotations = std::fs::read_to_string(dir.join("annotations.txt")).unwrap();
        assert_eq!(annotations.lines().count(), 2);
        assert!(annotations.starts_with(
            "::warning file=backend/docs/c.md,line=1,title=Doc citation::[src: file: src/gone.rs:1] file not found: src/gone.rs\n"
        ), "{annotations}");
        assert!(!annotations.contains("::error"));
        let summary = std::fs::read_to_string(dir.join("summary.md")).unwrap();
        assert!(
            summary.contains("**2** unresolved: 0 blocking, 2 warning(s)"),
            "{summary}"
        );
        assert!(summary.contains("Repair: `make docs-reanchor`"));
    }

    #[test]
    fn a_docs_pull_request_blocks_only_on_the_docs_it_changes() {
        let tmp = broken_repo();
        let root = tmp.path();
        let run = run_gate(root, &[changed(root, "docs/a.md\ndocs/sub/b.md\n")]).unwrap();
        assert_eq!(run.verdict.blocking.len(), 1);
        assert_eq!(run.verdict.blocking[0].0, PathBuf::from("docs/a.md"));
        assert_eq!(run.verdict.warnings.len(), 1);
        let message = run.verdict.failure_message();
        assert!(
            message.starts_with("1 doc citation(s) do not resolve (strict on the 2 doc(s)"),
            "{message}"
        );
        assert!(message.contains("docs/a.md:2  [src: file: src/a.rs:9]"));
        assert!(
            message.contains("`make docs-reanchor DOCS=\"docs/a.md\"`"),
            "{message}"
        );
        assert!(message.contains("1 more outside the scope (warnings):\nbackend/docs/c.md:1"));
        let annotations = run.verdict.annotations();
        assert!(
            annotations.starts_with("::error file=docs/a.md,line=2,"),
            "{annotations}"
        );
        // A clean touched doc does not block on another doc's drift.
        let run = run_gate(root, &[changed(root, "docs/sub/b.md\n")]).unwrap();
        assert!(run.verdict.blocking.is_empty());
        assert_eq!(run.verdict.warnings.len(), 2);
    }

    #[test]
    fn local_release_and_manual_runs_are_strict() {
        let tmp = broken_repo();
        let root = tmp.path();
        let run = run_gate(root, &[]).unwrap();
        assert_eq!(run.verdict.scope, Scope::Strict);
        assert_eq!(run.verdict.blocking.len(), 2);
        assert!(run
            .verdict
            .failure_message()
            .contains("Repair: `make docs-reanchor` "));
        let run = run_gate(root, &[changed(root, "VERSION\nCHANGELOG.md\n")]).unwrap();
        assert_eq!(run.verdict.blocking.len(), 2);
        // A list CI meant to pass but cannot be read never degrades to a warning.
        let missing = root.join("nope.txt").display().to_string();
        let err = run_gate(root, &[(CHANGED_ENV, missing)]).unwrap_err();
        assert!(err.contains("cannot read the changed paths"), "{err}");
    }

    #[test]
    fn workflow_command_values_are_escaped() {
        let failure = DocCitationFailure {
            line: 3,
            citation: "file: a,b.rs:1".into(),
            reason: "50% gone\nnext".into(),
            moved: None,
        };
        let verdict = Verdict::new(vec![(PathBuf::from("docs/x:y.md"), failure)], Scope::Strict);
        assert_eq!(
            verdict.annotations(),
            "::error file=docs/x%3Ay.md,line=3,title=Doc citation::[src: file: a,b.rs:1] 50%25 gone%0Anext\n"
        );
        let clean = Verdict::new(vec![], Scope::Warn);
        assert_eq!(
            clean.summary(),
            "### Doc citations\n\nEvery doc citation resolves.\n"
        );
        assert_eq!(clean.annotations(), "");
    }

    /// Code where `once` sits on line 6 only and `twice` defined on lines 2 and 9.
    fn moved_repo() -> tempfile::TempDir {
        let tmp = repo();
        std::fs::create_dir_all(tmp.path().join("docs")).unwrap();
        std::fs::write(
            tmp.path().join("src/m.rs"),
            "a\nfn twice() {}\nc\nd\ne\nfn once() {}\ng\nh\nfn twice() {}\n",
        )
        .unwrap();
        tmp
    }

    fn reanchor(root: &Path, doc: &str, text: &str) -> (String, ReanchorOutcome) {
        let path = root.join(doc);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        let outcome = reanchor_corpus(root, &ReanchorTarget::All, None).unwrap();
        (std::fs::read_to_string(&path).unwrap(), outcome)
    }

    fn git(root: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn git_commit(root: &Path, message: &str, paths: &[&str]) {
        let mut add = vec!["add", "--"];
        add.extend_from_slice(paths);
        git(root, &add);
        git(
            root,
            &[
                "-c",
                "user.name=Kronn Test",
                "-c",
                "user.email=kronn@example.invalid",
                "commit",
                "-m",
                message,
            ],
        );
    }

    fn repeated_anchor_git_repo(change_endpoint: bool) -> tempfile::TempDir {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("src/m.rs"),
            "fn target() {}\n\nfn helper() {}\nfn target() {\n    let first = 1;\n    let second = 2;\n}\n",
        )
        .unwrap();
        std::fs::write(
            root.join("docs/a.md"),
            "Target [src: file: src/m.rs:4-7#target].\n",
        )
        .unwrap();
        git(root, &["init", "-b", "main"]);
        git_commit(root, "baseline", &["src/m.rs", "docs/a.md"]);
        git(root, &["switch", "-c", "feature"]);

        let mut moved = String::from("fn target() {}\n\nfn helper() {}\n");
        for index in 0..60 {
            moved.push_str(&format!("let inserted_{index} = {index};\n"));
        }
        moved.push_str(if change_endpoint {
            "pub fn target() {\n"
        } else {
            "fn target() {\n"
        });
        moved.push_str("    let first = 1;\n    let second = 2;\n}\n");
        std::fs::write(root.join("src/m.rs"), moved).unwrap();
        git_commit(root, "move target", &["src/m.rs"]);
        tmp
    }

    #[test]
    fn reanchoring_moves_a_unique_symbol_keeping_the_span_and_the_anchor() {
        let tmp = moved_repo();
        let root = tmp.path();
        let text =
            "Intro.\nSee [src: file: src/m.rs:1-2#once] and `[src: file: src/m.rs:3#once]`.\n";
        let (new, outcome) = reanchor(root, "docs/a.md", text);
        assert_eq!(
            new,
            "Intro.\nSee [src: file: src/m.rs:6-7#once] and `[src: file: src/m.rs:6#once]`.\n"
        );
        assert_eq!(outcome.rewritten.len(), 2);
        assert_eq!(
            outcome.rewritten[0],
            (
                PathBuf::from("docs/a.md"),
                2,
                "file: src/m.rs:1-2#once".into(),
                "file: src/m.rs:6-7#once".into()
            )
        );
        assert!(check_corpus(root).is_empty());
        // Clamped to the last line; spacing around the spec is kept.
        let (new, _) = reanchor(root, "docs/b.md", "[src: file: src/m.rs: 1-5 #once]\n");
        assert_eq!(new, "[src: file: src/m.rs: 6-9 #once]\n");
    }

    #[test]
    fn reanchoring_edits_the_failing_marker_not_an_earlier_copy_of_its_text() {
        let tmp = moved_repo();
        let root = tmp.path();
        let text = "é `file: src/m.rs:1#once` [src: file: src/m.rs:1#onceX] [src: file: src/m.rs:1#once]\n";
        let (new, outcome) = reanchor(root, "docs/a.md", text);
        assert_eq!(
            new,
            "é `file: src/m.rs:1#once` [src: file: src/m.rs:1#onceX] [src: file: src/m.rs:6#once]\n"
        );
        assert_eq!(outcome.rewritten.len(), 1);
        assert_eq!(marker_inner_at("[SRC: a] [src:  a ]", "a"), Some(6));
        assert_eq!(marker_inner_at("a [src: ab]", "a"), None);
    }

    #[test]
    fn reanchoring_lists_the_candidates_of_a_repeated_symbol_and_rewrites_nothing() {
        let tmp = moved_repo();
        let root = tmp.path();
        let text = "[src: file: src/m.rs:4-5#twice]\n";
        let (new, outcome) = reanchor(root, "docs/a.md", text);
        assert_eq!(new, text);
        assert!(outcome.rewritten.is_empty());
        assert_eq!(
            outcome.ambiguous,
            vec![(
                PathBuf::from("docs/a.md"),
                1,
                "file: src/m.rs:4-5#twice".into(),
                vec![2, 9]
            )]
        );
        assert!(outcome
            .report()
            .contains("the symbol occurs at lines 2, 9: pick one by hand"));
        // The strict check still fails on it.
        assert_eq!(check_corpus(root).len(), 1);
    }

    #[test]
    fn reanchoring_uses_the_diff_to_settle_a_repeated_symbol() {
        let tmp = repeated_anchor_git_repo(false);
        let root = tmp.path();
        let run = run_gate(
            root,
            &[
                (REANCHOR_ENV, "all".into()),
                (REANCHOR_BASE_ENV, "main".into()),
            ],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("docs/a.md")).unwrap(),
            "Target [src: file: src/m.rs:64-67#target].\n"
        );
        assert!(
            run.notes.contains("1 rewritten, 0 ambiguous"),
            "{}",
            run.notes
        );
        assert!(run.verdict.blocking.is_empty());
    }

    #[test]
    fn reanchoring_keeps_changed_hunk_endpoints_ambiguous() {
        let tmp = repeated_anchor_git_repo(true);
        let root = tmp.path();
        let original = std::fs::read_to_string(root.join("docs/a.md")).unwrap();
        let run = run_gate(
            root,
            &[
                (REANCHOR_ENV, "all".into()),
                (REANCHOR_BASE_ENV, "main".into()),
            ],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("docs/a.md")).unwrap(),
            original
        );
        assert!(
            run.notes.contains("0 rewritten, 1 ambiguous"),
            "{}",
            run.notes
        );
        assert!(
            run.notes
                .contains("the symbol occurs at lines 1, 64: pick one by hand"),
            "{}",
            run.notes
        );
        assert_eq!(run.verdict.blocking.len(), 1);
    }

    #[test]
    fn reanchoring_places_a_range_beyond_the_file_end_by_its_unique_symbol() {
        let tmp = moved_repo();
        let root = tmp.path();
        // `once` is defined on line 6 only; the cited lines are past the
        // 9-line file. A single line and a range both land on the definition.
        let text = "[src: file: src/m.rs:20#once] `[src: file: src/m.rs:20-22#once]`\n";
        let (new, outcome) = reanchor(root, "docs/a.md", text);
        assert_eq!(
            new,
            "[src: file: src/m.rs:6#once] `[src: file: src/m.rs:6-8#once]`\n"
        );
        assert_eq!(outcome.rewritten.len(), 2);
        assert!(outcome.ambiguous.is_empty());
        assert!(check_corpus(root).is_empty());
    }

    #[test]
    fn reanchoring_lists_a_range_beyond_the_file_end_whose_symbol_is_repeated() {
        let tmp = moved_repo();
        let root = tmp.path();
        // `twice` is defined on lines 2 and 9: no guess, listed, text kept.
        let text = "[src: file: src/m.rs:20#twice]\n";
        let (new, outcome) = reanchor(root, "docs/a.md", text);
        assert_eq!(new, text);
        assert!(outcome.rewritten.is_empty());
        assert_eq!(outcome.ambiguous.len(), 1);
        assert_eq!(outcome.ambiguous[0].3, vec![2, 9]);
        assert_eq!(check_corpus(root).len(), 1);
    }

    #[test]
    fn reanchoring_never_touches_other_failures_or_files_outside_the_docs() {
        let tmp = moved_repo();
        let root = tmp.path();
        // Past the end of the 9-line file: only a symbol defined once places it
        // (see the positive test above), so an absent one and a line-only
        // range stay untouched and unlisted.
        let text = "[src: file: src/gone.rs:1#once]\n\
                    [src: file: src/m.rs:20#vanished] [src: file: src/m.rs:20-22]\n\
                    [src: file: src/m.rs] [src: file: src/m.rs:1#vanished] [src: file: src/m.rs:1-2]\n";
        let (new, outcome) = reanchor(root, "docs/a.md", text);
        assert_eq!(new, text);
        assert_eq!(outcome, ReanchorOutcome::default());
        // Release notes, root Markdown and a split marker stay as they are.
        let moved = "[src: file: src/m.rs:1#once]\n";
        for doc in ["docs/releases/0.1.md", "README.md", "backend/src/x.md"] {
            let (new, _) = reanchor(root, doc, moved);
            assert_eq!(new, moved, "{doc}");
        }
        let split = "see [src:\nfile: src/m.rs:1#once]\n";
        let (new, outcome) = reanchor(root, "docs/c.md", split);
        assert_eq!(new, split);
        assert_eq!(outcome.skipped.len(), 1);
    }

    #[test]
    fn a_targeted_reanchor_rewrites_only_the_listed_docs_and_scopes_the_check() {
        let tmp = moved_repo();
        let root = tmp.path();
        let moved = "[src: file: src/m.rs:1#once]\n";
        std::fs::write(root.join("docs/a.md"), moved).unwrap();
        std::fs::write(root.join("docs/b.md"), moved).unwrap();
        let run = run_gate(root, &[(REANCHOR_ENV, "docs/a.md docs/nope.md".into())]).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("docs/a.md")).unwrap(),
            "[src: file: src/m.rs:6#once]\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("docs/b.md")).unwrap(),
            moved
        );
        assert!(
            run.notes.contains("not a checked doc: docs/nope.md"),
            "{}",
            run.notes
        );
        assert!(run.verdict.blocking.is_empty());
        assert_eq!(run.verdict.warnings.len(), 1);
        assert_eq!(ReanchorTarget::parse("  "), None);
        assert_eq!(ReanchorTarget::parse("1"), Some(ReanchorTarget::All));
    }

    #[test]
    fn a_unique_definition_and_a_legacy_use_survive_the_same_gate() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("a.rs");
        std::fs::write(&file, "fn run() {}\nrun();\n").unwrap();
        let stable = "[src: file: a.rs#run]";
        assert!(check_doc(&format!("{stable} [src: file: a.rs:2#run@use]"), root).is_empty());
        std::fs::write(&file, "\nfn run() {}\nrun();\n").unwrap();
        assert!(check_doc(stable, root).is_empty());
        std::fs::write(&file, "fn run() {}\nfn run() {}\n").unwrap();
        let failures = check_doc(stable, root);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].reason.contains("[1, 2]"));
        assert!(failures[0].moved.is_none());
        assert!(!check_doc("[src: file: a.rs#missing]", root).is_empty());
        assert!(!check_doc("[src: file: a.rs#run@use]", root).is_empty());
    }

    /// The gate itself: every citation in the repo's docs resolves. CI sets
    /// the scope variables; `make docs-reanchor` sets the re-anchor one.
    #[test]
    fn docs_citations_resolve_in_the_repo() {
        let root = Path::new(crate::BACKEND_DIR).parent().unwrap();
        let run =
            gate(root, &|name: &str| std::env::var(name).ok()).unwrap_or_else(|e| panic!("{e}"));
        if run.verdict.blocking.is_empty() {
            eprint!("{}", run.notes);
            if !run.verdict.warnings.is_empty() {
                eprint!("{}", run.verdict.summary());
            }
        }
        assert!(
            run.verdict.blocking.is_empty(),
            "{}{}",
            run.notes,
            run.verdict.failure_message()
        );
    }

    // KT-2565: a second run must start from where the first anchored, not from
    // the release base. The second `target` is cited, so only the diff settles it.
    fn target_source(top: usize, mid: usize) -> String {
        let mut text = String::new();
        for i in 0..top {
            text.push_str(&format!("let top_{i} = {i};\n"));
        }
        text.push_str("fn target() {}\n\nfn helper() {}\n");
        for i in 0..mid {
            text.push_str(&format!("let mid_{i} = {i};\n"));
        }
        text.push_str("fn target() {\n    let first = 1;\n    let second = 2;\n}\n");
        text
    }

    const MSG_ENV: [&str; 4] = [
        "-c",
        "user.name=Kronn Test",
        "-c",
        "user.email=kronn@example.invalid",
    ];

    fn git_as_test(root: &Path, args: &[&str]) {
        let mut all = MSG_ENV.to_vec();
        all.extend_from_slice(args);
        git(root, &all);
    }

    fn rev(root: &Path, name: &str) -> String {
        let out = Command::new("git")
            .args(["rev-parse", name])
            .current_dir(root)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write_source(root: &Path, top: usize, mid: usize) {
        std::fs::write(root.join("src/m.rs"), target_source(top, mid)).unwrap();
    }

    /// Re-anchors `docs` (space-separated) against `base` and commits the docs.
    fn anchor_docs(root: &Path, docs: &str, base: &str) -> String {
        let run = run_gate(
            root,
            &[
                (REANCHOR_ENV, docs.into()),
                (REANCHOR_BASE_ENV, base.into()),
            ],
        )
        .unwrap();
        let paths: Vec<&str> = if docs == "all" {
            vec!["docs"]
        } else {
            docs.split(' ').collect()
        };
        let mut add = vec!["add", "--"];
        add.extend_from_slice(&paths);
        git(root, &add);
        let _ = Command::new("git")
            .args(MSG_ENV)
            .args(["commit", "-q", "-m", "anchor"])
            .current_dir(root)
            .output();
        run.notes
    }

    fn cited(root: &Path, doc: &str) -> String {
        std::fs::read_to_string(root.join(doc)).unwrap()
    }

    /// `docs/a.md` (and `b.md`) cite the second `target` at 4-7 on `main`.
    fn anchored_repo() -> tempfile::TempDir {
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        write_source(root, 0, 0);
        for doc in ["a", "b"] {
            std::fs::write(
                root.join(format!("docs/{doc}.md")),
                "Target [src: file: src/m.rs:4-7#target].\n",
            )
            .unwrap();
        }
        git(root, &["init", "-b", "main"]);
        git_commit(root, "baseline", &["src/m.rs", "docs/a.md", "docs/b.md"]);
        git(root, &["switch", "-c", "feature"]);
        tmp
    }

    #[test]
    fn a_second_run_with_the_release_base_keeps_what_the_first_anchored_and_follows_the_next_move()
    {
        let tmp = anchored_repo();
        let root = tmp.path();
        write_source(root, 0, 60);
        git_commit(root, "move 1", &["src/m.rs"]);
        anchor_docs(root, "all", "main");
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:64-67#target].\n"
        );

        write_source(root, 10, 60);
        git_commit(root, "move 2", &["src/m.rs"]);
        let notes = anchor_docs(root, "all", "main");
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:74-77#target].\n"
        );
        assert_eq!(
            cited(root, "docs/b.md"),
            "Target [src: file: src/m.rs:74-77#target].\n"
        );
        assert!(notes.contains("2 rewritten"), "{notes}");

        // Nothing moved since: the run writes nothing.
        let notes = anchor_docs(root, "all", "main");
        assert!(notes.contains("0 rewritten"), "{notes}");
        assert_eq!(git_status(root), "");
    }

    fn git_status(root: &Path) -> String {
        let out = Command::new("git")
            .args(["status", "--porcelain", "--", "docs", "src/m.rs"])
            .current_dir(root)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn a_run_limited_to_some_docs_leaves_the_others_to_their_own_coordinates() {
        let tmp = anchored_repo();
        let root = tmp.path();
        write_source(root, 0, 60);
        git_commit(root, "move 1", &["src/m.rs"]);
        anchor_docs(root, "docs/a.md", "main");
        assert_eq!(
            cited(root, "docs/b.md"),
            "Target [src: file: src/m.rs:4-7#target].\n"
        );
        write_source(root, 10, 60);
        git_commit(root, "move 2", &["src/m.rs"]);

        // b.md was never anchored: the base maps it. a.md anchored at move 1.
        anchor_docs(root, "docs/b.md", "main");
        assert_eq!(
            cited(root, "docs/b.md"),
            "Target [src: file: src/m.rs:74-77#target].\n"
        );
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:64-67#target].\n"
        );
        anchor_docs(root, "docs/a.md", "main");
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:74-77#target].\n"
        );
    }

    #[test]
    fn a_run_after_a_merge_maps_from_the_last_anchor_not_the_merge_base() {
        let tmp = anchored_repo();
        let root = tmp.path();
        write_source(root, 0, 60);
        git_commit(root, "move 1", &["src/m.rs"]);
        anchor_docs(root, "all", "main");
        git(root, &["switch", "main"]);
        write_source(root, 5, 0);
        git_commit(root, "main moves", &["src/m.rs"]);
        git(root, &["switch", "feature"]);
        let base = rev(root, "main~1");
        git_as_test(root, &["merge", "--no-edit", "main"]);
        assert_eq!(
            std::fs::read_to_string(root.join("src/m.rs")).unwrap(),
            target_source(5, 60)
        );

        anchor_docs(root, "all", &base);
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:69-72#target].\n"
        );
    }

    #[test]
    fn a_run_after_a_rebase_with_the_stale_base_moves_each_citation_once() {
        let tmp = anchored_repo();
        let root = tmp.path();
        write_source(root, 0, 60);
        git_commit(root, "move 1", &["src/m.rs"]);
        git(root, &["switch", "main"]);
        write_source(root, 20, 0);
        git_commit(root, "main moves", &["src/m.rs"]);
        let stale = rev(root, "feature~1");
        git(root, &["switch", "feature"]);
        git_as_test(root, &["rebase", "main"]);
        anchor_docs(root, "all", &stale);
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:84-87#target].\n"
        );

        write_source(root, 35, 60);
        git_commit(root, "move 2", &["src/m.rs"]);
        anchor_docs(root, "all", &stale);
        assert_eq!(
            cited(root, "docs/a.md"),
            "Target [src: file: src/m.rs:99-102#target].\n"
        );
    }

    #[test]
    fn homonyms_in_between_commits_never_pull_the_citation_to_the_wrong_target() {
        for mid in [0, 60] {
            let tmp = anchored_repo();
            let root = tmp.path();
            write_source(root, 3, mid);
            git_commit(root, "move a", &["src/m.rs"]);
            write_source(root, 13, mid);
            git_commit(root, "move b", &["src/m.rs"]);
            anchor_docs(root, "all", "main");
            let want = format!(
                "Target [src: file: src/m.rs:{}-{}#target].\n",
                17 + mid,
                20 + mid
            );
            assert_eq!(cited(root, "docs/a.md"), want, "mid {mid}");
        }
    }

    #[test]
    fn a_prose_only_edit_of_the_citation_line_never_changes_which_range_is_followed() {
        let tmp = anchored_repo();
        let root = tmp.path();
        write_source(root, 0, 60);
        git_commit(root, "move 1", &["src/m.rs"]);
        anchor_docs(root, "all", "main");
        write_source(root, 10, 60);
        git_commit(root, "move 2", &["src/m.rs"]);
        std::fs::write(
            root.join("docs/a.md"),
            "Reworded target [src: file: src/m.rs:64-67#target].\n",
        )
        .unwrap();
        git_commit(root, "prose", &["docs/a.md"]);
        anchor_docs(root, "docs/a.md", "main");
        assert_eq!(
            cited(root, "docs/a.md"),
            "Reworded target [src: file: src/m.rs:74-77#target].\n"
        );
    }

    /// Both readings of the numbers name a `target`, but a different one.
    #[test]
    fn an_origin_and_a_base_reading_that_both_hold_but_differ_leave_the_citation_ambiguous() {
        fn blocks(from: usize, filler: usize) -> String {
            let mut text = "let pad = 0;\n".repeat(filler);
            for k in from..=6 {
                let body = format!("    let v{k} = {k};\n").repeat(6);
                text.push_str(&format!("fn target() {{\n{body}}}\n"));
            }
            text
        }
        let tmp = repo();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("src/m.rs"), blocks(1, 0)).unwrap();
        std::fs::write(
            root.join("docs/a.md"),
            "See [src: file: src/m.rs:9-16#target].\n",
        )
        .unwrap();
        git(root, &["init", "-b", "main"]);
        git_commit(root, "baseline", &["src/m.rs", "docs/a.md"]);
        git(root, &["switch", "-c", "feature"]);
        std::fs::write(root.join("src/m.rs"), blocks(2, 0)).unwrap();
        git_commit(root, "drop block 1", &["src/m.rs"]);
        let cite = "See [src: file: src/m.rs:17-24#target].\n";
        std::fs::write(root.join("docs/a.md"), cite).unwrap();
        git_commit(root, "re-cite", &["docs/a.md"]);
        std::fs::write(root.join("src/m.rs"), blocks(2, 6)).unwrap();
        git_commit(root, "pad", &["src/m.rs"]);

        let notes = anchor_docs(root, "docs/a.md", "main");
        assert!(notes.contains("0 rewritten, 1 ambiguous"), "{notes}");
        assert_eq!(cited(root, "docs/a.md"), cite);
    }
}
