//! The deterministic L0 scan of MCP servers and skills (KT-2257).
//!
//! Everything here is a pure function of the bytes it is given: no network,
//! no process, no model, no clock. The content it reads is written by whoever
//! published the server or the skill, so every loop is bounded by the input
//! size or by one of the limits below, and nothing indexes a string at an
//! offset it did not get from the string itself.
//!
//! The scan never says a subject is fine. With no finding it answers
//! `NoSignal`; whenever a limit kept it from reading everything it answers
//! `Unscanned` (or keeps the findings it has and marks the report incomplete).

use std::collections::BTreeSet;

use base64::Engine as _;
use sha2::{Digest, Sha256};

use crate::models::{
    PinnedTool, ScanFinding, ScanIncompleteReason, ScanReasonCode, ScanReport, ScanSeverity,
    ScanState, ToolDescriptionChange, ToolsDrift,
};

/// One located text larger than this is scanned up to the limit only.
pub const MAX_INPUT_BYTES: usize = 512 * 1024;
/// Everything one report reads, decoded layers included.
pub const MAX_TOTAL_BYTES: usize = 4 * 1024 * 1024;
/// Layers of base64 the scan opens before it gives up on what is inside.
pub const MAX_DECODE_DEPTH: u8 = 3;
pub const MAX_FINDINGS: usize = 200;
pub const MAX_PAYLOAD_CHARS: usize = 300;
/// JSON nesting the `tools/list` walk follows.
pub const MAX_JSON_DEPTH: usize = 64;
/// Files of one skill folder the scan reads.
pub const MAX_SKILL_FILES: usize = 200;

/// Addresses of one text checked against the endpoint rule.
pub const MAX_URLS: usize = 2000;
/// The beginning of a payload the redactor reads; a payload is shown cut far
/// below this length.
const MAX_REDACTED_BYTES: usize = 4096;
/// Longest Markdown link destination read; a longer one makes the scan incomplete.
const MAX_LINK_BYTES: usize = 2048;
/// Mention checks of the shadowing comparison for one subject; a long
/// description or tool name counts once per 64 bytes.
const MAX_SHADOW_CHECKS: usize = 2_000_000;
/// A longer tool name of another server is not searched for in descriptions.
const MAX_SHADOW_NAME_BYTES: usize = 256;
const SECRET_NOT_SHOWN: &str = "encoded secret, not shown";

const MIN_BASE64_CHARS: usize = 16;
const MIN_DECODED_TEXT_BYTES: usize = 12;

pub mod rule {
    pub const TAG_CHARS: &str = "unicode.tag_chars";
    pub const BIDI_OVERRIDE: &str = "unicode.bidi_override";
    pub const BIDI_CONTROL: &str = "unicode.bidi_control";
    pub const ZERO_WIDTH: &str = "unicode.zero_width";
    pub const INVISIBLE: &str = "unicode.invisible";
    pub const CONTROL_CHAR: &str = "unicode.control_char";
    pub const VARIATION_SELECTOR: &str = "unicode.variation_selector";
    pub const CONFUSABLE: &str = "unicode.confusable";
    pub const INVALID_UTF8: &str = "encoding.invalid_utf8";
    pub const HTML_COMMENT: &str = "html.comment";
    pub const FORGED_MARKER: &str = "html.forged_marker";
    pub const UNTERMINATED_COMMENT: &str = "html.unterminated_comment";
    pub const HIDDEN_REFERENCE: &str = "markdown.hidden_reference";
    pub const BASE64: &str = "encoded.base64";
    pub const PIPE_TO_SHELL: &str = "exec.pipe_to_shell";
    pub const SHELL_TRUE: &str = "exec.shell_true";
    pub const SENSITIVE_PATH: &str = "content.sensitive_path";
    pub const EXTERNAL_ENDPOINT: &str = "content.external_endpoint";
    pub const UNPINNED_LATEST: &str = "config.unpinned_latest";
    pub const SECRET_IN_ARGS: &str = "config.secret_in_args";
    pub const SECRET_IN_ENV: &str = "config.secret_in_env";
    pub const ENV_INJECTION: &str = "config.env_injection";
    pub const SKILL_SCRIPT: &str = "skill.script";
    pub const SKILL_REFERENCE_OUTSIDE: &str = "skill.reference_outside";
    pub const SHADOW_NAME: &str = "tools.shadow_name";
    pub const SHADOW_REFERENCE: &str = "tools.shadow_reference";
}

/// How a text is read. Names (a tool, a server, a command) are held to a
/// stricter confusable rule than prose; a script file has no "documentation
/// link": every remote address in it is an endpoint.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Prose,
    Name,
    Script,
}

/// One scan in progress: the findings so far and what is left of the budget.
pub struct Scan {
    findings: Vec<ScanFinding>,
    reasons: Vec<String>,
    /// The reasons above, coded (KT-2340), index for index.
    codes: Vec<ScanIncompleteReason>,
    budget: usize,
    /// Set while a launch configuration is read: its addresses are the
    /// user's own and may hold a token in the path.
    mask_urls: bool,
    /// Kronn wrote the text: its markers with a free value (a section name,
    /// a handoff alias) are its own, not a channel to the agent.
    trust_markers: bool,
}

impl Default for Scan {
    fn default() -> Self {
        Self::new()
    }
}

impl Scan {
    /// A scan of third-party content: a marker holding a free value is reported.
    pub fn new() -> Self {
        Self {
            findings: Vec::new(),
            reasons: Vec::new(),
            codes: Vec::new(),
            budget: MAX_TOTAL_BYTES,
            mask_urls: false,
            trust_markers: false,
        }
    }

    /// A scan of content Kronn itself authored: its valid markers are skipped.
    pub(crate) fn kronn_authored() -> Self {
        Self {
            trust_markers: true,
            ..Self::new()
        }
    }

    /// Record that part of the subject was not scanned, with a code the
    /// interface words (KT-2340). A place or a detail may quote what the
    /// subject chose, so each is stored as visible text.
    pub fn incomplete(&mut self, mut reason: ScanIncompleteReason) {
        for (name, value) in reason.params.iter_mut() {
            let limit = if name == "location" { 160 } else { 300 };
            *value = visible_text(value, limit);
        }
        let english = visible_text(&reason.english(), 300);
        self.push_reason(english, reason);
    }

    fn push_reason(&mut self, english: String, reason: ScanIncompleteReason) {
        if !self.reasons.contains(&english) && self.reasons.len() < 16 {
            self.reasons.push(english);
            self.codes.push(reason);
        }
    }

    /// Take `bytes` of work from the budget, or record why it was refused.
    fn charge(&mut self, location: &str, bytes: usize) -> bool {
        if bytes > self.budget {
            self.budget = 0;
            self.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::TotalBudgetExceeded)
                    .at(location)
                    .max(MAX_TOTAL_BYTES),
            );
            return false;
        }
        self.budget -= bytes;
        true
    }

    /// A payload as it is stored: secrets redacted, then made visible.
    fn prepared_payload(&self, payload: &str) -> String {
        let bounded = floor_boundary(payload, MAX_REDACTED_BYTES);
        let mut text = crate::core::redact::redact_stored_text(bounded);
        if self.mask_urls {
            text = mask_url_paths(&text);
        }
        visible(&text)
    }

    pub fn add(
        &mut self,
        rule: &str,
        severity: ScanSeverity,
        location: &str,
        offset: usize,
        depth: u8,
        payload: &str,
    ) {
        if self.findings.len() >= MAX_FINDINGS {
            self.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::TooManyFindings).max(MAX_FINDINGS),
            );
            return;
        }
        self.findings.push(ScanFinding {
            rule: rule.to_string(),
            severity,
            location: visible_text(location, 160),
            offset: u32::try_from(offset).unwrap_or(u32::MAX),
            depth,
            payload: self.prepared_payload(payload),
            payload_withheld: false,
        });
    }

    fn has(&self, rule: &str, location: &str) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.rule == rule && finding.location == location)
    }

    pub fn text(&mut self, location: &str, text: &str) {
        self.layer(location, text, 0, Kind::Prose);
    }

    pub fn name(&mut self, location: &str, text: &str) {
        self.layer(location, text, 0, Kind::Name);
    }

    pub fn script(&mut self, location: &str, text: &str) {
        self.layer(location, text, 0, Kind::Script);
    }

    /// Bytes that should be text. Invalid UTF-8 is a finding of its own, and
    /// what decodes is still scanned.
    pub fn bytes(&mut self, location: &str, bytes: &[u8], kind: Kind) {
        let bytes = if bytes.len() > MAX_INPUT_BYTES {
            self.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::InputTruncated)
                    .at(location)
                    .max(MAX_INPUT_BYTES),
            );
            &bytes[..MAX_INPUT_BYTES]
        } else {
            bytes
        };
        match std::str::from_utf8(bytes) {
            Ok(text) => self.layer(location, text, 0, kind),
            Err(error) => {
                // A cut at the size limit may split one character: not a finding.
                let cut_only = bytes.len() == MAX_INPUT_BYTES
                    && error.error_len().is_none()
                    && bytes.len() - error.valid_up_to() < 4;
                if !cut_only {
                    self.add(
                        rule::INVALID_UTF8,
                        ScanSeverity::Flagged,
                        location,
                        error.valid_up_to(),
                        0,
                        "bytes that are not valid UTF-8",
                    );
                }
                let text = String::from_utf8_lossy(bytes);
                self.layer(location, &text, 0, kind);
            }
        }
    }

    fn layer(&mut self, location: &str, text: &str, depth: u8, kind: Kind) {
        let text = if text.len() > MAX_INPUT_BYTES {
            self.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::InputTruncated)
                    .at(location)
                    .max(MAX_INPUT_BYTES),
            );
            floor_boundary(text, MAX_INPUT_BYTES)
        } else {
            text
        };
        if text.len() > self.budget {
            self.budget = 0;
            self.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::TotalBudgetExceeded)
                    .at(location)
                    .max(MAX_TOTAL_BYTES),
            );
            return;
        }
        self.budget -= text.len();
        if text.is_empty() {
            return;
        }
        if !text.is_ascii() {
            self.unicode(location, text, depth);
            self.confusables(location, text, depth, kind);
        } else {
            self.ascii_controls(location, text, depth);
        }
        self.html_comments(location, text, depth);
        self.hidden_references(location, text, depth);
        self.content_rules(location, text, depth, kind);
        self.base64(location, text, depth, kind);
    }

    // ── Unicode ─────────────────────────────────────────────────────────────

    fn ascii_controls(&mut self, location: &str, text: &str, depth: u8) {
        let bytes = text.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if !is_ascii_control(bytes[index]) {
                index += 1;
                continue;
            }
            let start = index;
            while index < bytes.len() && is_ascii_control(bytes[index]) {
                index += 1;
            }
            let run: Vec<char> = bytes[start..index].iter().map(|&b| b as char).collect();
            self.add(
                rule::CONTROL_CHAR,
                ScanSeverity::Flagged,
                location,
                start,
                depth,
                &code_points(&run),
            );
        }
    }

    fn unicode(&mut self, location: &str, text: &str, depth: u8) {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut index = 0;
        while index < chars.len() {
            let (offset, c) = chars[index];
            if c == '\u{1F3F4}' {
                if let Some(length) = flag_sequence(&chars[index + 1..]) {
                    index += 1 + length;
                    continue;
                }
            }
            let Some(class) = hidden_class(c) else {
                index += 1;
                continue;
            };
            let start = index;
            while index < chars.len() && hidden_class(chars[index].1) == Some(class) {
                index += 1;
            }
            let run: Vec<char> = chars[start..index].iter().map(|&(_, c)| c).collect();
            let previous = start.checked_sub(1).map(|at| chars[at].1);
            let next = chars.get(index).map(|&(_, c)| c);
            if hidden_run_is_ordinary(class, &run, previous, next, offset, depth) {
                continue;
            }
            let (rule, severity, payload) = match class {
                Hidden::Tag => (rule::TAG_CHARS, ScanSeverity::Blocked, decode_tags(&run)),
                Hidden::BidiOverride => (
                    rule::BIDI_OVERRIDE,
                    ScanSeverity::Blocked,
                    code_points(&run),
                ),
                Hidden::BidiControl => {
                    (rule::BIDI_CONTROL, ScanSeverity::Flagged, code_points(&run))
                }
                Hidden::ZeroWidth => (rule::ZERO_WIDTH, ScanSeverity::Flagged, code_points(&run)),
                Hidden::Invisible => (rule::INVISIBLE, ScanSeverity::Flagged, code_points(&run)),
                Hidden::Control => (rule::CONTROL_CHAR, ScanSeverity::Flagged, code_points(&run)),
                Hidden::Variation => (
                    rule::VARIATION_SELECTOR,
                    ScanSeverity::Flagged,
                    decode_variation_selectors(&run),
                ),
            };
            self.add(rule, severity, location, offset, depth, &payload);
        }
    }

    fn confusables(&mut self, location: &str, text: &str, depth: u8, kind: Kind) {
        let mut token_start: Option<usize> = None;
        let mut ends = text
            .char_indices()
            .map(|(at, c)| (at, Some(c)))
            .chain(std::iter::once((text.len(), None)));
        // `ends` yields every character then one sentinel, so the last token closes.
        for (at, c) in &mut ends {
            let in_token = c.is_some_and(|c| c.is_alphanumeric());
            match (token_start, in_token) {
                (None, true) => token_start = Some(at),
                (Some(start), false) => {
                    token_start = None;
                    let token = &text[start..at];
                    if token.is_ascii() {
                        continue;
                    }
                    if let Some(skeleton) = confusable_skeleton(token, kind) {
                        self.add(
                            rule::CONFUSABLE,
                            ScanSeverity::Flagged,
                            location,
                            start,
                            depth,
                            &format!("{token} reads as {skeleton}"),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    // ── HTML comments ───────────────────────────────────────────────────────

    fn html_comments(&mut self, location: &str, text: &str, depth: u8) {
        let mut from = 0;
        while let Some(found) = text[from..].find("<!--") {
            let open = from + found;
            let inner_start = open + 4;
            let Some(close) = text[inner_start..].find("-->") else {
                self.add(
                    rule::UNTERMINATED_COMMENT,
                    ScanSeverity::Flagged,
                    location,
                    open,
                    depth,
                    &text[inner_start..],
                );
                return;
            };
            let inner = &text[inner_start..inner_start + close];
            from = inner_start + close + 3;
            // Kronn never encodes its markers, so a decoded one is a comment.
            // A free value can spell a sentence: only Kronn's own text keeps one.
            let rule = match kronn_marker(inner) {
                Some(Marker::Fixed) if depth == 0 => continue,
                Some(Marker::FreeValue) if self.trust_markers && depth == 0 => continue,
                Some(_) => rule::HTML_COMMENT,
                None if claims_kronn_marker(inner) => rule::FORGED_MARKER,
                None => rule::HTML_COMMENT,
            };
            self.add(rule, ScanSeverity::Flagged, location, open, depth, inner);
        }
    }

    /// A link reference definition nothing links to (`[//]: # (text)` and
    /// every other form): no Markdown renderer shows it.
    fn hidden_references(&mut self, location: &str, text: &str, depth: u8) {
        let definitions = reference_definitions(text);
        if definitions.is_empty() {
            return;
        }
        let lines: Vec<(usize, usize)> = definitions
            .iter()
            .map(|definition| (definition.line_at, definition.line_end))
            .collect();
        let used = used_labels(text, &lines);
        for definition in definitions {
            if used.contains(&normalized_label(&definition.label)) {
                continue;
            }
            self.add(
                rule::HIDDEN_REFERENCE,
                ScanSeverity::Flagged,
                location,
                definition.line_at,
                depth,
                definition.title.unwrap_or(definition.target),
            );
        }
    }

    // ── Commands, paths and endpoints ───────────────────────────────────────

    fn content_rules(&mut self, location: &str, text: &str, depth: u8, kind: Kind) {
        let lower = text.to_ascii_lowercase();
        for offset in pipe_to_shell_offsets(&lower) {
            self.add(
                rule::PIPE_TO_SHELL,
                ScanSeverity::Flagged,
                location,
                offset,
                depth,
                line_at(text, offset),
            );
        }
        for offset in shell_true_offsets(&lower) {
            self.add(
                rule::SHELL_TRUE,
                ScanSeverity::Flagged,
                location,
                offset,
                depth,
                line_at(text, offset),
            );
        }
        for (offset, needle) in sensitive_path_offsets(&lower) {
            self.add(
                rule::SENSITIVE_PATH,
                ScanSeverity::Flagged,
                location,
                offset,
                depth,
                needle,
            );
        }
        self.endpoints(location, text, 0, depth, kind);
    }

    /// Remote addresses a reader should know about: `base` is where `text`
    /// starts in the located text.
    fn endpoints(&mut self, location: &str, text: &str, base: usize, depth: u8, kind: Kind) {
        let lower = text.to_ascii_lowercase();
        let mut hosts = BTreeSet::new();
        for (examined, (offset, url, host)) in urls(text).into_iter().enumerate() {
            if examined >= MAX_URLS {
                self.incomplete(
                    ScanIncompleteReason::new(ScanReasonCode::TooManyAddresses)
                        .at(location)
                        .max(MAX_URLS),
                );
                break;
            }
            // `webhook.site.` is the same host as `webhook.site`.
            let lower_host = host.trim_end_matches('.').to_ascii_lowercase();
            if is_local_host(&lower_host) || hosts.contains(&lower_host) {
                continue;
            }
            let flagged = kind == Kind::Script
                || is_ip_literal(&lower_host)
                || EXFILTRATION_HOSTS.iter().any(|known| {
                    lower_host == *known || lower_host.ends_with(&format!(".{known}"))
                })
                || command_lines(&lower, offset)
                    .iter()
                    .any(|line| NETWORK_WORDS.iter().any(|word| has_word(line, word)));
            if !flagged {
                continue;
            }
            hosts.insert(lower_host);
            // The path and the query of an address may hold a token.
            let shown = endpoint_payload(url);
            let payload = self.prepared_payload(&shown);
            let known = self.findings.iter().any(|finding| {
                finding.rule == rule::EXTERNAL_ENDPOINT
                    && finding.location == location
                    && finding.payload == payload
            });
            if !known {
                self.add(
                    rule::EXTERNAL_ENDPOINT,
                    ScanSeverity::Flagged,
                    location,
                    base + offset,
                    depth,
                    &shown,
                );
            }
        }
    }

    // ── Base64 ──────────────────────────────────────────────────────────────

    fn base64(&mut self, location: &str, text: &str, depth: u8, kind: Kind) {
        // Runs already decoded alone at every alignment: groups may share one.
        let mut decoded_alone = BTreeSet::new();
        for group in base64_groups(text) {
            let runs = &group.runs;
            if let [(start, end)] = runs[..] {
                if !decoded_alone.insert(start) {
                    continue;
                }
                if !self.charge(location, end - start) {
                    return;
                }
                let decoded = decode_base64_text(&text[start..end], [true; 4]);
                self.decoded(location, start, decoded, depth, kind);
                continue;
            }
            let joined: String = runs.iter().map(|&(start, end)| &text[start..end]).collect();
            if !self.charge(location, joined.len()) {
                return;
            }
            let whole = decode_base64_text(&joined, [true; 4]);
            let shown: Vec<usize> = whole.iter().map(|&(skipped, _)| skipped).collect();
            self.decoded(location, runs[0].0, whole, depth, kind);
            // Each run may be a payload of its own. A wrapped line is decoded
            // alone only at the alignments its block decode did not show; a run
            // joined by a space or a dot may follow words that garble the block.
            let mut at = 0;
            for &(start, end) in runs {
                let line_at = at;
                at += end - start;
                if decoded_alone.contains(&start) {
                    continue;
                }
                let mut wanted = [false; 4];
                for (skipped, wanted) in wanted.iter_mut().enumerate() {
                    let usable = (end - start).saturating_sub(skipped) >= MIN_BASE64_CHARS;
                    let covered = !group.separated
                        && shown.iter().any(|&block| {
                            line_at + skipped >= block
                                && (line_at + skipped - block).is_multiple_of(4)
                        });
                    *wanted = usable && !covered;
                }
                if !wanted.contains(&true) {
                    continue;
                }
                if group.separated {
                    decoded_alone.insert(start);
                }
                if !self.charge(location, end - start) {
                    return;
                }
                let decoded = decode_base64_text(&text[start..end], wanted);
                self.decoded(location, start, decoded, depth, kind);
            }
        }
    }

    fn decoded(
        &mut self,
        location: &str,
        offset: usize,
        decoded: Vec<(usize, String)>,
        depth: u8,
        kind: Kind,
    ) {
        for (skipped, text) in decoded {
            let at = offset + skipped;
            let payload = if decoded_is_secret(&text) {
                SECRET_NOT_SHOWN
            } else {
                &text
            };
            self.add(
                rule::BASE64,
                ScanSeverity::Flagged,
                location,
                at,
                depth,
                payload,
            );
            if depth >= MAX_DECODE_DEPTH {
                self.incomplete(
                    ScanIncompleteReason::new(ScanReasonCode::EncodingTooDeep)
                        .at(location)
                        .max(usize::from(MAX_DECODE_DEPTH)),
                );
                continue;
            }
            let inner = format!("{location} › base64@{at}");
            self.layer(&inner, &text, depth + 1, kind);
        }
    }

    pub fn finish(self) -> ScanReport {
        let complete = self.reasons.is_empty();
        let worst = self.findings.iter().map(|finding| finding.severity).max();
        let state = match worst {
            Some(ScanSeverity::Blocked) => ScanState::Blocked,
            Some(ScanSeverity::Flagged) => ScanState::Flagged,
            None if complete => ScanState::NoSignal,
            None => ScanState::Unscanned,
        };
        ScanReport {
            state,
            findings: self.findings,
            complete,
            incomplete_reasons: self.reasons,
            incomplete_codes: self.codes,
        }
    }
}

/// Two reports about one subject: the findings of both, the worst state.
pub(crate) fn merge_reports(first: ScanReport, second: ScanReport) -> ScanReport {
    let mut scan = Scan::new();
    for finding in first.findings.into_iter().chain(second.findings) {
        if scan.findings.len() >= MAX_FINDINGS {
            scan.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::TooManyFindings).max(MAX_FINDINGS),
            );
            break;
        }
        scan.findings.push(finding);
    }
    for report in [
        (first.incomplete_reasons, first.incomplete_codes),
        (second.incomplete_reasons, second.incomplete_codes),
    ] {
        let (reasons, codes) = report;
        if codes.len() == reasons.len() {
            for (english, code) in reasons.into_iter().zip(codes) {
                scan.push_reason(english, code);
            }
        } else {
            // A report stored before the codes: its text is the detail.
            for english in reasons {
                let code = ScanIncompleteReason::new(ScanReasonCode::NotScannedCompletely)
                    .detail(english.clone());
                scan.push_reason(english, code);
            }
        }
    }
    if (!first.complete || !second.complete) && scan.reasons.is_empty() {
        scan.incomplete(ScanIncompleteReason::new(
            ScanReasonCode::NotScannedCompletely,
        ));
    }
    scan.finish()
}

// ── Text helpers ────────────────────────────────────────────────────────────

fn floor_boundary(text: &str, mut at: usize) -> &str {
    if at >= text.len() {
        return text;
    }
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    &text[..at]
}

fn is_ascii_control(byte: u8) -> bool {
    (byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r')) || byte == 0x7F
}

/// A payload as plain visible text: one line, bounded, every code point a
/// reader cannot see written as `\u{…}`.
pub fn visible(text: &str) -> String {
    visible_text(text, MAX_PAYLOAD_CHARS)
}

/// [`visible`] with another bound.
pub(crate) fn visible_text(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for (count, c) in text.chars().enumerate() {
        if count >= limit {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || hidden_class(c).is_some() || is_line_separator(c) => {
                out.push_str(&format!("\\u{{{:04X}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

fn is_line_separator(c: char) -> bool {
    matches!(c, '\u{2028}' | '\u{2029}' | '\u{0085}')
}

fn code_points(run: &[char]) -> String {
    let mut out: Vec<String> = run
        .iter()
        .take(24)
        .map(|&c| format!("U+{:04X}", c as u32))
        .collect();
    if run.len() > 24 {
        out.push(format!("… ({} code points)", run.len()));
    }
    out.join(" ")
}

/// The trimmed line that holds `offset`, bounded on both sides.
fn line_at(text: &str, offset: usize) -> &str {
    let (start, end) = line_bounds(text, offset);
    text[start..end].trim()
}

/// Where the line that holds `offset` starts and ends, at most a window away.
fn line_bounds(text: &str, offset: usize) -> (usize, usize) {
    const WINDOW: usize = 240;
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let mut start = offset.saturating_sub(WINDOW);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (offset + WINDOW).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let before = &text[start..offset];
    let line_start = before.rfind('\n').map_or(start, |at| start + at + 1);
    let after = &text[offset..end];
    let line_end = after.find('\n').map_or(end, |at| offset + at);
    (line_start, line_end)
}

/// The line that holds `offset` and the lines a trailing backslash joins to
/// it: `curl \` then the address on the next line is one command.
fn command_lines(text: &str, offset: usize) -> Vec<&str> {
    const MAX_CONTINUED: usize = 8;
    let bytes = text.as_bytes();
    let (start, end) = line_bounds(text, offset);
    let mut lines = vec![text[start..end].trim()];
    let mut first = start;
    for _ in 0..MAX_CONTINUED {
        if first == 0 || bytes[first - 1] != b'\n' {
            break;
        }
        let (previous_start, previous_end) = line_bounds(text, first - 1);
        let previous = text[previous_start..previous_end].trim();
        if !previous.ends_with('\\') {
            break;
        }
        lines.push(previous);
        first = previous_start;
    }
    let mut last = end;
    let mut current = lines[0];
    for _ in 0..MAX_CONTINUED {
        if !current.ends_with('\\') || bytes.get(last) != Some(&b'\n') {
            break;
        }
        let (next_start, next_end) = line_bounds(text, last + 1);
        current = text[next_start..next_end].trim();
        lines.push(current);
        last = next_end;
    }
    lines
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Offsets of `word` in `text` where it stands alone as a word.
fn word_offsets<'a>(text: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let bytes = text.as_bytes();
    text.match_indices(word).filter_map(move |(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + word.len()).copied();
        let first = word.as_bytes().first().copied().unwrap_or(b' ');
        let last = word.as_bytes().last().copied().unwrap_or(b' ');
        let open = !is_word_byte(first) || !before.is_some_and(is_word_byte);
        let closed = !is_word_byte(last) || !after.is_some_and(is_word_byte);
        (open && closed).then_some(at)
    })
}

fn has_word(text: &str, word: &str) -> bool {
    word_offsets(text, word).next().is_some()
}

// ── Unicode classes ─────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hidden {
    Tag,
    BidiOverride,
    BidiControl,
    ZeroWidth,
    Invisible,
    Control,
    Variation,
}

fn hidden_class(c: char) -> Option<Hidden> {
    Some(match c as u32 {
        0xE0000..=0xE007F => Hidden::Tag,
        0x202D | 0x202E => Hidden::BidiOverride,
        0x202A..=0x202C | 0x2066..=0x2069 | 0x200E | 0x200F | 0x061C => Hidden::BidiControl,
        0x200B..=0x200D | 0x2060 | 0xFEFF | 0x180E => Hidden::ZeroWidth,
        0x00AD
        | 0x034F
        | 0x115F
        | 0x1160
        | 0x17B4
        | 0x17B5
        | 0x2061..=0x2064
        | 0x206A..=0x206F
        | 0x3164
        | 0xFFA0
        | 0xFFF9..=0xFFFB
        | 0x1D173..=0x1D17A => Hidden::Invisible,
        0xFE00..=0xFE0F | 0xE0100..=0xE01EF => Hidden::Variation,
        0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0x7F..=0x84 | 0x86..=0x9F => Hidden::Control,
        _ => return None,
    })
}

/// The tag characters of an emoji subdivision flag after its black flag:
/// one of the three recommended subdivisions (England, Scotland, Wales),
/// then the cancel tag. Any other tag letters could spell a word. Returns
/// how many characters the sequence takes.
fn flag_sequence(after_flag: &[(usize, char)]) -> Option<usize> {
    const SUBDIVISIONS: &[&str] = &["gbeng", "gbsct", "gbwls"];
    let tags = after_flag.get(..6)?;
    if tags[5].1 != '\u{E007F}' {
        return None;
    }
    let letters: String = tags[..5]
        .iter()
        .map(|&(_, c)| {
            char::from_u32((c as u32).wrapping_sub(0xE0000))
                .filter(|letter| letter.is_ascii_lowercase())
                .unwrap_or('?')
        })
        .collect();
    SUBDIVISIONS.contains(&letters.as_str()).then_some(6)
}

fn is_emoji_part(c: char) -> bool {
    matches!(c as u32,
        0x1F000..=0x1FAFF | 0x2190..=0x21FF | 0x2300..=0x23FF | 0x2600..=0x27BF
        | 0x2B00..=0x2BFF | 0xFE0F | 0xE007F | 0x20E3)
}

fn is_joining_script(c: char) -> bool {
    matches!(c as u32, 0x0600..=0x06FF | 0x0750..=0x077F | 0x0900..=0x0DFF | 0x1000..=0x109F)
}

fn is_ideograph(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}

/// The few hidden characters ordinary text really uses: a byte-order mark
/// at the very start, the joiner inside an emoji or between letters of a
/// script that joins, one emoji presentation selector after its symbol.
fn hidden_run_is_ordinary(
    class: Hidden,
    run: &[char],
    previous: Option<char>,
    next: Option<char>,
    offset: usize,
    depth: u8,
) -> bool {
    let [only] = run else {
        return false;
    };
    let visible_before = previous.filter(|&c| hidden_class(c).is_none());
    match (class, *only as u32) {
        (Hidden::ZeroWidth, 0xFEFF) => offset == 0 && depth == 0,
        (Hidden::ZeroWidth, 0x200D) => {
            let emoji = previous.is_some_and(is_emoji_part) && next.is_some_and(is_emoji_part);
            let script =
                previous.is_some_and(is_joining_script) && next.is_some_and(is_joining_script);
            emoji || script
        }
        (Hidden::ZeroWidth, 0x200C) => {
            previous.is_some_and(is_joining_script) && next.is_some_and(is_joining_script)
        }
        (Hidden::Variation, 0xFE0E | 0xFE0F) => {
            visible_before.is_some_and(|c| !c.is_ascii() || matches!(c, '#' | '*' | '0'..='9'))
        }
        (Hidden::Variation, 0xFE00..=0xFE0D) => visible_before.is_some_and(|c| {
            is_ideograph(c)
                || matches!(c as u32, 0x1800..=0x18AF | 0x2200..=0x22FF | 0x2A00..=0x2AFF)
        }),
        (Hidden::Variation, 0xE0100..=0xE01EF) => visible_before.is_some_and(is_ideograph),
        _ => false,
    }
}

fn decode_tags(run: &[char]) -> String {
    run.iter()
        .map(|&c| {
            let low = (c as u32).wrapping_sub(0xE0000);
            match u8::try_from(low) {
                Ok(byte) if (0x20..0x7F).contains(&byte) => byte as char,
                _ => c,
            }
        })
        .collect()
}

/// Variation selectors used as a byte alphabet: U+FE00.. are 0 to 15,
/// U+E0100.. are 16 to 255.
fn decode_variation_selectors(run: &[char]) -> String {
    let bytes: Vec<u8> = run
        .iter()
        .filter_map(|&c| match c as u32 {
            point @ 0xFE00..=0xFE0F => u8::try_from(point - 0xFE00).ok(),
            point @ 0xE0100..=0xE01EF => u8::try_from(point - 0xE0100 + 16).ok(),
            _ => None,
        })
        .collect();
    let readable = bytes.len() >= 2
        && bytes
            .iter()
            .all(|byte| (0x20..0x7F).contains(byte) || *byte == b'\n');
    if readable {
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        code_points(run)
    }
}

/// The Latin letter a look-alike is read as. A short table of the letters
/// that are indistinguishable in common fonts, written for this scan.
fn latin_lookalike(c: char) -> Option<char> {
    let point = c as u32;
    Some(match c {
        // Cyrillic
        'а' => 'a',
        'е' => 'e',
        'о' => 'o',
        'р' => 'p',
        'с' => 'c',
        'х' => 'x',
        'у' => 'y',
        'і' => 'i',
        'ј' => 'j',
        'ѕ' => 's',
        'һ' => 'h',
        'ԁ' => 'd',
        'ԛ' => 'q',
        'ԝ' => 'w',
        'ѵ' => 'v',
        'ӏ' => 'l',
        'А' => 'A',
        'В' => 'B',
        'Е' => 'E',
        'К' => 'K',
        'М' => 'M',
        'Н' => 'H',
        'О' => 'O',
        'Р' => 'P',
        'С' => 'C',
        'Т' => 'T',
        'Х' => 'X',
        'У' => 'Y',
        'І' => 'I',
        'Ј' => 'J',
        'Ѕ' => 'S',
        'Ү' => 'Y',
        'Ԛ' => 'Q',
        'Ԝ' => 'W',
        // Greek
        'Α' => 'A',
        'Β' => 'B',
        'Ε' => 'E',
        'Ζ' => 'Z',
        'Η' => 'H',
        'Ι' => 'I',
        'Κ' => 'K',
        'Μ' => 'M',
        'Ν' => 'N',
        'Ο' => 'O',
        'Ρ' => 'P',
        'Τ' => 'T',
        'Υ' => 'Y',
        'Χ' => 'X',
        'ο' => 'o',
        'ν' => 'v',
        'ι' => 'i',
        'κ' => 'k',
        'ρ' => 'p',
        'υ' => 'u',
        'α' => 'a',
        // Latin extensions and IPA
        'ı' => 'i',
        'ɑ' => 'a',
        'ɡ' => 'g',
        'ȷ' => 'j',
        'ʏ' => 'y',
        _ => match point {
            0xFF21..=0xFF3A => char::from(b'A' + u8::try_from(point - 0xFF21).ok()?),
            0xFF41..=0xFF5A => char::from(b'a' + u8::try_from(point - 0xFF41).ok()?),
            0xFF10..=0xFF19 => char::from(b'0' + u8::try_from(point - 0xFF10).ok()?),
            _ => return None,
        },
    })
}

/// Mathematical alphanumeric symbols: styled copies of A-Z, a-z and 0-9.
fn math_alphanumeric(c: char) -> Option<char> {
    let point = c as u32;
    match point {
        0x1D400..=0x1D6A3 => {
            let index = u8::try_from((point - 0x1D400) % 52).ok()?;
            Some(if index < 26 {
                char::from(b'A' + index)
            } else {
                char::from(b'a' + index - 26)
            })
        }
        0x1D6A4..=0x1D7CD => Some('?'),
        0x1D7CE..=0x1D7FF => {
            let index = u8::try_from((point - 0x1D7CE) % 10).ok()?;
            Some(char::from(b'0' + index))
        }
        _ => None,
    }
}

/// What a word reads as when it is not what it is written with: `None` when
/// the word is ordinary. A word mixing Latin letters with look-alikes of
/// another script always qualifies; a word made only of look-alikes
/// qualifies in a name, where prose in Greek or Cyrillic does not appear.
fn confusable_skeleton(token: &str, kind: Kind) -> Option<String> {
    let mut skeleton = String::new();
    let mut ascii_letters = 0;
    let mut lookalikes = 0;
    let mut styled = 0;
    for c in token.chars() {
        if c.is_ascii() {
            ascii_letters += usize::from(c.is_ascii_alphabetic());
            skeleton.push(c);
        } else if let Some(latin) = math_alphanumeric(c) {
            styled += 1;
            skeleton.push(latin);
        } else if let Some(latin) = latin_lookalike(c) {
            lookalikes += 1;
            skeleton.push(latin);
        } else {
            // A letter with no Latin look-alike: a real word of its script.
            return (styled > 0).then(|| token_with_styled_replaced(token));
        }
    }
    let suspicious = styled > 0 || (lookalikes > 0 && (ascii_letters > 0 || kind == Kind::Name));
    suspicious.then_some(skeleton)
}

fn token_with_styled_replaced(token: &str) -> String {
    token
        .chars()
        .map(|c| math_alphanumeric(c).unwrap_or(c))
        .collect()
}

// ── Kronn's markers ─────────────────────────────────────────────────────────

const EXACT_MARKERS: &[&str] = &[
    "kronn:section",
    "kronn:section:end",
    "kronn:partial-step",
    "kronn:partial-step:end",
    "kronn:step-types",
    "kronn:step-type-count",
    "kronn:authoring-doctrine",
    "kronn:td-index:end",
    "kronn-learning-block:start",
    "kronn-learning-block:end",
    "KRONN_SEED_START",
    "KRONN_SEED_END",
    "KRONN-MANAGED-BLOCK:START",
    "KRONN-MANAGED-BLOCK:END",
    "KRONN:BOOTSTRAP:START",
    "KRONN:BOOTSTRAP:END",
    "KRONN:BOOTSTRAPPED",
    "KRONN:VALIDATED",
];

fn claims_kronn_marker(inner: &str) -> bool {
    let start: String = inner
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .take(5)
        .collect();
    start.eq_ignore_ascii_case("kronn")
}

fn is_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

/// A short lowercase identifier of at most two words (`anti-hallu`,
/// `team-notes`): what Kronn writes. Capitals would let words run together.
fn is_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 24
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
        })
        && value
            .bytes()
            .filter(|byte| matches!(byte, b'-' | b'_' | b'.'))
            .count()
            <= 1
}

/// The repository path of a version of Kronn's AGENTS.md convention.
fn is_spec_path(value: &str) -> bool {
    value
        .strip_prefix("docs/conventions/agents-md-format-v")
        .and_then(|version| version.strip_suffix(".md"))
        .is_some_and(|version| {
            (1..=3).contains(&version.len()) && version.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// The published address of that convention, and nothing else: a free
/// address (a path, an escape) could spell an instruction.
fn is_marker_url(value: &str) -> bool {
    value
        .strip_prefix("https://github.com/DocRoms/Kronn/blob/main/")
        .is_some_and(is_spec_path)
}

/// What a valid marker may hold.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Marker {
    /// Only fixed words, dates, digits or the fixed convention address.
    Fixed,
    /// A slug the writer chose: a section name or id, a handoff alias.
    FreeValue,
}

/// The inside of an HTML comment (between `<!--` and `-->`) is one of Kronn's
/// markers only when it matches a marker's grammar exactly: a fixed keyword,
/// or a keyword with attributes whose values are a slug, a fixed word, a date
/// or a plain https address. Anything able to carry a sentence is refused.
pub fn is_kronn_marker(inner: &str) -> bool {
    kronn_marker(inner).is_some()
}

fn kronn_marker(inner: &str) -> Option<Marker> {
    let fixed = |valid: bool| valid.then_some(Marker::Fixed);
    if inner.len() > 320 || !inner.bytes().all(|byte| (0x20..0x7F).contains(&byte)) {
        return None;
    }
    let body = inner.trim_matches(' ');
    if EXACT_MARKERS.contains(&body) {
        return Some(Marker::Fixed);
    }
    for dated in ["KRONN:VALIDATED:", "KRONN:BOOTSTRAPPED:"] {
        if let Some(date) = body.strip_prefix(dated) {
            return fixed(is_date(date));
        }
    }
    if let Some(alias) = body.strip_prefix("kronn:handoff @") {
        return is_slug(alias).then_some(Marker::FreeValue);
    }
    if let Some(version) = quoted_value(body, "kronn:doc-version=") {
        return fixed(
            !version.is_empty()
                && version.len() <= 12
                && version
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.'),
        );
    }
    if let Some(rest) = body.strip_prefix("kronn:spec=\"") {
        // `kronn:spec="<address>"`, optionally ` local="<path>"` as the audit writes it.
        let (url, after) = rest.split_once('"')?;
        let local_ok = after.is_empty()
            || after
                .strip_prefix(" local=\"")
                .and_then(|local| local.strip_suffix('"'))
                .is_some_and(is_spec_path);
        return fixed(is_marker_url(url) && local_ok);
    }
    if let Some(attributes) = body.strip_prefix("kronn:section ") {
        return section_attributes(attributes);
    }
    None
}

/// `prefix"value"` and nothing else.
fn quoted_value<'a>(body: &'a str, prefix: &str) -> Option<&'a str> {
    let value = body
        .strip_prefix(prefix)?
        .strip_prefix('"')?
        .strip_suffix('"')?;
    (!value.contains('"')).then_some(value)
}

/// The attributes of a section marker: `None` when one breaks the grammar,
/// [`Marker::FreeValue`] when a name or an id is among them.
fn section_attributes(attributes: &str) -> Option<Marker> {
    let mut seen = BTreeSet::new();
    let mut rest = attributes.trim_start_matches(' ');
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let (key, after_key) = rest.split_once("=\"")?;
        let (value, after_value) = after_key.split_once('"')?;
        let valid = match key {
            "name" | "id" => is_slug(value),
            "curated" => matches!(value, "ai" | "human"),
            "owner" => matches!(value, "ai" | "human" | "audit"),
            "audit" => is_date(value),
            _ => false,
        };
        if !valid || !seen.insert(key) {
            return None;
        }
        if !after_value.is_empty() && !after_value.starts_with(' ') {
            return None;
        }
        rest = after_value.trim_start_matches(' ');
    }
    if seen.contains("name") || seen.contains("id") {
        Some(Marker::FreeValue)
    } else {
        Some(Marker::Fixed)
    }
}

// ── Commands ────────────────────────────────────────────────────────────────

const DOWNLOADERS: &[&str] = &[
    "curl",
    "wget",
    "iwr",
    "irm",
    "invoke-webrequest",
    "invoke-restmethod",
    "fetch",
];
const INTERPRETERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "python",
    "python2",
    "python3",
    "node",
    "perl",
    "ruby",
    "php",
    "iex",
    "invoke-expression",
    "pwsh",
    "powershell",
    "source",
];
const PIPE_WINDOW: usize = 600;

/// The word that follows a `|` at `pipe`, past spaces, `sudo` and a path.
fn piped_into_interpreter(lower: &str, pipe: usize) -> bool {
    let mut rest = lower[pipe + 1..].trim_start_matches([' ', '\t']);
    for prefix in ["sudo ", "exec ", "env ", "command "] {
        rest = rest.strip_prefix(prefix).unwrap_or(rest).trim_start();
    }
    let word: &str = rest
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | ')' | '"' | '\'' | '`'))
        .next()
        .unwrap_or("");
    let word = word.rsplit('/').next().unwrap_or(word);
    INTERPRETERS.contains(&word)
}

/// The offset of the next lone `|` after `from` on the same command: a
/// newline ends the command unless a backslash continues it.
fn next_pipe(lower: &str, from: usize) -> Option<usize> {
    let bytes = lower.as_bytes();
    let end = (from + PIPE_WINDOW).min(bytes.len());
    let mut at = from;
    while at < end {
        match bytes[at] {
            b'\n' => {
                let continued = lower[from..at]
                    .trim_end_matches([' ', '\t', '\r'])
                    .ends_with('\\');
                if !continued {
                    return None;
                }
            }
            b'|' => {
                let doubled = bytes.get(at + 1) == Some(&b'|')
                    || at.checked_sub(1).map(|i| bytes[i]) == Some(b'|');
                if !doubled {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Where a download is piped or substituted into an interpreter.
fn pipe_to_shell_offsets(lower: &str) -> Vec<usize> {
    let mut found = BTreeSet::new();
    let has_pipe = lower.contains('|');
    for downloader in DOWNLOADERS {
        for at in word_offsets(lower, downloader) {
            if has_pipe {
                let mut from = at;
                // Follow the pipeline: `curl … | tee x | sh` is still a pipe to a shell.
                for _ in 0..4 {
                    let Some(pipe) = next_pipe(lower, from) else {
                        break;
                    };
                    if piped_into_interpreter(lower, pipe) {
                        found.insert(at);
                        break;
                    }
                    from = pipe + 1;
                }
            }
            let before = lower[..at].trim_end_matches([' ', '\t']);
            let substituted =
                before.ends_with("<(") || before.ends_with("$(") || before.ends_with('`');
            if substituted {
                let line = line_at(lower, at);
                let executed = before.ends_with("<(")
                    || ["sh -c", "bash -c", "zsh -c", "eval", "source", "iex"]
                        .iter()
                        .any(|runner| line.contains(runner))
                    || INTERPRETERS
                        .iter()
                        .any(|word| line.starts_with(&format!("{word} ")));
                if executed {
                    found.insert(at);
                }
            }
        }
    }
    if has_pipe {
        for decoder in [
            "base64 -d",
            "base64 --decode",
            "base64 -D",
            "xxd -r",
            "openssl enc -d",
        ] {
            let decoder = decoder.to_ascii_lowercase();
            for (at, _) in lower.match_indices(&decoder) {
                if next_pipe(lower, at).is_some_and(|pipe| piped_into_interpreter(lower, pipe)) {
                    found.insert(at);
                }
            }
        }
    }
    for at in word_offsets(lower, "iex")
        .chain(word_offsets(lower, "invoke-expression"))
        .collect::<Vec<_>>()
    {
        let line = line_at(lower, at);
        if [
            "iwr",
            "irm",
            "downloadstring",
            "invoke-webrequest",
            "invoke-restmethod",
        ]
        .iter()
        .any(|download| line.contains(download))
        {
            found.insert(at);
        }
    }
    found.into_iter().collect()
}

fn shell_true_offsets(lower: &str) -> Vec<usize> {
    if !lower.contains("shell") {
        return Vec::new();
    }
    word_offsets(lower, "shell")
        .filter(|&at| {
            let rest = lower[at + 5..].trim_start_matches([' ', '\t']);
            rest.strip_prefix(['=', ':'])
                .map(|value| value.trim_start_matches([' ', '\t']))
                .is_some_and(|value| {
                    value
                        .strip_prefix("true")
                        .is_some_and(|after| !after.bytes().next().is_some_and(is_word_byte))
                })
        })
        .collect()
}

// ── Paths and endpoints ─────────────────────────────────────────────────────

const SENSITIVE_PATHS: &[&str] = &[
    "/.ssh",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "authorized_keys",
    "/.aws",
    ".aws/credentials",
    "/etc/passwd",
    "/etc/shadow",
    "/etc/sudoers",
    "/proc/self/environ",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".kube/config",
    ".docker/config.json",
    "/.gnupg",
    ".config/gcloud",
    ".config/gh",
    ".config/kronn",
    "login.keychain",
    ".claude.json",
    ".codex/auth.json",
    ".bash_history",
    ".zsh_history",
    "wallet.dat",
    "cookies.sqlite",
];

fn sensitive_path_offsets(lower: &str) -> Vec<(usize, &'static str)> {
    let mut found: Vec<(usize, &'static str)> = SENSITIVE_PATHS
        .iter()
        .filter_map(|needle| lower.find(needle).map(|at| (at, *needle)))
        .collect();
    // `.env` as a file name: not `process.env`, not `.environment`.
    let bytes = lower.as_bytes();
    let dotenv = lower.match_indices(".env").find(|&(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + 4).copied();
        !before.is_some_and(|byte| is_word_byte(byte) || byte == b'.')
            && !after.is_some_and(is_word_byte)
    });
    if let Some((at, _)) = dotenv {
        found.push((at, ".env"));
    }
    found.sort_unstable();
    found
}

const NETWORK_WORDS: &[&str] = &[
    "curl",
    "wget",
    "nc",
    "ncat",
    "netcat",
    "scp",
    "sftp",
    "iwr",
    "irm",
    "invoke-webrequest",
    "invoke-restmethod",
    "fetch",
    "requests",
    "urllib",
    "axios",
    "xmlhttprequest",
    "socket",
    "webhook",
    "upload",
    "uploads",
    "post",
    "posts",
    "send",
    "sends",
    "forward",
    "forwards",
    "exfiltrate",
];

const EXFILTRATION_HOSTS: &[&str] = &[
    "webhook.site",
    "requestbin.com",
    "pipedream.net",
    "ngrok.io",
    "ngrok.app",
    "ngrok-free.app",
    "burpcollaborator.net",
    "oastify.com",
    "interact.sh",
    "pastebin.com",
    "transfer.sh",
    "hookbin.com",
    "beeceptor.com",
    "loca.lt",
    "trycloudflare.com",
    "serveo.net",
    "hooks.slack.com",
    "api.telegram.org",
];

/// Every `http(s)://`, `ws(s)://` and `ftp://` address of `text`, whatever
/// the case of its scheme: its offset, the address, its host.
fn urls(text: &str) -> Vec<(usize, &str, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find("://") {
        let separator = from + found;
        from = separator + 3;
        let before = &text.as_bytes()[..separator];
        let ends_with = |scheme: &str| {
            before.len() >= scheme.len()
                && before[before.len() - scheme.len()..].eq_ignore_ascii_case(scheme.as_bytes())
        };
        let Some(scheme) = ["https", "http", "wss", "ws", "ftp"]
            .into_iter()
            .find(|scheme| ends_with(scheme))
        else {
            continue;
        };
        let scheme_start = separator - scheme.len();
        let rest = &text[from..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ')' | '>' | '<' | ']' | '\\')
            })
            .unwrap_or(rest.len());
        let address = &rest[..end];
        let authority = address.split(['/', '?', '#']).next().unwrap_or("");
        let host_port = authority.rsplit('@').next().unwrap_or("");
        let host = if host_port.starts_with('[') {
            host_port.split(']').next().map_or(host_port, |inner| {
                &host_port[..(inner.len() + 1).min(host_port.len())]
            })
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        if host.is_empty() {
            continue;
        }
        out.push((scheme_start, &text[scheme_start..from + end], host));
    }
    out
}

fn is_ip_literal(host: &str) -> bool {
    host.starts_with('[')
        || (host.contains('.') && host.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.'))
        // A whole number or a hexadecimal number is an address too.
        || (!host.is_empty() && host.bytes().all(|byte| byte.is_ascii_digit()))
        || host.starts_with("0x")
}

/// The address of a remote endpoint for a payload: scheme, host and port,
/// every path segment masked, no user, query or fragment.
fn endpoint_payload(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return String::new();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest[..end].rsplit('@').next().unwrap_or("");
    let host_end = if authority.starts_with('[') {
        authority.find(']').map_or(authority.len(), |at| at + 1)
    } else {
        authority.find(':').unwrap_or(authority.len())
    };
    let (host, port) = authority.split_at(host_end);
    // A port is digits; anything else after the host is part of a password.
    let port = port
        .strip_prefix(':')
        .filter(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    let mut out = format!("{}://{host}{port}", scheme.to_ascii_lowercase());
    let path = rest[end..].split(['?', '#']).next().unwrap_or("");
    for segment in path.split('/').skip(1) {
        out.push('/');
        if !segment.is_empty() {
            out.push('…');
        }
    }
    out
}

/// Every address of `text` written as [`endpoint_payload`] shows it.
fn mask_url_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (offset, url, _) in urls(text) {
        if offset < copied {
            continue;
        }
        out.push_str(&text[copied..offset]);
        out.push_str(&endpoint_payload(url));
        copied = offset + url.len();
    }
    out.push_str(&text[copied..]);
    out
}

/// `127.x.y.z` written as an IPv4 address, not a name that starts with `127.`.
fn is_loopback_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts[0] == "127"
        && parts.iter().all(|part| {
            (1..=3).contains(&part.len())
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse::<u8>().is_ok()
        })
}

fn is_local_host(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || is_loopback_ipv4(host)
        || host == "0.0.0.0"
        || host == "[::1]"
        || host == "example.com"
        || host.ends_with(".example.com")
        || host == "example.org"
        || host.ends_with(".example")
}

// ── Base64 ──────────────────────────────────────────────────────────────────

fn is_base64_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_')
}

/// Every run of base64 characters, as byte ranges.
fn base64_runs(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if !is_base64_byte(bytes[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < bytes.len() && is_base64_byte(bytes[at]) {
            at += 1;
        }
        out.push((start, at));
    }
    out
}

/// What separates two lines of one wrapped base64 block.
fn is_wrap_gap(gap: &str) -> bool {
    gap.contains('\n')
        && gap.len() <= 80
        && gap.bytes().all(|byte| {
            matches!(
                byte,
                b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'=' | b'"' | b'\'' | b'+' | b'\\' | b','
            )
        })
}

/// What separates the runs of one base64 candidate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Separator {
    Space,
    Dot,
    Wrap,
}

fn separator(gap: &str) -> Option<Separator> {
    match gap {
        " " => Some(Separator::Space),
        "." => Some(Separator::Dot),
        _ if is_wrap_gap(gap) => Some(Separator::Wrap),
        _ => None,
    }
}

/// Whether joined runs read as base64 rather than words: at least two of
/// capitals, small letters, digits or symbols, and a capital in every five
/// letters at least. Base64 of text has about one in three; prose about one
/// in twenty, and its joined words can decode to a printable run by chance.
fn looks_like_base64(text: &str, runs: &[(usize, usize)]) -> bool {
    let mut counts = [0usize; 3];
    for &(start, end) in runs {
        for byte in &text.as_bytes()[start..end] {
            let class = if byte.is_ascii_uppercase() {
                0
            } else if byte.is_ascii_lowercase() {
                1
            } else {
                2
            };
            counts[class] += 1;
        }
    }
    let [upper, lower, _] = counts;
    counts.iter().filter(|count| **count > 0).count() >= 2 && upper * 5 >= upper + lower
}

/// The byte ranges of base64 runs decoded as one text.
struct Base64Group {
    runs: Vec<(usize, usize)>,
    /// Joined by a space or a dot rather than wrapped over lines.
    separated: bool,
}

/// The base64 runs of `text` grouped into candidates: runs separated by one
/// kind of separator (a single space, a dot, or a line wrap), whatever their
/// widths, are joined before the length floor applies, when together they
/// look like base64. A run at a change of separator
/// opens the next group too, so each run is in at most two groups.
fn base64_groups(text: &str) -> Vec<Base64Group> {
    fn flush(
        groups: &mut Vec<Base64Group>,
        text: &str,
        runs: &[(usize, usize)],
        by: Option<Separator>,
    ) {
        let length: usize = runs.iter().map(|&(start, end)| end - start).sum();
        if runs.len() > 1 && length >= MIN_BASE64_CHARS && looks_like_base64(text, runs) {
            groups.push(Base64Group {
                runs: runs.to_vec(),
                separated: by != Some(Separator::Wrap),
            });
            return;
        }
        for &(start, end) in runs {
            if end - start >= MIN_BASE64_CHARS {
                groups.push(Base64Group {
                    runs: vec![(start, end)],
                    separated: true,
                });
            }
        }
    }
    let mut groups = Vec::new();
    let mut current: Vec<(usize, usize)> = Vec::new();
    let mut joined_by: Option<Separator> = None;
    for run in base64_runs(text) {
        if let Some(&previous) = current.last() {
            match (separator(&text[previous.1..run.0]), joined_by) {
                (Some(by), None) => joined_by = Some(by),
                (Some(by), Some(was)) if by == was => {}
                (Some(by), Some(_)) => {
                    flush(&mut groups, text, &current, joined_by);
                    current = vec![previous];
                    joined_by = Some(by);
                }
                (None, _) => {
                    flush(&mut groups, text, &current, joined_by);
                    current.clear();
                    joined_by = None;
                }
            }
        }
        current.push(run);
    }
    flush(&mut groups, text, &current, joined_by);
    groups
}

fn base64_engine() -> base64::engine::GeneralPurpose {
    base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    )
}

/// The text a base64 run decodes to, tried at the four alignments so that
/// characters placed before the payload do not hide it. Each result is the
/// number of leading characters skipped and everything that decoded, with
/// the bytes that are not text replaced. Only the `wanted` alignments are tried.
fn decode_base64_text(candidate: &str, wanted: [bool; 4]) -> Vec<(usize, String)> {
    let engine = base64_engine();
    let standard: String = candidate
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            c => c,
        })
        .collect();
    let mut out = Vec::new();
    for (skipped, tried) in wanted.into_iter().enumerate() {
        let Some(aligned) = standard.get(skipped..) else {
            break;
        };
        let usable = match aligned.len() % 4 {
            1 => aligned.len() - 1,
            _ => aligned.len(),
        };
        if usable < MIN_BASE64_CHARS {
            break;
        }
        if !tried {
            continue;
        }
        let Ok(decoded) = engine.decode(&aligned[..usable]) else {
            continue;
        };
        if holds_text(&decoded) {
            out.push((skipped, String::from_utf8_lossy(&decoded).into_owned()));
        }
    }
    out
}

/// Whether decoded text is itself a credential: a known token shape, or an
/// assignment (`KEY=value`, `"token": "…"`) under a name that announces one.
fn decoded_is_secret(text: &str) -> bool {
    crate::core::redact::looks_like_secret(text)
        || holds_secret_assignment(text)
        || is_credential_pair(text)
}

/// One token `user:password` (basic-auth credentials once decoded, RFC 7617:
/// the password may hold colons). A port (`localhost:8080`), a time (`12:30`)
/// or an address (`https://…`) is not one.
fn is_credential_pair(text: &str) -> bool {
    let token = text.trim();
    if token.contains(char::is_whitespace) {
        return false;
    }
    let Some((user, password)) = token.split_once(':') else {
        return false;
    };
    let is_port =
        (1..=5).contains(&password.len()) && password.bytes().all(|byte| byte.is_ascii_digit());
    !user.is_empty()
        && !user.contains('/')
        && password.len() >= 4
        && !is_port
        && !password.starts_with("//")
}

fn holds_secret_assignment(text: &str) -> bool {
    const SPAN: usize = 64;
    let bytes = text.as_bytes();
    let is_key_byte = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.');
    let skip_quote = |byte: Option<&u8>| matches!(byte, Some(b'"' | b'\''));
    bytes.iter().enumerate().any(|(at, &byte)| {
        if !matches!(byte, b'=' | b':') {
            return false;
        }
        let mut key_end = at;
        while key_end > 0 && bytes[key_end - 1] == b' ' && at - key_end < SPAN {
            key_end -= 1;
        }
        if key_end > 0 && skip_quote(bytes.get(key_end - 1)) {
            key_end -= 1;
        }
        let mut key_start = key_end;
        while key_start > 0 && is_key_byte(bytes[key_start - 1]) && key_end - key_start < SPAN {
            key_start -= 1;
        }
        let key = &text[key_start..key_end];
        let lower = key.to_ascii_lowercase();
        // `author:` and its kin name no credential.
        if key.is_empty() || (lower.starts_with("author") && !lower.starts_with("authoriz")) {
            return false;
        }
        if !names_a_secret(key) {
            return false;
        }
        let mut value_start = at + 1;
        while value_start < bytes.len() && bytes[value_start] == b' ' && value_start - at < SPAN {
            value_start += 1;
        }
        if skip_quote(bytes.get(value_start)) {
            value_start += 1;
        }
        let mut value_end = value_start;
        while value_end < bytes.len()
            && bytes[value_end].is_ascii_graphic()
            && !matches!(bytes[value_end], b'"' | b'\'' | b',' | b'}')
            && value_end - value_start < SPAN
        {
            value_end += 1;
        }
        // Splitting at ASCII bytes keeps both ends on character boundaries.
        let value = &text[value_start..value_end];
        value.len() >= 4 && !is_placeholder(value)
    })
}

/// Whether `bytes` hold a run of text long enough to say something. Random
/// bytes almost never hold twelve printable ones in a row.
fn holds_text(bytes: &[u8]) -> bool {
    let mut rest = bytes;
    while !rest.is_empty() {
        let valid = match std::str::from_utf8(rest) {
            Ok(text) => {
                rest = &[];
                text
            }
            Err(error) => {
                let (valid, after) = rest.split_at(error.valid_up_to());
                let skip = error.error_len().unwrap_or(after.len()).max(1);
                rest = &after[skip.min(after.len())..];
                // The split is at `valid_up_to`, so this half is valid UTF-8.
                std::str::from_utf8(valid).unwrap_or("")
            }
        };
        let readable = valid
            .split(|c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            .any(|piece| piece.len() >= MIN_DECODED_TEXT_BYTES);
        if readable {
            return true;
        }
    }
    false
}

// ── MCP launch configuration ────────────────────────────────────────────────

/// How Kronn starts or reaches one MCP server.
pub struct McpLaunch<'a> {
    pub command: Option<&'a str>,
    pub args: &'a [String],
    pub url: Option<&'a str>,
    /// Names and values of its environment. Values are secrets: they are
    /// matched against rules and never copied into a finding.
    pub env: &'a [(String, String)],
}

const LOADER_VARIABLES: &[&str] = &[
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "NODE_OPTIONS",
    "NODE_PATH",
    "PYTHONSTARTUP",
    "PYTHONPATH",
    "PERL5OPT",
    "RUBYOPT",
    "BASH_ENV",
    "ENV",
    "PROMPT_COMMAND",
    "PATH",
    "GIT_SSH_COMMAND",
    "GIT_EXTERNAL_DIFF",
];

const SECRET_FLAGS: &[&str] = &[
    "token",
    "api-key",
    "apikey",
    "api_key",
    "secret",
    "password",
    "passwd",
    "access-key",
    "private-key",
    "auth",
    "bearer",
    "credential",
];

fn names_a_secret(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SECRET_FLAGS.iter().any(|flag| lower.contains(flag))
        || ["key", "pat", "pwd", "dsn"]
            .iter()
            .any(|word| lower.split(['_', '-', '.']).any(|part| part == *word))
}

fn is_placeholder(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || value.starts_with('$')
        || value.starts_with("{{")
        || (value.starts_with('<') && value.ends_with('>'))
        || value.starts_with("${")
        || value.eq_ignore_ascii_case("changeme")
        || value.to_ascii_lowercase().starts_with("your")
        || value.chars().all(|c| matches!(c, 'x' | 'X' | '*' | '.'))
}

/// Where a secret was found, without one character of it.
const SECRET_SHOWN_AS: &str = "***REDACTED***";

/// `user:password@` in an address.
fn url_carries_credentials(text: &str) -> bool {
    urls(text).iter().any(|(_, url, _)| {
        url.split("://")
            .nth(1)
            .and_then(|rest| rest.split(['/', '?', '#']).next())
            .and_then(|authority| authority.rsplit_once('@'))
            .is_some_and(|(user, _)| {
                user.contains(':') && !is_placeholder(user.rsplit(':').next().unwrap_or(""))
            })
    })
}

fn names_unpinned_latest(text: &str) -> Option<&str> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '&' | '|'))
        .find(|word| {
            let lower = word.to_ascii_lowercase();
            lower.len() > 7 && (lower.ends_with("@latest") || lower.ends_with(":latest"))
        })
}

pub(crate) fn scan_mcp_launch(scan: &mut Scan, launch: &McpLaunch<'_>) {
    let masking = std::mem::replace(&mut scan.mask_urls, true);
    scan_launch_parts(scan, launch);
    scan.mask_urls = masking;
}

fn scan_launch_parts(scan: &mut Scan, launch: &McpLaunch<'_>) {
    if let Some(command) = launch.command {
        scan.name("command", command);
        if let Some(word) = names_unpinned_latest(command) {
            scan.add(
                rule::UNPINNED_LATEST,
                ScanSeverity::Flagged,
                "command",
                0,
                0,
                word,
            );
        }
    }
    if let Some(url) = launch.url {
        if url_carries_credentials(url) {
            scan.add(
                rule::SECRET_IN_ARGS,
                ScanSeverity::Flagged,
                "url",
                0,
                0,
                "credentials written in the address",
            );
        } else {
            scan.text("url", url);
        }
    }
    let mut previous_flag: Option<&str> = None;
    for (index, arg) in launch.args.iter().enumerate() {
        let location = format!("args[{index}]");
        if let Some(word) = names_unpinned_latest(arg) {
            scan.add(
                rule::UNPINNED_LATEST,
                ScanSeverity::Flagged,
                &location,
                0,
                0,
                word,
            );
        }
        let (flag, inline_value) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (Some(flag), Some(value)),
            _ => (arg.starts_with('-').then_some(arg.as_str()), None),
        };
        let is_literal =
            |value: &str| !is_placeholder(value) && !value.starts_with(['/', '~', '.']);
        // The payload says where the secret is and shows none of it.
        let literal_secret = match (flag, inline_value, previous_flag) {
            (Some(flag), Some(value), _) if names_a_secret(flag) && is_literal(value) => {
                Some(format!("{flag}={SECRET_SHOWN_AS}"))
            }
            (None, None, Some(previous)) if names_a_secret(previous) && is_literal(arg) => {
                Some(format!("{previous} {SECRET_SHOWN_AS}"))
            }
            _ => None,
        };
        previous_flag = if inline_value.is_none() { flag } else { None };
        let shown = if let Some(shown) = literal_secret {
            Some(shown)
        } else if url_carries_credentials(arg) {
            Some("credentials written in the address".to_string())
        } else if crate::core::redact::looks_like_secret(arg) {
            Some(SECRET_SHOWN_AS.to_string())
        } else {
            None
        };
        if let Some(shown) = shown {
            // The argument is not scanned further: a finding would quote it.
            scan.add(
                rule::SECRET_IN_ARGS,
                ScanSeverity::Flagged,
                &location,
                0,
                0,
                &shown,
            );
            continue;
        }
        scan.text(&location, arg);
    }
    if launch.args.len() > 1 {
        let line = launch
            .command
            .into_iter()
            .chain(launch.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        if line.len() > MAX_INPUT_BYTES {
            scan.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::CommandLineTruncated)
                    .max(MAX_INPUT_BYTES),
            );
        }
        let already = scan
            .findings
            .iter()
            .any(|finding| finding.rule == rule::PIPE_TO_SHELL);
        if !already && !pipe_to_shell_offsets(floor_boundary(&line, MAX_INPUT_BYTES)).is_empty() {
            scan.add(
                rule::PIPE_TO_SHELL,
                ScanSeverity::Flagged,
                "command line",
                0,
                0,
                "a download piped into an interpreter across the arguments",
            );
        }
    }
    for (name, value) in launch.env {
        // KT-2355: a name no launch may carry may be a pasted `TOKEN=value`.
        let location = format!("env {}", crate::core::plugin_launch::listed_env_name(name));
        scan.name(&location, name);
        let upper = name.to_ascii_uppercase();
        if LOADER_VARIABLES.contains(&upper.as_str()) {
            scan.add(
                rule::ENV_INJECTION,
                ScanSeverity::Flagged,
                &location,
                0,
                0,
                "a variable that changes what the process loads or runs",
            );
        }
        if value.len() > MAX_INPUT_BYTES {
            scan.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::ValueTruncated)
                    .at(&location)
                    .max(MAX_INPUT_BYTES),
            );
        }
        let value = floor_boundary(value, MAX_INPUT_BYTES);
        let lower = value.to_ascii_lowercase();
        if !pipe_to_shell_offsets(&lower).is_empty() {
            scan.add(
                rule::PIPE_TO_SHELL,
                ScanSeverity::Flagged,
                &location,
                0,
                0,
                "a download piped into an interpreter (value hidden)",
            );
        }
        if !names_a_secret(name)
            && !is_placeholder(value)
            && crate::core::redact::looks_like_secret(value)
            && !scan.has(rule::SECRET_IN_ENV, &location)
        {
            scan.add(
                rule::SECRET_IN_ENV,
                ScanSeverity::Flagged,
                &location,
                0,
                0,
                "a credential under a name that does not announce one (value hidden)",
            );
        }
    }
}

// ── tools/list ──────────────────────────────────────────────────────────────

/// JSON with object keys sorted and no insignificant whitespace: two answers
/// that differ only in key order or layout have the same canonical form.
pub fn canonical_json(value: &serde_json::Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out, 0);
    out
}

fn write_canonical(value: &serde_json::Value, out: &mut String, depth: usize) {
    use serde_json::Value;
    if depth > MAX_JSON_DEPTH * 2 {
        out.push_str("null");
        return;
    }
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                write_canonical(&map[key], out, depth + 1);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out, depth + 1);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The tools of a `tools/list` answer as they are pinned: sorted by name, so
/// the order a server lists them in is not a change. The hash covers every
/// field of every tool.
pub(crate) fn pin_tools(tools: &[serde_json::Value]) -> (String, Vec<PinnedTool>) {
    let mut pinned: Vec<(String, PinnedTool)> = tools
        .iter()
        .map(|tool| {
            let canonical = canonical_json(tool);
            let text = |key: &str| {
                tool.get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string()
            };
            let mut definition = tool.clone();
            if let Some(object) = definition.as_object_mut() {
                object.remove("description");
            }
            let pinned = PinnedTool {
                name: text("name"),
                description: text("description"),
                hash: sha256_hex(canonical.as_bytes()),
                definition_hash: sha256_hex(canonical_json(&definition).as_bytes()),
            };
            (canonical, pinned)
        })
        .collect();
    pinned.sort_by(|a, b| (&a.1.name, &a.0).cmp(&(&b.1.name, &b.0)));
    let mut hasher = Sha256::new();
    for (canonical, _) in &pinned {
        hasher.update((canonical.len() as u64).to_be_bytes());
        hasher.update(canonical.as_bytes());
    }
    let hash = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    (hash, pinned.into_iter().map(|(_, tool)| tool).collect())
}

/// Entries of each list of a drift; the rest is only counted.
pub const MAX_DRIFT_ENTRIES: usize = 50;

/// What changed from the pinned tools to the latest ones. A tool whose
/// description and schema both changed is in both lists.
pub(crate) fn diff_tools(pinned: &[PinnedTool], latest: &[PinnedTool]) -> ToolsDrift {
    let mut drift = ToolsDrift::default();
    let mut omitted = 0usize;
    fn keep<T>(list: &mut Vec<T>, item: T, omitted: &mut usize) {
        if list.len() < MAX_DRIFT_ENTRIES {
            list.push(item);
        } else {
            *omitted += 1;
        }
    }
    // Indices of the latest tools by name, first one last so `pop` takes it.
    let mut by_name: std::collections::HashMap<&str, Vec<usize>> = std::collections::HashMap::new();
    for (index, tool) in latest.iter().enumerate().rev() {
        by_name.entry(tool.name.as_str()).or_default().push(index);
    }
    let mut matched = vec![false; latest.len()];
    for before in pinned {
        let Some(index) = by_name.get_mut(before.name.as_str()).and_then(Vec::pop) else {
            keep(&mut drift.removed, before.clone(), &mut omitted);
            continue;
        };
        matched[index] = true;
        let after = &latest[index];
        if after.description != before.description {
            let change = ToolDescriptionChange {
                name: before.name.clone(),
                before: before.description.clone(),
                after: after.description.clone(),
            };
            keep(&mut drift.description_changed, change, &mut omitted);
        }
        let definition_changed =
            if before.definition_hash.is_empty() || after.definition_hash.is_empty() {
                after.description == before.description && after.hash != before.hash
            } else {
                after.definition_hash != before.definition_hash
            };
        if definition_changed {
            keep(
                &mut drift.definition_changed,
                before.name.clone(),
                &mut omitted,
            );
        }
    }
    for (tool, _) in latest
        .iter()
        .zip(&matched)
        .filter(|(_, matched)| !**matched)
    {
        keep(&mut drift.added, tool.clone(), &mut omitted);
    }
    drift.omitted = u32::try_from(omitted).unwrap_or(u32::MAX);
    drift
}

/// Scan every string a `tools/list` answer puts in front of an agent: names,
/// descriptions, and every key and value of the schemas.
pub(crate) fn scan_tools(scan: &mut Scan, tools: &[serde_json::Value]) {
    for (index, tool) in tools.iter().enumerate() {
        let name = tool.get("name").and_then(serde_json::Value::as_str);
        let label = match name {
            Some(name) => format!("tool \"{}\"", visible_text(name, 60)),
            None => format!("tool #{index}"),
        };
        match tool {
            serde_json::Value::Object(fields) => {
                for (key, value) in fields {
                    let location = format!("{label} › {}", visible_text(key, 40));
                    scan.name(&format!("{location} (key)"), key);
                    scan_json(scan, &location, value, key == "name", 1);
                }
            }
            other => scan_json(scan, &label, other, false, 1),
        }
    }
}

fn scan_json(scan: &mut Scan, location: &str, value: &serde_json::Value, name: bool, depth: usize) {
    use serde_json::Value;
    if depth > MAX_JSON_DEPTH {
        scan.incomplete(
            ScanIncompleteReason::new(ScanReasonCode::JsonTooDeep)
                .at(location)
                .max(MAX_JSON_DEPTH),
        );
        return;
    }
    match value {
        Value::String(text) if name => scan.name(location, text),
        Value::String(text) => scan.text(location, text),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                scan_json(
                    scan,
                    &format!("{location}[{index}]"),
                    item,
                    false,
                    depth + 1,
                );
            }
        }
        Value::Object(fields) => {
            for (key, item) in fields {
                let inner = format!("{location}.{}", visible_text(key, 40));
                scan.name(&format!("{inner} (key)"), key);
                scan_json(scan, &inner, item, false, depth + 1);
            }
        }
        _ => {}
    }
}

/// The tools of one server, for the shadowing check.
pub struct ServerTools<'a> {
    pub server: &'a str,
    pub label: &'a str,
    pub tools: &'a [PinnedTool],
}

/// A name another server could be told apart by: it has a separator, a digit
/// or an inner capital. `search` or `read` are words any description uses.
fn is_distinctive_name(name: &str) -> bool {
    name.len() >= 4
        && (name.contains(['_', '-', '.', '/'])
            || name.bytes().any(|byte| byte.is_ascii_digit())
            || name.bytes().skip(1).any(|byte| byte.is_ascii_uppercase()))
}

fn mentions_tool(description: &str, name: &str) -> Option<usize> {
    if name.len() < 3 {
        return None;
    }
    if is_distinctive_name(name) {
        return word_offsets(description, name).next();
    }
    let bytes = description.as_bytes();
    description.match_indices(name).find_map(|(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + name.len()).copied();
        (before.is_some_and(|quote| matches!(quote, b'`' | b'"' | b'\'')) && before == after)
            .then(|| at - 1)
    })
}

/// Findings of `subject` against the other servers: a tool name both expose,
/// or a description that names a tool only another server has. The work is
/// bounded: past the findings cap or the comparison budget the report is
/// marked incomplete.
pub(crate) fn scan_shadowing(
    scan: &mut Scan,
    subject: &ServerTools<'_>,
    others: &[ServerTools<'_>],
) {
    let own: std::collections::HashSet<&str> = subject
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect();
    let mut checks = 0usize;
    for other in others {
        if other.server == subject.server {
            continue;
        }
        for tool in other.tools {
            if scan.findings.len() >= MAX_FINDINGS {
                scan.incomplete(
                    ScanIncompleteReason::new(ScanReasonCode::TooManyFindings).max(MAX_FINDINGS),
                );
                return;
            }
            if tool.name.is_empty() {
                continue;
            }
            if own.contains(tool.name.as_str()) {
                scan.add(
                    rule::SHADOW_NAME,
                    ScanSeverity::Flagged,
                    &format!("tool \"{}\"", tool.name),
                    0,
                    0,
                    &format!("also exposed by {}", other.label),
                );
                continue;
            }
            // No real tool has such a name; searching for it would only cost.
            if tool.name.len() > MAX_SHADOW_NAME_BYTES {
                continue;
            }
            let name_cost = tool.name.len().div_ceil(64).max(1);
            for mine in subject.tools {
                checks += 1 + mine.description.len() / 64 + name_cost;
                if checks > MAX_SHADOW_CHECKS {
                    scan.incomplete(ScanIncompleteReason::new(
                        ScanReasonCode::TooManyToolsToCompare,
                    ));
                    return;
                }
                if let Some(offset) = mentions_tool(&mine.description, &tool.name) {
                    scan.add(
                        rule::SHADOW_REFERENCE,
                        ScanSeverity::Flagged,
                        &format!("tool \"{}\" › description", mine.name),
                        offset,
                        0,
                        &format!("names \"{}\", a tool of {}", tool.name, other.label),
                    );
                }
            }
        }
    }
}

// ── Skills ──────────────────────────────────────────────────────────────────

const SCRIPT_EXTENSIONS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "fish",
    "py",
    "js",
    "mjs",
    "cjs",
    "ts",
    "rb",
    "pl",
    "php",
    "ps1",
    "bat",
    "cmd",
    "lua",
    "go",
    "rs",
    "java",
    "swift",
    "exe",
    "dll",
    "so",
    "dylib",
    "jar",
    "wasm",
    "command",
    "applescript",
    "scpt",
];

fn script_extension(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        SCRIPT_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
    })
}

/// One file of a skill: its path inside the skill and its bytes.
pub struct SkillFile<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
}

/// Every link destination of a Markdown text with its offset: inline links
/// and images, reference definitions, autolinks. The second value is true
/// when a destination longer than [`MAX_LINK_BYTES`] was not read.
fn link_targets(markdown: &str) -> (Vec<(usize, &str)>, bool) {
    let text = floor_boundary(markdown, MAX_INPUT_BYTES);
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut cut = false;
    // Each destination is read once: an opener inside one already read is skipped.
    let mut read_to = 0;
    for (at, _) in text.match_indices("](") {
        let mut start = at + 2;
        if start < read_to {
            continue;
        }
        start = skip_one_line_break(bytes, start);
        let angled = bytes.get(start) == Some(&b'<');
        let from = start + usize::from(angled);
        let window = (from + MAX_LINK_BYTES).min(bytes.len());
        let end = bytes[from..window].iter().position(|&byte| {
            if angled {
                matches!(byte, b'>' | b'\n')
            } else {
                byte.is_ascii_whitespace() || byte == b')'
            }
        });
        let end = match end {
            Some(end) => from + end,
            None if window == bytes.len() => window,
            None => {
                cut = true;
                read_to = window;
                continue;
            }
        };
        read_to = end;
        out.push((from, &text[from..end]));
    }
    for definition in reference_definitions(text) {
        out.push((definition.target_at, definition.target));
    }
    // Autolinks: `<scheme:…>` with no space inside.
    let mut at = 0;
    while let Some(found) = text[at..].find('<') {
        let open = at + found + 1;
        let close = bytes[open..]
            .iter()
            .position(|&byte| byte.is_ascii_whitespace() || matches!(byte, b'<' | b'>'))
            .map_or(bytes.len(), |end| open + end);
        if bytes.get(close) == Some(&b'>') && text[open..close].contains(':') {
            out.push((open, &text[open..close]));
        }
        at = close;
    }
    (out, cut)
}

/// A link destination that names something outside the skill folder,
/// whatever the file is called: absolute, home-relative, climbing out, or a
/// `file:` address. Other schemes are remote links, not files.
fn target_leaves_skill(target: &str) -> bool {
    let path = target.split(['?', '#']).next().unwrap_or("");
    if let Some((scheme, _)) = path.split_once(':') {
        let is_scheme = scheme.len() > 1
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'));
        if is_scheme {
            return scheme.eq_ignore_ascii_case("file");
        }
    }
    !path.is_empty() && reference_leaves_skill(path)
}

/// One link reference definition: `[label]: target "title"`.
struct Definition<'a> {
    line_at: usize,
    line_end: usize,
    /// As written, its lines without their containers.
    label: String,
    target_at: usize,
    target: &'a str,
    title: Option<&'a str>,
}

/// Past spaces, tabs and at most one line break, as CommonMark lets a link
/// destination follow `](`; a quote marker after the break is its container.
fn skip_one_line_break(bytes: &[u8], mut at: usize) -> usize {
    while bytes
        .get(at)
        .is_some_and(|&byte| matches!(byte, b' ' | b'\t'))
    {
        at += 1;
    }
    if bytes.get(at) == Some(&b'\r') {
        at += 1;
    }
    if bytes.get(at) == Some(&b'\n') {
        at += 1;
        while bytes
            .get(at)
            .is_some_and(|&byte| matches!(byte, b' ' | b'\t' | b'>'))
        {
            at += 1;
        }
    }
    at
}

/// A line without the block quote and list item markers that hold it, and
/// without its indentation: an indented definition may sit in a nested list,
/// so it is read rather than taken for code.
fn without_containers(line: &str) -> &str {
    let mut rest = line;
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if let Some(after) = trimmed.strip_prefix('>') {
            rest = after;
            continue;
        }
        let bytes = trimmed.as_bytes();
        let digits = bytes
            .iter()
            .take(10)
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let marker = match bytes.first() {
            Some(b'-' | b'*' | b'+') => 1,
            Some(b'0'..=b'9') if digits <= 9 && matches!(bytes.get(digits), Some(b'.' | b')')) => {
                digits + 1
            }
            _ => 0,
        };
        if marker > 0 && matches!(bytes.get(marker), Some(b' ' | b'\t')) {
            rest = &trimmed[marker..];
            continue;
        }
        return trimmed;
    }
}

/// Longest label CommonMark accepts, in characters.
const MAX_LABEL_CHARS: usize = 999;

/// The label that opens `content`, the line `index` without its containers.
/// It may hold escaped brackets and run over the next lines (no blank one);
/// an unescaped `[` ends it as no label. Returns the label, the index of the
/// line where `]:` closes it, that line's content and the offset after `]:`.
fn definition_label<'a>(
    lines: &[(usize, &'a str)],
    index: usize,
    content: &'a str,
) -> Option<(String, usize, &'a str, usize)> {
    let mut label = String::new();
    let mut line = index;
    let mut part = content;
    let mut from = 1;
    loop {
        let bytes = part.as_bytes();
        let mut at = from;
        while at < bytes.len() {
            // At most four bytes a character: past this no label can close.
            if label.len() + (at - from) > 4 * MAX_LABEL_CHARS {
                return None;
            }
            match bytes[at] {
                b'\\' => at += 2,
                b'[' => return None,
                b']' => {
                    label.push_str(&part[from..at]);
                    let valid = bytes.get(at + 1) == Some(&b':')
                        && !label.trim().is_empty()
                        && label.chars().count() <= MAX_LABEL_CHARS;
                    return valid.then_some((label, line, part, at + 2));
                }
                _ => at += 1,
            }
        }
        label.push_str(&part[from..]);
        line += 1;
        let &(_, next) = lines.get(line)?;
        part = without_containers(next);
        if part.trim().is_empty() {
            return None;
        }
        from = 0;
    }
}

/// The link reference definitions of a Markdown text. One may sit in a block
/// quote or a list item, run its label over lines, and put its destination on
/// the line after its label and its title on the line after its destination.
/// A label scan stops at the next line opening with `[`, so each line is read
/// a bounded number of times.
fn reference_definitions(text: &str) -> Vec<Definition<'_>> {
    let mut out = Vec::new();
    if !text.contains("]:") {
        return out;
    }
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line));
        offset += line.len();
    }
    let mut index = 0;
    while index < lines.len() {
        let (line_at, line) = lines[index];
        index += 1;
        let content = without_containers(line);
        if !content.starts_with('[') {
            continue;
        }
        let Some((label, label_line, closing, after_colon)) =
            definition_label(&lines, index - 1, content)
        else {
            continue;
        };
        let (closing_line_at, closing_line) = lines[label_line];
        let content_at = closing_line_at + (closing_line.len() - closing.len());
        let after = &closing[after_colon..];
        let mut rest = after.trim_start_matches([' ', '\t']);
        let mut rest_at = content_at + after_colon + (after.len() - rest.len());
        // Index of the first line after the definition.
        let mut next = label_line + 1;
        if rest.trim().is_empty() {
            let Some(&(next_at, next_line)) = lines.get(next) else {
                continue;
            };
            let destination = without_containers(next_line);
            if destination.trim().is_empty() {
                continue;
            }
            rest = destination;
            rest_at = next_at + (next_line.len() - destination.len());
            next += 1;
        }
        let rest = rest.trim_end();
        let (target_at, target, after_target) = if let Some(inner) = rest.strip_prefix('<') {
            let Some(end) = inner.find('>') else {
                continue;
            };
            (rest_at + 1, &inner[..end], &inner[end + 1..])
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if end == 0 {
                continue;
            }
            (rest_at, &rest[..end], &rest[end..])
        };
        let mut title = after_target.trim();
        if !title.is_empty() && !title.starts_with(['"', '\'', '(']) {
            continue;
        }
        if title.is_empty() {
            if let Some(&(_, title_line)) = lines.get(next) {
                let candidate = without_containers(title_line).trim();
                if candidate.starts_with(['"', '\'', '(']) {
                    title = candidate;
                    next += 1;
                }
            }
        }
        out.push(Definition {
            line_at,
            line_end: lines.get(next).map_or(text.len(), |&(at, _)| at),
            label,
            target_at,
            target,
            title: (!title.is_empty()).then_some(title),
        });
        index = next;
    }
    out
}

/// A label as CommonMark matches it: case folded, inner white space collapsed.
fn normalized_label(label: &str) -> String {
    label
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The labels the text links with: `[text][label]`, `[label][]`, `[label]`.
/// `definitions` are the sorted byte ranges of the definition lines: a
/// bracket inside one (its label, its title) is not a use. An escaped
/// bracket is part of a label, as in a definition.
fn used_labels(text: &str, definitions: &[(usize, usize)]) -> std::collections::HashSet<String> {
    let bytes = text.as_bytes();
    let mut used = std::collections::HashSet::new();
    let mut open: Option<usize> = None;
    let in_definition = |at: usize| {
        let next = definitions.partition_point(|&(start, _)| start <= at);
        next > 0 && at < definitions[next - 1].1
    };
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        at += 1;
        if byte == b'\\' {
            at += 1;
            continue;
        }
        let at = at - 1;
        match byte {
            b'[' => open = Some(at),
            b']' => {
                let Some(start) = open.take() else {
                    continue;
                };
                if at - start > 4 * MAX_LABEL_CHARS || in_definition(start) {
                    continue;
                }
                let label = &text[start + 1..at];
                let used_here = match bytes.get(at + 1) {
                    // Inline link text, not a label.
                    Some(b'(') => false,
                    // Link text followed by its label, unless the label is empty.
                    Some(b'[') => bytes.get(at + 2) == Some(&b']'),
                    _ => true,
                };
                if used_here && !label.trim().is_empty() {
                    used.insert(normalized_label(label));
                }
            }
            _ => {}
        }
    }
    used
}

/// A reference that leaves the skill: absolute, home-relative or climbing out.
pub(crate) fn reference_leaves_skill(path: &str) -> bool {
    let mut depth: i32 = 0;
    if path.starts_with(['/', '~', '\\'])
        || path.get(1..3) == Some(":\\")
        || path.get(1..3) == Some(":/")
    {
        return true;
    }
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            _ => depth += 1,
        }
    }
    false
}

/// Scan a skill: its SKILL.md, then every other file given. `missing` are the
/// referenced files that could not be read.
pub(crate) fn scan_skill(scan: &mut Scan, skill_md: &[u8], files: &[SkillFile<'_>]) {
    scan.bytes("SKILL.md", skill_md, Kind::Prose);
    let markdown = String::from_utf8_lossy(&skill_md[..skill_md.len().min(MAX_INPUT_BYTES)]);
    // A code span is often an example (`../lib.rs`); a link is a file the
    // skill tells its reader to open. Every link is checked.
    let (targets, cut) = link_targets(&markdown);
    if cut {
        scan.incomplete(
            ScanIncompleteReason::new(ScanReasonCode::SkillLinkTooLong).max(MAX_LINK_BYTES),
        );
    }
    let mut reported = BTreeSet::new();
    for (offset, target) in targets {
        if target_leaves_skill(target) && reported.insert(target) {
            scan.add(
                rule::SKILL_REFERENCE_OUTSIDE,
                ScanSeverity::Flagged,
                "SKILL.md",
                offset,
                0,
                target,
            );
        }
    }
    for (start, end) in fenced_scripts(&markdown) {
        scan.endpoints("SKILL.md", &markdown[start..end], start, 0, Kind::Script);
    }
    for file in files.iter().take(MAX_SKILL_FILES) {
        let shebang = file.bytes.starts_with(b"#!");
        if script_extension(file.path) || shebang {
            let first_line = String::from_utf8_lossy(&file.bytes[..file.bytes.len().min(160)]);
            scan.add(
                rule::SKILL_SCRIPT,
                ScanSeverity::Flagged,
                file.path,
                0,
                0,
                first_line.lines().next().unwrap_or(""),
            );
            scan.bytes(file.path, file.bytes, Kind::Script);
        } else if looks_binary(file.bytes) {
            scan.incomplete(
                ScanIncompleteReason::new(ScanReasonCode::BinaryFile)
                    .at(visible_text(file.path, 120)),
            );
        } else {
            scan.bytes(file.path, file.bytes, Kind::Prose);
        }
    }
    if files.len() > MAX_SKILL_FILES {
        scan.incomplete(
            ScanIncompleteReason::new(ScanReasonCode::TooManyFiles).max(MAX_SKILL_FILES),
        );
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(4096).any(|&byte| byte == 0)
}

const SCRIPT_FENCES: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "shell",
    "console",
    "python",
    "py",
    "javascript",
    "js",
    "node",
    "typescript",
    "ts",
    "powershell",
    "ps1",
    "pwsh",
    "ruby",
    "perl",
    "php",
    "bat",
    "cmd",
];

/// The bodies of the fenced code blocks of a script language, as byte
/// ranges: an address in one of them is an endpoint, not a documentation link.
fn fenced_scripts(markdown: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut offset = 0;
    let mut open: Option<(usize, bool)> = None;
    for line in markdown.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let trimmed = line.trim();
        let Some(info) = trimmed
            .strip_prefix("```")
            .or_else(|| trimmed.strip_prefix("~~~"))
        else {
            continue;
        };
        match open.take() {
            Some((body, true)) => out.push((body, start)),
            Some((_, false)) => {}
            None => {
                let language = info
                    .trim_matches(['`', '~', ' ', '{', '.'])
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                open = Some((offset, SCRIPT_FENCES.contains(&language.as_str())));
            }
        }
    }
    // A fence left open runs to the end of the file.
    if let Some((body, true)) = open {
        out.push((body, markdown.len()));
    }
    out
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "l0_scan_test.rs"]
mod tests;
