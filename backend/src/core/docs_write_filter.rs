//! Anti-secret filter for agent writes targeting the project's docs/ tree.
//!
//! When an agent (Claude Code, Codex, …) writes to `docs/<subfolder>/X.md` to
//! capture project memory, it occasionally drags in content that should
//! NEVER end up committed: dumped `.env` lines, API tokens, SSH key
//! fragments, JWT bodies, etc. Agents have no built-in sense of
//! confidentiality — and the consequences are durable (git history,
//! PR review, multi-user share). Once a leak lands, it's painful.
//!
//! This module provides a pure-logic filter the runner calls on every
//! agent-modified file under the project's docs directory at step end.
//! Auditing never restores or deletes files. The workflow stops on rejected
//! changes, preserving the working tree and index for human inspection.
//!
//! ## Detection layers
//!
//! 1. **Memory-entry size cap** : `check_docs_write` retains the small-entry
//!    contract. The workflow audit checks project documents without this cap:
//!    a large architecture document is not evidence of a leak.
//! 2. **Regex denylist** : well-known secret prefixes (sk-, ghp_, AKIA,
//!    xox[bapr]-, …) and structural markers (PEM headers, JWT shapes).
//! 3. **High-entropy detector** : a 32+ char run of base64/hex mixing
//!    letters and digits. Its form cannot tell a token from an identifier
//!    (a dated id, a hash a document cites), so the workflow audit rejects
//!    nothing on it: it reports the lines as possible secrets and the step
//!    stands (KT-1796). `check_docs_write` still rejects on it.
//! 4. **Substring match against sensitive worktree files** : on entry
//!    the runner Bloom-prefixes the content of `.env*`, `*.pem`, `*.key`,
//!    `id_rsa*`, `credentials*`, `.aws/`, `.ssh/`. A write that contains
//!    any matching substring (≥ 12 chars) is rejected — catches the
//!    "agent grepped my .env then wrote a doc about it" failure mode.

use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Hard size cap for an entry. A memory fact rarely exceeds 2 KB; 8 KB
/// is a conservative ceiling that still catches accidental log dumps.
pub const MAX_ENTRY_BYTES: usize = 8 * 1024;

/// Substring length below which Bloom-check matches don't trigger a
/// reject. Prevents false positives on common short tokens (`PATH`,
/// `HOME`, etc. that happen to appear in env files).
const BLOOM_MIN_SUBSTRING_LEN: usize = 12;

/// High-entropy run length that triggers the entropy detector. 32 chars
/// of dense base64 ≈ 192 bits — well into "this is a token" territory.
const HIGH_ENTROPY_MIN_LEN: usize = 32;

/// Reasons a write to `docs/` can be rejected. Caller decides what to do
/// (fail the step and surface a secret-free diagnostic in run detail).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretRejection {
    /// Write exceeds `MAX_ENTRY_BYTES`. Field is the actual size.
    TooLarge { bytes: usize },
    /// Regex denylist matched. Field is the pattern that triggered; `line`
    /// is 1-based, like every `line` below.
    DenylistPattern { pattern: &'static str, line: usize },
    /// 32+ char high-entropy run detected. The run itself is never kept.
    HighEntropyRun { line: usize },
    /// Content matches a substring of a known sensitive worktree file.
    /// Field is the relative path of the source file.
    SensitiveFileSubstring { source: String, line: usize },
}

impl SecretRejection {
    /// Human-readable explanation for logs / UI.
    pub fn explain(&self) -> String {
        match self {
            SecretRejection::TooLarge { bytes } => {
                format!(
                    "write rejected: {} bytes exceeds the {}-byte memory cap",
                    bytes, MAX_ENTRY_BYTES
                )
            }
            SecretRejection::DenylistPattern { pattern, line } => {
                format!("write rejected: line {line} matches secret pattern {pattern:?}")
            }
            SecretRejection::HighEntropyRun { line } => format!(
                "write rejected: line {line} has a 32+ char high-entropy run (possible credential; content withheld)"
            ),
            SecretRejection::SensitiveFileSubstring { source, line } => format!(
                "write rejected: line {line} overlaps with a substring from sensitive file {source:?}"
            ),
        }
    }
}

/// Every detector, the size cap first. Returns on first reject. A memory
/// entry has no reader to warn: a possible secret is rejected too.
pub fn check_docs_write(
    content: &str,
    sensitive_substrings: &SensitiveSubstrings,
) -> Result<(), SecretRejection> {
    if content.len() > MAX_ENTRY_BYTES {
        return Err(SecretRejection::TooLarge {
            bytes: content.len(),
        });
    }
    check_docs_content(content, sensitive_substrings)?;
    match possible_secret_lines(content).first() {
        Some(&line) => Err(SecretRejection::HighEntropyRun { line }),
        None => Ok(()),
    }
}

/// A project document is not a small memory entry. Neither its length nor
/// the form of a long run is evidence of a leak: only a known secret format
/// or a value of a sensitive file rejects it. `possible_secret_lines` reports
/// the rest (KT-1796).
fn check_docs_content(
    content: &str,
    sensitive_substrings: &SensitiveSubstrings,
) -> Result<(), SecretRejection> {
    if let Some((pattern, offset)) = match_denylist(content) {
        let line = line_of(content, offset);
        return Err(SecretRejection::DenylistPattern { pattern, line });
    }
    if let Some((source, offset)) = sensitive_substrings.find(content) {
        let line = line_of(content, offset);
        return Err(SecretRejection::SensitiveFileSubstring { source, line });
    }
    if let Some((source, offset)) = sensitive_substrings.shared(content) {
        let line = line_of(content, offset);
        return Err(SecretRejection::SensitiveFileSubstring { source, line });
    }
    Ok(())
}

/// The 1-based lines holding a high-entropy run, each once, in order.
fn possible_secret_lines(content: &str) -> Vec<usize> {
    // One pass: the offsets come in order.
    let bytes = content.as_bytes();
    let (mut line, mut at) = (1, 0);
    let mut lines: Vec<usize> = Vec::new();
    for offset in high_entropy_runs(content) {
        line += bytes[at..offset].iter().filter(|b| **b == b'\n').count();
        at = offset;
        if lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines
}

/// 1-based line of a byte offset.
fn line_of(content: &str, offset: usize) -> usize {
    content.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// Regex denylist match. Returns the matched pattern name and the byte
/// offset of the match on hit.
pub(crate) fn match_denylist(content: &str) -> Option<(&'static str, usize)> {
    denylist_matches(content)
        .next()
        .map(|(name, start, _end)| (name, start))
}

/// Every denylist match of `content` as `(pattern name, start, end)` byte
/// offsets: first by pattern, then in document order.
fn denylist_matches(content: &str) -> impl Iterator<Item = (&'static str, usize, usize)> + '_ {
    static PATTERNS: &[(&str, &str)] = &[
        // Well-known token prefixes (vendor-attributable).
        ("sk-...", r"\bsk-[A-Za-z0-9_\-]{20,}"),
        ("ghp_/gho_/ghu_/ghs_/ghr_", r"\bgh[opusr]_[A-Za-z0-9]{30,}"),
        ("AKIA (AWS)", r"\bAKIA[0-9A-Z]{16}\b"),
        ("Slack xox[bapr]-", r"\bxox[baprs]-[A-Za-z0-9-]{10,}"),
        (
            "Stripe rk_/sk_live",
            r"\b(rk_live_|sk_live_)[A-Za-z0-9]{20,}",
        ),
        ("Atlassian ATATT", r"\bATATT[A-Za-z0-9_=\-]{30,}"),
        // Generic credential keywords with a value attached.
        (
            "api_key=...",
            r#"(?i)api[_-]?key\s*[:=]\s*["'][A-Za-z0-9_\-]{8,}"#,
        ),
        ("password=...", r#"(?i)password\s*[:=]\s*["'][^"']{4,}"#),
        (
            "token=...",
            r#"(?i)\btoken\s*[:=]\s*["'][A-Za-z0-9_\-\.]{16,}"#,
        ),
        (
            "secret=...",
            r#"(?i)\bsecret\s*[:=]\s*["'][A-Za-z0-9_\-]{8,}"#,
        ),
        ("bearer ...", r"(?i)bearer\s+[A-Za-z0-9_\-\.]{20,}"),
        // Structural markers — JWT, PEM, RSA private key.
        (
            "JWT body",
            r"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}",
        ),
        ("PEM private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
        ("OpenSSH private", r"-----BEGIN OPENSSH PRIVATE KEY-----"),
    ];
    static COMPILED: std::sync::OnceLock<Vec<(&str, regex_lite::Regex)>> =
        std::sync::OnceLock::new();
    let compiled = COMPILED.get_or_init(|| {
        PATTERNS
            .iter()
            .filter_map(|(name, regex)| Some((*name, regex_lite::Regex::new(regex).ok()?)))
            .collect()
    });
    compiled.iter().flat_map(move |(name, re)| {
        re.find_iter(content)
            .map(move |found| (*name, found.start(), found.end()))
    })
}

/// The byte offset of every contiguous run of ≥ 32 base64-or-hex characters
/// that mixes letters and digits.
fn high_entropy_runs(content: &str) -> Vec<usize> {
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    let bytes = content.as_bytes();
    for i in 0..=bytes.len() {
        if bytes.get(i).is_some_and(|&b| is_token_char(b as char)) {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            let run = &content[s..i];
            if is_long_mixed_run(run) {
                runs.push(s);
            }
        }
    }
    runs
}

/// A file yields the same substring twice in a row (a line, then the run
/// it is made of): looked for among the last entries only.
const DEDUP_WINDOW: usize = 8;

/// A sensitive file beyond this size is not a credential file.
const MAX_SENSITIVE_FILE_BYTES: usize = 4 * 1024 * 1024;

/// The readings of a sensitive file a document can quote from: its text,
/// the same without NUL bytes (UTF-16), and each with the escapes of a JSON
/// string undone (a key stored on one line).
fn sensitive_texts(bytes: &[u8]) -> Vec<String> {
    let mut texts = vec![String::from_utf8_lossy(bytes).into_owned()];
    if bytes.contains(&0) {
        let narrow: Vec<u8> = bytes.iter().copied().filter(|&b| b != 0).collect();
        texts.push(String::from_utf8_lossy(&narrow).into_owned());
    }
    let unescaped: Vec<String> = texts
        .iter()
        .filter(|text| text.contains('\\'))
        .map(|text| undo_json_escapes(text))
        .collect();
    texts.extend(unescaped);
    texts
}

/// `\n`, `\r`, `\/` and the `\uXXXX` of an ASCII character, as a JSON
/// serialiser writes them inside a string.
fn undo_json_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\\') {
        plain.push_str(&rest[..at]);
        let escape = &rest[at..];
        let ascii = escape
            .get(2..6)
            .filter(|_| escape.as_bytes().get(1) == Some(&b'u'))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .filter(u8::is_ascii);
        let (undone, length) = match (escape.as_bytes().get(1), ascii) {
            (_, Some(ascii)) => (ascii as char, 6),
            (Some(b'n'), _) => ('\n', 2),
            (Some(b'r'), _) => ('\r', 2),
            (Some(b'/'), _) => ('/', 2),
            _ => ('\\', 1),
        };
        plain.push(undone);
        rest = &escape[length..];
    }
    plain.push_str(rest);
    plain
}

/// A run long and mixed enough to be a token, as a whole or in a part
/// between `=` or `/`: a name glued to a value (`API_KEY=…`) does not
/// dilute it.
fn is_long_mixed_run(run: &str) -> bool {
    let long_mixed =
        |part: &str| part.len() >= HIGH_ENTROPY_MIN_LEN && mixes_digits_and_letters(part);
    long_mixed(run) || run.split('=').any(long_mixed) || run.split(['=', '/']).any(long_mixed)
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '+' | '=')
}

/// Both classes present, and digits ≥ 15% to rule out plain English /
/// kebab-case identifiers.
fn mixes_digits_and_letters(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut digits = 0;
    let mut alphas = 0;
    for &b in bytes {
        if b.is_ascii_digit() {
            digits += 1;
        } else if b.is_ascii_alphabetic() {
            alphas += 1;
        }
    }
    let total = bytes.len();
    if total == 0 {
        return false;
    }
    let digit_ratio = (digits as f32) / (total as f32);
    digits > 0 && alphas > 0 && digit_ratio >= 0.15
}

/// Bloom-style check : holds a set of substrings extracted from sensitive
/// worktree files, and lets the filter check if a write contains any.
///
/// We don't actually use a Bloom filter (HashSet is fine for the small N
/// of substrings we're tracking — typically a few hundred lines of env /
/// pem). The "Bloom" naming references the design intent of "fast
/// substring presence check at scale", in case we later swap impl.
#[derive(Clone)]
pub struct SensitiveSubstrings {
    /// Map: substring → file it came from. The substring is the value
    /// part of an `KEY=VALUE` line, the body of a PEM block, etc.
    /// Caller pre-extracts these on run start.
    entries: Vec<(String, String)>,
    /// The text of each sensitive file, with the file it came from: a long
    /// run of a document found in one is a known secret.
    texts: Vec<(String, String)>,
    /// Every 32-character window of the long runs of `texts`, hashed: what
    /// a document shares with one, whatever it is glued to.
    windows: HashSet<u64>,
}

/// What a document and a sensitive file share reads as a value, not as a
/// rule, a name or a path: six different characters, and either a digit
/// with a letter or letters whose case keeps changing.
fn reads_as_a_value(shared: &[u8]) -> bool {
    let mut seen = [false; 256];
    shared.iter().for_each(|&b| seen[b as usize] = true);
    let case_changes = shared
        .windows(2)
        .filter(|pair| {
            pair[0].is_ascii_alphabetic()
                && pair[1].is_ascii_alphabetic()
                && pair[0].is_ascii_uppercase() != pair[1].is_ascii_uppercase()
        })
        .count();
    let mixed = shared.iter().any(u8::is_ascii_digit) && shared.iter().any(u8::is_ascii_alphabetic);
    seen.iter().filter(|seen| **seen).count() >= 6 && (mixed || case_changes >= 8)
}

/// Every 32-character window of the long runs of `text`, hashed into `windows`.
fn index_windows(windows: &mut HashSet<u64>, text: &str) {
    let bytes = text.as_bytes();
    let mut start = 0;
    for end in 0..=bytes.len() {
        if bytes.get(end).is_some_and(|&b| is_token_char(b as char)) {
            continue;
        }
        if end - start >= HIGH_ENTROPY_MIN_LEN {
            for window in bytes[start..end].windows(HIGH_ENTROPY_MIN_LEN) {
                windows.insert(window_hash(window));
            }
        }
        start = end + 1;
    }
}

/// Whether the file `rel` (relative to the project, `name` its last part) holds a key
/// or credentials: read by the scan, never forgotten, even published. Any letter case:
/// a case-insensitive disk opens `.env.KEY` as `.env.key`.
fn holds_key_or_credentials(rel: &str, name: &str) -> bool {
    let (rel, name) = (rel.to_ascii_lowercase(), name.to_ascii_lowercase());
    name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".keys")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("credentials")
        || rel.contains(".aws/")
        || rel.contains(".ssh/")
}

/// Whether the sensitive file `source` (a path relative to the project) is a `.env*`
/// that holds no key: only those can be published defaults.
fn is_env_file(source: &str) -> bool {
    let name = source.rsplit('/').next().unwrap_or(source);
    is_env_name(name) && !holds_key_or_credentials(source, name)
}

fn is_env_name(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with(".env")
}

fn window_hash(window: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    window.hash(&mut hasher);
    hasher.finish()
}

impl SensitiveSubstrings {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            texts: Vec::new(),
            windows: HashSet::new(),
        }
    }

    /// Track the text of a sensitive file.
    fn add_text(&mut self, text: String, source: &str) {
        index_windows(&mut self.windows, &text);
        self.texts.push((text, source.to_string()));
    }

    /// Track what the sensitive file `source` holds: its long runs, whatever the syntax
    /// or the encoding around them, and the value of each `KEY=VALUE` line (or the line).
    fn add_file(&mut self, bytes: &[u8], source: &str) {
        if bytes.len() <= MAX_SENSITIVE_FILE_BYTES {
            for text in sensitive_texts(bytes) {
                self.add_text(text, source);
            }
        }
        let Ok(content) = std::str::from_utf8(bytes) else {
            return;
        };
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            // KEY=VALUE — keep VALUE.
            if let Some((_k, v)) = trimmed.split_once('=') {
                let v = v.trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
                if v.len() >= BLOOM_MIN_SUBSTRING_LEN {
                    self.add(v, source);
                    continue;
                }
            }
            // Otherwise, keep the raw line if long enough.
            if trimmed.len() >= BLOOM_MIN_SUBSTRING_LEN {
                self.add(trimmed, source);
            }
        }
    }

    /// Whether a `.env*` file is among the sources: only those can be published defaults.
    pub(crate) fn names_env_file(&self) -> bool {
        self.entries
            .iter()
            .chain(&self.texts)
            .any(|(_, source)| is_env_file(source))
    }

    /// Forget what a `.env*` file holds as it is published at a tip of the project's
    /// remote (KT-2280): already public, quoting it leaks nothing. The blobs are read
    /// from Kronn's private mirror, never from a ref of the worktree, which the worker
    /// moves at will. Nothing is forgotten when the project's place in its repository
    /// cannot be read; each such way out logs why (KT-2280).
    pub fn forget_published(&mut self, worktree: &Path, upstream: &UpstreamTips) {
        let sources: std::collections::BTreeSet<String> = self
            .entries
            .iter()
            .chain(&self.texts)
            .filter(|(_, source)| is_env_file(source))
            .map(|(_, source)| source.clone())
            .collect();
        if sources.is_empty() {
            return;
        }
        if upstream.tips.is_empty() {
            log_nothing_forgotten(upstream, "the remote has no known tip", true);
            return;
        }
        let sources: Vec<String> = sources.into_iter().collect();
        let Some(prefix) = project_prefix(worktree) else {
            log_nothing_forgotten(
                upstream,
                "the project's place in its repository cannot be read",
                true,
            );
            return;
        };
        // Judged at the path read too: a project under `.ssh/` would read a key file.
        let (sources, paths): (Vec<String>, Vec<String>) = sources
            .into_iter()
            .map(|source| {
                let path = format!("{prefix}{source}");
                (source, path)
            })
            .filter(|(_, path)| is_env_file(path))
            .unzip();
        if sources.is_empty() {
            log_nothing_forgotten(
                upstream,
                "each `.env*` path is a key file's path in the repository",
                false,
            );
            return;
        }
        let mut published: Vec<SensitiveSubstrings> =
            sources.iter().map(|_| SensitiveSubstrings::new()).collect();
        // One read per tip, whatever the number of sources; a blob larger than a
        // sensitive file is left out, its values then stay known.
        for tip in &upstream.tips {
            let read = blobs_at_commit(
                &upstream.mirror,
                tip,
                &paths,
                MAX_SENSITIVE_FILE_BYTES,
                &mut |at, blob| published[at].add_file(blob, &sources[at]),
            );
            if let Err(reason) = read {
                log_nothing_forgotten(upstream, reason, true);
                return;
            }
        }
        // Per source, the windows of what it publishes: a local copy that differs keeps
        // its own runs, not the published ones it still holds.
        let mut public_windows: HashMap<String, HashSet<u64>> = HashMap::new();
        for (source, published) in sources.into_iter().zip(published) {
            if published.entries.is_empty() && published.texts.is_empty() {
                continue;
            }
            {
                let values: HashSet<&str> =
                    published.entries.iter().map(|(v, _)| v.as_str()).collect();
                let texts: HashSet<&str> =
                    published.texts.iter().map(|(t, _)| t.as_str()).collect();
                self.entries
                    .retain(|(value, from)| *from != source || !values.contains(value.as_str()));
                self.texts
                    .retain(|(text, from)| *from != source || !texts.contains(text.as_str()));
            }
            public_windows.insert(source, published.windows);
        }
        if public_windows.is_empty() {
            return;
        }
        self.windows.clear();
        for (text, source) in &self.texts {
            let mut own = HashSet::new();
            index_windows(&mut own, text);
            if let Some(public) = public_windows.get(source) {
                own.retain(|window| !public.contains(window));
            }
            self.windows.extend(own);
        }
    }

    /// The sensitive file sharing with `content` a stretch that reads as a
    /// value (`reads_as_a_value`), and where. A stretch is every character
    /// covered by 32 in a row that a sensitive file holds, one after the
    /// other: a value whole, glued to a name, cut short or extended, held
    /// in one place of a file or across several.
    fn shared(&self, content: &str) -> Option<(String, usize)> {
        if self.windows.is_empty() {
            return None;
        }
        let bytes = content.as_bytes();
        let mut start = 0;
        for end in 0..=bytes.len() {
            if bytes.get(end).is_some_and(|&b| is_token_char(b as char)) {
                continue;
            }
            // Windows of this run; one turn more closes a stretch at its end.
            let windows = (end + 1 - start).saturating_sub(HIGH_ENTROPY_MIN_LEN);
            // First window of the stretch being followed.
            let mut first: Option<usize> = None;
            for at in start..=start + windows {
                let held = at < start + windows
                    && self
                        .windows
                        .contains(&window_hash(&bytes[at..at + HIGH_ENTROPY_MIN_LEN]));
                match (first, held) {
                    (None, true) => first = Some(at),
                    (Some(from), false) => {
                        first = None;
                        let stretch = from..at - 1 + HIGH_ENTROPY_MIN_LEN;
                        if !reads_as_a_value(&bytes[stretch.clone()]) {
                            continue;
                        }
                        // The hash only sorts: a text names the file.
                        let source = (from..at).find_map(|window| {
                            let window = &content[window..window + HIGH_ENTROPY_MIN_LEN];
                            let held = self.texts.iter().find(|(text, _)| text.contains(window));
                            held.map(|(_, source)| source.clone())
                        });
                        if let Some(source) = source {
                            return Some((source, from));
                        }
                    }
                    _ => {}
                }
            }
            start = end + 1;
        }
        None
    }

    /// Everything `other` tracks, added to this. A value two files hold is kept for
    /// each: a published `.env*` forgets its own copy only (KT-2280).
    pub fn extend_from(&mut self, other: &SensitiveSubstrings) {
        fn missing(
            known: &[(String, String)],
            other: &[(String, String)],
        ) -> Vec<(String, String)> {
            let known: HashSet<(&str, &str)> = known
                .iter()
                .map(|(value, source)| (value.as_str(), source.as_str()))
                .collect();
            other
                .iter()
                .filter(|(value, source)| !known.contains(&(value.as_str(), source.as_str())))
                .cloned()
                .collect()
        }
        let entries = missing(&self.entries, &other.entries);
        self.entries.extend(entries);
        let texts = missing(&self.texts, &other.texts);
        self.texts.extend(texts);
        self.windows.extend(&other.windows);
    }

    /// Add a substring associated with a source path.
    pub fn add(&mut self, substring: impl Into<String>, source: impl Into<String>) {
        let (s, source) = (substring.into(), source.into());
        if s.len() < BLOOM_MIN_SUBSTRING_LEN {
            return; // ignore short tokens — too false-positive-prone
        }
        if self
            .entries
            .iter()
            .rev()
            .take(DEDUP_WINDOW)
            .any(|(known, from)| *known == s && *from == source)
        {
            return;
        }
        self.entries.push((s, source));
    }

    /// Check if `content` contains any tracked sensitive substring.
    /// Returns the source path of the first match.
    pub fn matches(&self, content: &str) -> Option<String> {
        self.find(content).map(|(source, _)| source)
    }

    /// `matches`, with the byte offset of the match.
    fn find(&self, content: &str) -> Option<(String, usize)> {
        self.entries.iter().find_map(|(sub, src)| {
            content
                .find(sub.as_str())
                .map(|offset| (src.clone(), offset))
        })
    }

    /// Number of tracked substrings (mostly for telemetry / tests).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Default for SensitiveSubstrings {
    fn default() -> Self {
        Self::new()
    }
}

/// Walk a worktree and extract values from sensitive files. The runner
/// calls this once per run start; the resulting `SensitiveSubstrings`
/// is reused across all docs/ writes within that run.
///
/// Targets : `.env*`, `*.pem`, `*.key`, `*.keys`, `id_rsa*`, `credentials*`, plus
/// known credential paths (`.aws/credentials`, `.ssh/config`, etc.). We
/// extract the VALUE side of `KEY=VALUE` lines (env-style), the body of
/// PEM blocks, and any line ≥ `BLOOM_MIN_SUBSTRING_LEN` chars in raw
/// credential files.
pub fn scan_sensitive_files(worktree: &Path) -> SensitiveSubstrings {
    let mut subs = SensitiveSubstrings::new();

    walk_worktree(worktree, &mut |path: &Path| {
        let rel = path
            .strip_prefix(worktree)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let is_sensitive = is_env_name(name) || holds_key_or_credentials(&rel, name);
        // Every sensitive file is read, a `.env*` too: a default it shares with the
        // project's remote is forgotten at audit time, against the remote's own tips
        // (`forget_published`), never against a HEAD the worker can move (KT-2280).
        if !is_sensitive {
            return;
        }
        // Whatever the syntax or the encoding around it, a long run of a
        // sensitive file is a known secret: the audit only warns of the
        // runs it finds in none of them.
        if let Ok(bytes) = std::fs::read(path) {
            subs.add_file(&bytes, &rel);
        }
    });

    subs
}

/// Content identities, independent of HEAD/index status. No document contents
/// or credentials are retained in the snapshot: only SHA-256 fingerprints of
/// the whole file and of each of its lines.
#[derive(Default)]
pub struct DocsSnapshot {
    files: std::collections::BTreeMap<std::path::PathBuf, FileSnapshot>,
    /// Per document, the lines it holds at the tips of the project's remote,
    /// fetched into the private upstream mirror (KT-1498) and read from its
    /// objects before the step: a worktree shares its refs and its object
    /// directory, so nothing the repository holds can say what is upstream.
    /// Empty when no tip was given: the mirror is not available (fail closed).
    upstream: std::collections::BTreeMap<std::path::PathBuf, HashSet<[u8; 32]>>,
    /// Those tips, for the `.env*` defaults the audit forgets (KT-2280).
    upstream_tips: Option<UpstreamTips>,
}

struct FileSnapshot {
    fingerprint: [u8; 32],
    /// Fingerprints of the lines the file held. `None` when the file was too
    /// large to read: every line then counts as added.
    lines: Option<HashSet<[u8; 32]>>,
}

/// Fingerprint of a line without its line ending: a CRLF checkout and the LF
/// blobs of the upstream mirror hold the same lines.
fn line_fingerprint(line: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(line.strip_suffix('\r').unwrap_or(line).as_bytes()).into()
}

fn line_fingerprints(text: &str) -> HashSet<[u8; 32]> {
    text.split('\n').map(line_fingerprint).collect()
}

/// `text` with every line already present before the step blanked out. Line
/// numbers and byte offsets of the added lines stay those of the document.
/// A pattern that spans a newline needs the full text: see
/// [`added_denylist_match`].
fn added_lines_only(text: &str, before: &HashSet<[u8; 32]>) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if !before.contains(&line_fingerprint(line)) {
            out.push_str(line);
        }
    }
    out
}

/// The tips of the project's remote, fetched by the caller into the private
/// upstream mirror (KT-1498; `upstream_mirror::refresh`, never the `origin` of
/// the checkout). Their objects are read from `mirror`.
#[derive(Debug, Clone)]
pub struct UpstreamTips {
    pub mirror: std::path::PathBuf,
    pub tips: Vec<String>,
    /// The project whose remote this is, named in the audit's log lines (KT-2280).
    pub project: String,
}

/// KT-2280 — the line a published-default lookup that forgets nothing logs: the
/// project and the reason, never a value nor a file's content.
fn log_nothing_forgotten(upstream: &UpstreamTips, reason: &str, warn: bool) {
    const THEN: &str = "no published `.env*` default is trusted: every `.env*` file stays \
                        scanned (fail closed)";
    let project = upstream.project.as_str();
    if warn {
        tracing::warn!(
            target: "kronn::docs_write_filter",
            project,
            "document audit: {reason}; {THEN}"
        );
    } else {
        tracing::info!(
            target: "kronn::docs_write_filter",
            project,
            "document audit: {reason}; {THEN}"
        );
    }
}

/// A git command bound to the private mirror: its objects, refs and config are
/// Kronn's own, no worker can write them.
fn mirror_git(mirror: &Path) -> std::process::Command {
    // lane-git-allow: Kronn's own private mirror, never a worker's worktree.
    let mut cmd = crate::core::cmd::git_cmd();
    cmd.arg("--git-dir").arg(mirror).current_dir(mirror);
    cmd
}

/// Where the project `worktree` sits in its repository: `sub/`, or empty at its
/// root. Paths relative to the project are prefixed with it to read the mirror.
/// `None` when the worktree is refused or git cannot tell.
fn project_prefix(worktree: &Path) -> Option<String> {
    let out = crate::core::lane_git::git_output_without_drivers(
        worktree,
        &["rev-parse", "--show-prefix"],
        &[],
    )?;
    let prefix = String::from_utf8(out).ok()?;
    Some(prefix.trim_end_matches(['\n', '\r']).to_string())
}

/// The lines each document holds at the tips of `upstream`, read from the
/// private mirror's objects at the project's own place in the repository.
fn upstream_lines(
    worktree: &Path,
    upstream: &UpstreamTips,
    paths: &[std::path::PathBuf],
) -> std::collections::BTreeMap<std::path::PathBuf, HashSet<[u8; 32]>> {
    let mut merged: std::collections::BTreeMap<std::path::PathBuf, HashSet<[u8; 32]>> =
        std::collections::BTreeMap::new();
    if upstream.tips.is_empty() {
        return merged;
    }
    let Some(prefix) = project_prefix(worktree) else {
        return merged;
    };
    for tip in &upstream.tips {
        // Documents the tip holds and the checkout does not yet: a step that
        // rebases brings them in.
        let mut wanted = paths.to_vec();
        wanted.extend(upstream_document_paths(
            worktree,
            &upstream.mirror,
            tip,
            &prefix,
        ));
        wanted.sort();
        wanted.dedup();
        for (path, lines) in lines_at_commit(upstream, tip, &prefix, &wanted) {
            merged.entry(path).or_default().extend(lines);
        }
    }
    merged
}

/// The first denylist match of the full `text` that ends on a line the step
/// added: `(pattern, 1-based line of its end)`. Several patterns span a newline
/// (`password:` then the value on the next line): the keyword line may be known
/// while the value under it is not.
fn added_denylist_match(text: &str, before: &HashSet<[u8; 32]>) -> Option<(&'static str, usize)> {
    // Byte offset of the start of each line, computed once for every match.
    let starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    denylist_matches(text).find_map(|(name, start, end)| {
        // Every line the match covers counts: its value may sit between a
        // known keyword line and a known closing-quote line.
        let line_of = |at: usize| starts.partition_point(|s| *s <= at) - 1;
        let (first, last) = (line_of(start), line_of(end.saturating_sub(1).max(start)));
        (first..=last).find_map(|index| {
            let line = text[starts[index]..].split('\n').next()?;
            (!before.contains(&line_fingerprint(line))).then_some((name, index + 1))
        })
    })
}

/// The 1-based line of the first line the step added inside a PEM private key
/// block of the document, whose header it did not write. A block runs from its
/// `BEGIN ... PRIVATE KEY` line to its `END` line, or, when it has none, to the
/// first blank line after a body line (blank lines right under the header do
/// not close it). A header the step wrote itself is rejected by the
/// denylist already.
fn added_pem_body_line(text: &str, before: &HashSet<[u8; 32]>) -> Option<usize> {
    let mut inside = false;
    let mut seen_body = false;
    for (i, line) in text.split('\n').enumerate() {
        if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
            inside = true;
            seen_body = false;
            continue;
        }
        if !inside {
            continue;
        }
        if line.trim().is_empty() {
            if seen_body {
                inside = false;
            }
            continue;
        }
        if line.contains("-----END ") && line.contains("PRIVATE KEY") {
            inside = false;
            continue;
        }
        seen_body = true;
        if !before.contains(&line_fingerprint(line)) {
            return Some(i + 1);
        }
    }
    None
}

/// The documents of the project's docs directory that commit `tip` holds,
/// relative to the project (`prefix` its place in the repository), under the
/// same rules as [`document_paths`]. Empty when they cannot be listed.
fn upstream_document_paths(
    worktree: &Path,
    mirror: &Path,
    tip: &str,
    prefix: &str,
) -> Vec<std::path::PathBuf> {
    let docs_dir = crate::core::scanner::detect_docs_dir(worktree);
    let Ok(docs_rel) = docs_dir.strip_prefix(worktree) else {
        return Vec::new();
    };
    let Ok(output) = mirror_git(mirror)
        .args(["ls-tree", "-r", "-z", "--name-only", tip, "--"])
        .arg(Path::new(prefix).join(docs_rel))
        .env("LC_ALL", "C")
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|raw| !raw.is_empty())
        .filter_map(|raw| native_document_path(raw).ok())
        .filter_map(|path| Some(path.strip_prefix(prefix).ok()?.to_path_buf()))
        .filter(|path| {
            path.starts_with(docs_rel)
                && path
                    .components()
                    .all(|component| matches!(component, std::path::Component::Normal(_)))
                && !matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("AGENTS.md" | "index.md")
                )
        })
        .collect()
}

/// Fingerprints of the lines each of `paths` (relative to the project, `prefix`
/// its place in the repository) holds at commit `tip` of the private mirror of
/// `upstream`. A document missing at `tip`, unreadable or larger than the audit
/// buffer is left out.
fn lines_at_commit(
    upstream: &UpstreamTips,
    tip: &str,
    prefix: &str,
    paths: &[std::path::PathBuf],
) -> std::collections::BTreeMap<std::path::PathBuf, HashSet<[u8; 32]>> {
    let mut found = std::collections::BTreeMap::new();
    let named: Vec<(&std::path::PathBuf, String)> = paths
        .iter()
        .filter_map(|path| {
            Some((
                path,
                format!("{prefix}{}", path.to_str()?.replace('\\', "/")),
            ))
        })
        .collect();
    let names: Vec<String> = named.iter().map(|(_, name)| name.clone()).collect();
    // A tip the mirror cannot answer exempts only the lines it did hand back.
    let read = blobs_at_commit(
        &upstream.mirror,
        tip,
        &names,
        MAX_AUDIT_BUFFER_BYTES,
        &mut |at, body| {
            found.insert(
                named[at].0.clone(),
                line_fingerprints(document_text(body).as_ref()),
            );
        },
    );
    if let Err(reason) = read {
        tracing::warn!(
            target: "kronn::docs_write_filter",
            project = upstream.project.as_str(),
            "document audit: {reason}; an upstream line it did not read is not exempted (fail closed)"
        );
    }
    found
}

/// Each blob commit `tip` of the private repository `mirror` records at one of
/// `names`, handed to `found` with its index, in one `cat-file --batch` run. A name
/// missing at `tip`, holding no blob, larger than `max_bytes` or holding a line feed,
/// a carriage return (git drops a trailing one: another path) or a NUL is left out.
/// `Err` (the reason) when git cannot be started or its answers cannot be read: the
/// names not yet handed to `found` are then unread (KT-2280).
fn blobs_at_commit(
    mirror: &Path,
    tip: &str,
    names: &[String],
    max_bytes: usize,
    found: &mut dyn FnMut(usize, &[u8]),
) -> Result<(), &'static str> {
    use std::io::{BufRead, Read, Write};
    const NOT_STARTED: &str = "git cannot be started on the private mirror";
    let asked: Vec<usize> = (0..names.len())
        .filter(|&at| !names[at].contains(['\n', '\r', '\0']))
        .collect();
    if asked.is_empty() {
        return Ok(());
    }
    let Ok(mut child) = mirror_git(mirror)
        .args(["cat-file", "--batch"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return Err(NOT_STARTED);
    };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        return Err(NOT_STARTED);
    };
    let requests: String = asked
        .iter()
        .map(|&at| format!("{tip}:{}\n", names[at]))
        .collect();
    // Written from a thread: git answers while it reads, a full pipe would block.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(requests.as_bytes());
    });
    let mut reader = std::io::BufReader::new(stdout);
    // `all` stops at the first answer that cannot be read: git answers every name.
    let answered = asked.iter().all(|&at| {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 {
            return false;
        }
        let mut fields = header.split_whitespace().rev();
        let size = fields.next().and_then(|n| n.parse::<usize>().ok());
        let kind = fields.next();
        // `<spec> missing` has no body; any other answer has one, whatever its
        // type (a directory answers `tree`): skip it or it is read as a header.
        let (Some(size), Some(kind)) = (size, kind) else {
            return true;
        };
        // The body and git's line feed; a size that overflows stops the reading.
        let Some(framed) = size.checked_add(1) else {
            return false;
        };
        if kind != "blob" || size > max_bytes {
            let mut sink = std::io::sink();
            // A short body leaves the answers out of step: stop reading them.
            let drained = std::io::copy(&mut reader.by_ref().take(framed as u64), &mut sink);
            return drained.ok() == Some(framed as u64);
        }
        let mut body = vec![0u8; framed];
        if reader.read_exact(&mut body).is_err() || body.pop() != Some(b'\n') {
            return false;
        }
        found(at, &body);
        true
    });
    let _ = child.kill();
    let _ = child.wait();
    let _ = writer.join();
    if answered {
        Ok(())
    } else {
        Err("the private mirror's answers cannot be read")
    }
}

const MAX_AUDIT_BUFFER_BYTES: usize = 16 * 1024 * 1024;

struct DocumentRead {
    fingerprint: [u8; 32],
    content: Option<Vec<u8>>,
}

fn read_document(path: &Path, retain_content: bool) -> std::io::Result<Option<DocumentRead>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut hash = Sha256::new();
    let mut content = retain_content.then(Vec::new);
    let mut buffer = [0u8; 32 * 1024];
    loop {
        let count = match file.read(&mut buffer) {
            Ok(count) => count,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        if let Some(bytes) = content.as_mut() {
            if bytes.len().saturating_add(count) <= MAX_AUDIT_BUFFER_BYTES {
                bytes.extend_from_slice(&buffer[..count]);
            } else {
                content = None;
            }
        }
    }
    Ok(Some(DocumentRead {
        fingerprint: hash.finalize().into(),
        content,
    }))
}

/// Git -z emits native path bytes on Unix. Never decode them lossily for I/O.
fn native_document_path(raw: &[u8]) -> Result<std::path::PathBuf, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::ffi::OsStr::from_bytes(raw).into())
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(raw)
            .map(std::path::PathBuf::from)
            .map_err(|_| "Document path is not valid UTF-8; audit incomplete".to_string())
    }
}

/// Human-readable, project-relative diagnostic only; never used to open a file.
/// Escape the entire byte representation when a component needs escaping, so
/// distinct invalid names and literal backslashes cannot collapse to one label.
fn document_path_label(path: &Path) -> String {
    let parts: Vec<_> = path.components().map(|part| part.as_os_str()).collect();
    let plain: Option<Vec<_>> = parts.iter().map(|part| part.to_str()).collect();
    if let Some(plain) = plain {
        if plain
            .iter()
            .all(|part| !part.chars().any(|c| c == '\\' || c.is_control()))
        {
            return plain.join("/");
        }
    }
    let escaped = parts
        .iter()
        .map(|part| {
            part.as_encoded_bytes()
                .iter()
                .flat_map(|byte| byte.escape_ascii())
                .map(char::from)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("/");
    format!("[escaped path bytes] {escaped}")
}

fn document_paths(worktree: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    let docs_dir = crate::core::scanner::detect_docs_dir(worktree);
    let docs_rel = docs_dir
        .strip_prefix(worktree)
        .map_err(|_| "Document directory is outside its workspace".to_string())?;
    let output = crate::core::lane_git::git(worktree)?
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
        ])
        .arg(docs_rel)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("Cannot enumerate versioned documents: {e}"))?;
    if !output.status.success() {
        // The previous Git-status audit also did not inspect non-Git projects.
        if String::from_utf8_lossy(&output.stderr).starts_with("fatal: not a git repository") {
            return Ok(Vec::new());
        }
        return Err("Cannot enumerate documents with git ls-files; audit incomplete".into());
    }
    let mut paths = std::collections::BTreeSet::new();
    for raw in output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|raw| !raw.is_empty())
    {
        let path = native_document_path(raw)?;
        if !path.starts_with(docs_rel)
            || path
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err("Invalid project-relative document path".into());
        }
        if matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("AGENTS.md" | "index.md")
        ) {
            continue;
        }
        // Check each component: a tracked directory can have been replaced by
        // a symlink after checkout. Never traverse that link during the audit.
        let mut current = worktree.to_path_buf();
        let mut regular = true;
        for component in path.components() {
            current.push(component);
            match std::fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    regular = false;
                    break;
                }
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    regular = false;
                    break;
                }
                Err(e) => {
                    return Err(format!(
                        "Cannot inspect document {}: {e}",
                        document_path_label(&path)
                    ))
                }
            }
        }
        if regular && current.is_file() {
            paths.insert(path);
        }
    }
    Ok(paths.into_iter().collect())
}

/// Snapshot regular project documents without following symbolic links.
/// This is an observation boundary, not proof of which process wrote a file.
pub async fn snapshot_docs(worktree: &Path) -> Result<DocsSnapshot, String> {
    let worktree = worktree.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let mut snapshot = DocsSnapshot::default();
        let paths = document_paths(&worktree)?;
        for relative in paths {
            if let Some(document) = read_document(&worktree.join(&relative), true).map_err(|e| {
                format!(
                    "Cannot fingerprint document {}: {e}",
                    document_path_label(&relative)
                )
            })? {
                let lines = document
                    .content
                    .as_deref()
                    .map(|bytes| line_fingerprints(document_text(bytes).as_ref()));
                snapshot.files.insert(
                    relative,
                    FileSnapshot {
                        fingerprint: document.fingerprint,
                        lines,
                    },
                );
            }
        }
        Ok(snapshot)
    })
    .await
    .map_err(|e| format!("Document snapshot interrupted: {e}"))?
}

impl DocsSnapshot {
    /// Without a document there is nothing to compare, nor upstream to ask for.
    pub fn has_documents(&self) -> bool {
        !self.files.is_empty()
    }

    /// Read what the documents of the snapshot hold at the tips of `upstream`.
    pub async fn read_upstream(&mut self, root: &Path, up: &UpstreamTips) -> Result<(), String> {
        let (root, up) = (root.to_path_buf(), up.clone());
        let paths: Vec<_> = self.files.keys().cloned().collect();
        let tips = up.clone();
        self.upstream = tokio::task::spawn_blocking(move || upstream_lines(&root, &up, &paths))
            .await
            .map_err(|e| format!("Document snapshot interrupted: {e}"))?;
        self.upstream_tips = Some(tips);
        Ok(())
    }
}

/// What an audit found in the documents a step changed.
#[derive(Debug, Default)]
pub struct DocsAudit {
    /// Known secrets: the caller must fail the step.
    pub rejections: Vec<(String, SecretRejection)>,
    /// Per document, the lines holding a possible secret. They fail nothing:
    /// the caller tells the reader, who decides (KT-1796). The line a
    /// rejection names is not listed again.
    pub possible_secrets: Vec<(String, Vec<usize>)>,
    /// Every document the step changed or removed: what the caller knew of
    /// them before is replaced, what it knew of the others still holds.
    pub inspected: Vec<String>,
    /// Why some changed documents could not be read whole: the caller must
    /// fail the step, after telling what the others hold.
    pub incomplete: Vec<String>,
}

/// Inspect only lines added since the pre-step snapshot. Never mutate the
/// worktree or index: another process may have authored any observed change.
/// The caller must fail the step on rejection or an incomplete audit, and
/// show the possible secrets.
pub(crate) async fn audit_docs_writes(
    worktree: &Path,
    sensitive: &SensitiveSubstrings,
    before: &DocsSnapshot,
) -> Result<DocsAudit, String> {
    // KT-2280: a `.env*` value published at a tip of the remote is no secret.
    let published;
    let sensitive = match &before.upstream_tips {
        Some(up) if sensitive.names_env_file() => {
            let (mut known, root, up) = (sensitive.clone(), worktree.to_path_buf(), up.clone());
            published = tokio::task::spawn_blocking(move || {
                known.forget_published(&root, &up);
                known
            })
            .await
            .map_err(|e| format!("Published values read interrupted: {e}"))?;
            &published
        }
        _ => sensitive,
    };
    let mut audit = DocsAudit::default();
    let mut present = HashSet::new();
    let root = worktree.to_path_buf();
    let paths = tokio::task::spawn_blocking(move || document_paths(&root))
        .await
        .map_err(|e| format!("Document enumeration interrupted: {e}"))??;
    for path in paths {
        let absolute = worktree.join(&path);
        let document = tokio::task::spawn_blocking(move || read_document(&absolute, true))
            .await
            .map_err(|e| format!("Document read interrupted: {e}"))?;
        // One document that cannot be read never hides what the others hold.
        let document = match document {
            Ok(Some(document)) => document,
            Ok(None) => continue,
            Err(e) => {
                audit.incomplete.push(format!(
                    "Cannot audit changed document {}: {e}",
                    document_path_label(&path)
                ));
                present.insert(path);
                continue;
            }
        };
        present.insert(path.clone());
        let previous = before.files.get(&path);
        if previous.map(|file| &file.fingerprint) == Some(&document.fingerprint) {
            continue;
        }
        let Some(bytes) = document.content else {
            audit.incomplete.push(format!(
                "Changed document {} exceeds the 16 MiB audit buffer; content was not inspected and the file was preserved",
                document_path_label(&path)
            ));
            continue;
        };
        let content = document_text(&bytes);
        // Only the lines the step added are inspected: a line the document
        // already held, or holds at the upstream tip (brought by a rebase),
        // is not the step's doing. Both were read before the step. A
        // document too large to fingerprint before the step is inspected
        // whole.
        let known = match (
            previous.map(|file| file.lines.as_ref()),
            before.upstream.get(&path).cloned(),
        ) {
            (Some(None), _) => None,
            (Some(Some(lines)), Some(mut upstream)) => {
                upstream.extend(lines.iter().copied());
                Some(std::borrow::Cow::Owned(upstream))
            }
            (Some(Some(lines)), None) => Some(std::borrow::Cow::Borrowed(lines)),
            (None, upstream) => upstream.map(std::borrow::Cow::Owned),
        };
        let full = content.clone();
        let added;
        let content = match &known {
            Some(lines) => {
                added = added_lines_only(content.as_ref(), lines);
                added.as_str()
            }
            None => content.as_ref(),
        };
        audit.inspected.push(document_path_label(&path));
        // A header the document already held is blanked above: a key body
        // the step adds under it is still a private key.
        let pem_line = known
            .as_ref()
            .and_then(|lines| added_pem_body_line(full.as_ref(), lines));
        // A keyword line the document already held hides, once blanked, the
        // value added under it: patterns that span a newline run on the full
        // text and count when they end on an added line.
        let spanning = known
            .as_ref()
            .and_then(|lines| added_denylist_match(full.as_ref(), lines));
        // Only the first known secret is named: every line worth a look is
        // told, the rejected one too (it can hold another run).
        let lines = possible_secret_lines(content);
        if let Err(reason) = check_docs_content(content, sensitive) {
            audit.rejections.push((document_path_label(&path), reason));
        } else if let Some((pattern, line)) = spanning {
            audit.rejections.push((
                document_path_label(&path),
                SecretRejection::DenylistPattern { pattern, line },
            ));
        } else if let Some(line) = pem_line {
            audit.rejections.push((
                document_path_label(&path),
                SecretRejection::DenylistPattern {
                    pattern: "PEM private key",
                    line,
                },
            ));
        }
        if !lines.is_empty() {
            audit
                .possible_secrets
                .push((document_path_label(&path), lines));
        }
    }
    // Gone since the snapshot: what was known of them no longer holds.
    let removed = before.files.keys().filter(|path| !present.contains(*path));
    audit
        .inspected
        .extend(removed.map(|path| document_path_label(path)));
    Ok(audit)
}

/// [`audit_docs_writes`], run again with the remote's tips when the snapshot has
/// none and the audit rejects a value of a `.env*`: only the tips tell a published
/// default from a secret (KT-2280). `tips` asks the remote then, not before.
pub async fn audit_docs_writes_asking_upstream<F, Fut>(
    worktree: &Path,
    sensitive: &SensitiveSubstrings,
    before: &mut DocsSnapshot,
    tips: F,
) -> Result<DocsAudit, String>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<UpstreamTips>>,
{
    let audit = audit_docs_writes(worktree, sensitive, before).await?;
    let rejects_an_env_value = audit.rejections.iter().any(|(_, reason)| {
        matches!(reason, SecretRejection::SensitiveFileSubstring { source, .. } if is_env_file(source))
    });
    if before.upstream_tips.is_some() || !rejects_an_env_value {
        return Ok(audit);
    }
    match tips().await {
        Some(up) => {
            before.upstream_tips = Some(up);
            audit_docs_writes(worktree, sensitive, before).await
        }
        None => Ok(audit),
    }
}

/// The text of a document as its reader sees it: a byte-order mark and NUL
/// bytes dropped (UTF-16), bytes that are no UTF-8 replaced. Lines keep
/// their numbers. No document is set aside as binary: what tells text from
/// an image also hides text in another script or a pasted terminal capture.
fn document_text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    let bytes = match bytes {
        [0xff, 0xfe, rest @ ..] | [0xfe, 0xff, rest @ ..] => rest,
        _ => bytes,
    };
    let text = String::from_utf8_lossy(bytes);
    if text.contains('\0') {
        return text.replace('\0', "").into();
    }
    text
}

/// Recursively walk a directory, calling `cb` on each FILE. Skips
/// `.git/`, `node_modules/`, `target/`, `vendor/` to keep scanning
/// fast on large repos.
/// Every real directory before a linked one: a directory both reach is named by its
/// own path, whatever order the entries come in.
fn walk_worktree(root: &Path, cb: &mut dyn FnMut(&Path)) {
    let mut visited = HashSet::new();
    let mut links = std::collections::VecDeque::new();
    walk_directory(root, &mut visited, &mut links, cb);
    while let Some(link) = links.pop_front() {
        walk_directory(&link, &mut visited, &mut links, cb);
    }
}

fn walk_directory(
    dir: &Path,
    visited: &mut HashSet<std::path::PathBuf>,
    links: &mut std::collections::VecDeque<std::path::PathBuf>,
    cb: &mut dyn FnMut(&Path),
) {
    // Walked once whatever the path: two links to `.` would name it under ever longer ones.
    let Ok(real) = dir.canonicalize() else {
        return;
    };
    if !visited.insert(real) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            ".git" | "node_modules" | "target" | "vendor" | ".kronn" | "dist" | "build"
        ) {
            continue;
        }
        if path.is_dir() {
            if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                links.push_back(path);
            } else {
                walk_directory(&path, visited, links, cb);
            }
        } else if path.is_file() {
            cb(&path);
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn fixture_git(root: &Path, args: &[&str]) -> Vec<u8> {
        let output = std::process::Command::new("git")
            .arg("-c")
            .arg("user.name=Audit Test")
            .arg("-c")
            .arg("user.email=audit@example.invalid")
            .args(args)
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    /// A private mirror (under `scratch`) holding `rev` of `root` as the tip
    /// of the remote, as `upstream_mirror::refresh` leaves it.
    fn fixture_remote(root: &Path, rev: &str, scratch: &Path) -> UpstreamTips {
        let mirror = scratch.join("mirror.git");
        std::fs::create_dir(&mirror).unwrap();
        fixture_git(&mirror, &["init", "-q", "--bare"]);
        fixture_git(
            root,
            &[
                "push",
                "-q",
                mirror.to_str().unwrap(),
                &format!("{rev}:refs/upstream/default"),
            ],
        );
        let tip = fixture_git(&mirror, &["rev-parse", "refs/upstream/default"]);
        UpstreamTips {
            mirror,
            tips: vec![String::from_utf8(tip).unwrap().trim().to_string()],
            project: "fixture-project".to_string(),
        }
    }

    /// The pre-step snapshot as the runner takes it: the documents, then what
    /// they hold at the tips of `remote` (`read_upstream`).
    async fn snapshot_with_upstream(root: &Path, remote: &UpstreamTips) -> DocsSnapshot {
        let mut snapshot = snapshot_docs(root).await.unwrap();
        snapshot.read_upstream(root, remote).await.unwrap();
        snapshot
    }

    /// A repo on `work` whose `docs/guide.md` holds `# Guide`, committed as `base`.
    fn fixture_guide_repo(root: &Path) -> std::path::PathBuf {
        fixture_git(root, &["init", "-q", "-b", "work"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let path = root.join("docs/guide.md");
        std::fs::write(&path, "# Guide\n").unwrap();
        fixture_git(root, &["add", "docs"]);
        fixture_git(root, &["commit", "-q", "-m", "base"]);
        path
    }

    /// A bare `git init` with an empty `docs/`; the path of `docs/guide.md`.
    fn fixture_plain_docs(root: &Path) -> std::path::PathBuf {
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        root.join("docs/guide.md")
    }

    async fn audit_without_sensitive(root: &Path, before: &DocsSnapshot) -> DocsAudit {
        audit_docs_writes(root, &SensitiveSubstrings::new(), before)
            .await
            .unwrap()
    }

    /// Exactly one rejection: a denylist pattern, at `line`.
    fn assert_denylist_leak_at(audit: &DocsAudit, line: usize) {
        assert!(matches!(
            audit.rejections.as_slice(),
            [(_, SecretRejection::DenylistPattern { line: l, .. })] if *l == line
        ));
    }

    fn leak_sensitive() -> SensitiveSubstrings {
        let mut sensitive = SensitiveSubstrings::new();
        sensitive.add("some-long-sensitive-value", "application/.env");
        sensitive
    }

    fn assert_nothing_flagged(audit: &DocsAudit) {
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        assert!(
            audit.possible_secrets.is_empty(),
            "{:?}",
            audit.possible_secrets
        );
    }

    /// Exactly one rejection: the sensitive-file substring, at `line`.
    fn assert_substring_leak_at(audit: &DocsAudit, line: usize) {
        assert_eq!(audit.rejections.len(), 1, "{:?}", audit.rejections);
        assert!(matches!(
            audit.rejections[0].1,
            SecretRejection::SensitiveFileSubstring { line: l, .. } if l == line
        ));
    }

    #[tokio::test]
    async fn audit_preserves_preexisting_tracked_staged_and_untracked_documents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("docs")).unwrap();
        fixture_git(root, &["init", "-q"]);
        std::fs::write(root.join("docs/architecture.md"), "committed version\n").unwrap();
        fixture_git(root, &["add", "docs/architecture.md"]);
        fixture_git(root, &["commit", "-q", "-m", "fixture"]);
        let staged = "staged human architecture\n".repeat(600);
        std::fs::write(root.join("docs/architecture.md"), &staged).unwrap();
        fixture_git(root, &["add", "docs/architecture.md"]);
        let working = format!("{staged}uncommitted human paragraph\n");
        let untracked = "untracked release map\n".repeat(600);
        std::fs::write(root.join("docs/architecture.md"), &working).unwrap();
        std::fs::write(root.join("docs/release map.tsv"), &untracked).unwrap();
        let index_before = fixture_git(root, &["show", ":docs/architecture.md"]);
        let status_before = fixture_git(root, &["status", "--porcelain=v1", "-uall"]);
        let before = snapshot_docs(root).await.unwrap();
        let rejected = audit_rejections(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert!(
            rejected.is_empty(),
            "preexisting writes are not owned by this step"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("docs/architecture.md")).unwrap(),
            working
        );
        assert_eq!(
            std::fs::read_to_string(root.join("docs/release map.tsv")).unwrap(),
            untracked
        );
        assert_eq!(
            fixture_git(root, &["show", ":docs/architecture.md"]),
            index_before
        );
        assert_eq!(
            fixture_git(root, &["status", "--porcelain=v1", "-uall"]),
            status_before
        );
    }

    #[cfg(unix)] // builds paths from raw bytes with std::os::unix::ffi::OsStrExt
    #[test]
    fn native_document_paths_preserve_bytes_and_diagnostics_distinguish_names() {
        use std::os::unix::ffi::OsStrExt;
        for (raw, label) in [
            ("docs/déjà présent.md".as_bytes(), "docs/déjà présent.md"),
            (
                &b"docs/notes-\xff.md"[..],
                r"[escaped path bytes] docs/notes-\xff.md",
            ),
            (
                &b"docs/notes-\xfe.md"[..],
                r"[escaped path bytes] docs/notes-\xfe.md",
            ),
            (
                &b"docs/notes-\\xff.md"[..],
                r"[escaped path bytes] docs/notes-\\xff.md",
            ),
            (
                &b"docs/line\nbreak.md"[..],
                r"[escaped path bytes] docs/line\nbreak.md",
            ),
            (
                "docs/notes-\u{fffd}.md".as_bytes(),
                "docs/notes-\u{fffd}.md",
            ),
        ] {
            let path = native_document_path(raw).unwrap();
            assert_eq!(path.as_os_str().as_bytes(), raw);
            assert_eq!(document_path_label(&path), label);
        }
    }

    // The filesystem must accept arbitrary filename bytes. The local macOS
    // test volume rejects their creation with EILSEQ; pure conversions above
    // still run there. This fixture is qualified on Linux, not silently skipped.
    #[cfg(target_os = "linux")] // builds non-UTF-8 names from raw bytes with std::os::unix::ffi::OsStrExt
    #[tokio::test]
    async fn audit_handles_non_utf8_names_without_lossy_access_or_index_changes() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let relative = Path::new(std::ffi::OsStr::from_bytes(b"docs/notes-\xff.md"));
        let path = root.join(relative);
        // A lossy conversion would alias this DIFFERENT, valid UTF-8 name.
        let unicode = root.join("docs/notes-\u{fffd}.md");
        std::fs::write(&path, "committed notes\n").unwrap();
        std::fs::write(&unicode, "separate Unicode document\n").unwrap();
        fixture_git(root, &["add", "docs"]);
        fixture_git(root, &["commit", "-q", "-m", "fixture"]);
        std::fs::write(&path, "staged human notes\n").unwrap();
        fixture_git(root, &["add", "docs"]);
        let working = "preexisting human architecture\n".repeat(600);
        std::fs::write(&path, &working).unwrap();
        let index_before = fixture_git(root, &["ls-files", "--stage", "-z"]);

        let before = snapshot_docs(root).await.unwrap();
        assert!(before.files.contains_key(relative));
        assert!(audit_rejections(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), working.as_bytes());
        assert_eq!(
            fixture_git(root, &["ls-files", "--stage", "-z"]),
            index_before
        );

        let fake_secret = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
        std::fs::write(&path, fake_secret).unwrap();
        let fresh = root.join(std::ffi::OsStr::from_bytes(b"docs/notes-\xfe.md"));
        std::fs::write(&fresh, fake_secret).unwrap();
        let rejected = audit_rejections(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert_eq!(rejected.len(), 2);
        for expected in [
            r"[escaped path bytes] docs/notes-\xfe.md",
            r"[escaped path bytes] docs/notes-\xff.md",
        ] {
            assert!(
                rejected.iter().any(|(label, _)| label == expected),
                "{rejected:?}"
            );
        }
        for file in [&path, &fresh] {
            assert_eq!(std::fs::read(file).unwrap(), fake_secret.as_bytes());
        }
        assert_eq!(
            std::fs::read_to_string(&unicode).unwrap(),
            "separate Unicode document\n"
        );
        assert_eq!(
            fixture_git(root, &["ls-files", "--stage", "-z"]),
            index_before
        );

        // Incomplete-audit diagnostics must identify the exact same path too.
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len((MAX_AUDIT_BUFFER_BYTES + 1) as u64)
            .unwrap();
        // The document that cannot be read whole is told apart, and never
        // hides the known secret of the other one.
        let audit = audit_docs_writes(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        let [error] = audit.incomplete.as_slice() else {
            panic!("{:?}", audit.incomplete);
        };
        assert!(error.contains(r"[escaped path bytes] docs/notes-\xff.md"));
        assert!(error.contains("content was not inspected and the file was preserved"));
        let [(rejected, _)] = audit.rejections.as_slice() else {
            panic!("{:?}", audit.rejections);
        };
        assert_eq!(rejected, r"[escaped path bytes] docs/notes-\xfe.md");
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            (MAX_AUDIT_BUFFER_BYTES + 1) as u64
        );
        assert_eq!(
            fixture_git(root, &["ls-files", "--stage", "-z"]),
            index_before
        );
    }

    #[tokio::test]
    async fn audit_checks_changed_content_without_erasing_concurrent_or_new_writes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let old = root.join("docs/déjà présent.md");
        std::fs::write(&old, "human notes before the step\n").unwrap();
        let before = snapshot_docs(root).await.unwrap();
        let unsafe_content = "documentation example: sk-1234567890abcdefghijklmnopqrstuvwxyz";
        std::fs::write(&old, unsafe_content).unwrap();
        let fresh = root.join("docs/new report.md");
        std::fs::write(&fresh, unsafe_content).unwrap();
        let large = root.join("docs/architecture.md");
        let large_content = "ordinary architecture documentation, no credentials\n".repeat(1000);
        std::fs::write(&large, &large_content).unwrap();
        let rejected = audit_rejections(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert_eq!(rejected.len(), 2, "large legitimate documents are accepted");
        assert!(rejected.iter().any(|(p, _)| p == "docs/déjà présent.md"));
        assert!(rejected.iter().any(|(p, _)| p == "docs/new report.md"));
        assert_eq!(std::fs::read_to_string(old).unwrap(), unsafe_content);
        assert_eq!(std::fs::read_to_string(fresh).unwrap(), unsafe_content);
        assert_eq!(std::fs::read_to_string(large).unwrap(), large_content);
        for (_, reason) in rejected {
            assert!(!reason.explain().contains("1234567890"));
        }
    }

    #[tokio::test]
    async fn audit_detects_new_docs_directory_and_preserves_binary_assets() {
        let dir = tempfile::tempdir().unwrap();
        fixture_git(dir.path(), &["init", "-q"]);
        let before = snapshot_docs(dir.path()).await.unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/diagram.bin"), [0xff, 0x80, 0]).unwrap();
        std::fs::write(
            dir.path().join("docs/new.md"),
            "sk-1234567890abcdefghijklmnopqrstuvwxyz",
        )
        .unwrap();
        let rejected = audit_rejections(dir.path(), &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].0, "docs/new.md");
        assert_eq!(
            std::fs::read(dir.path().join("docs/diagram.bin")).unwrap(),
            [0xff, 0x80, 0]
        );
    }

    #[test]
    fn entropy_diagnostic_is_secret_free_and_unicode_safe() {
        let candidate = format!("{}x", "abcd1234".repeat(4));
        let content = format!("{candidate}éééééééééééééééééééé");
        let rejection = check_docs_write(&content, &SensitiveSubstrings::new()).unwrap_err();
        assert!(!rejection.explain().contains(&candidate));
    }

    #[tokio::test]
    async fn audit_excludes_ignored_files_but_checks_tracked_and_committed_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join("docs/generated")).unwrap();
        std::fs::write(root.join(".gitignore"), "docs/generated/\n").unwrap();
        let tracked = root.join("docs/generated/tracked.md");
        std::fs::write(&tracked, "original documentation").unwrap();
        fixture_git(root, &["add", "-f", "docs/generated/tracked.md"]);
        fixture_git(root, &["commit", "-q", "-m", "fixture"]);
        let before = snapshot_docs(root).await.unwrap();
        let fake_secret = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
        std::fs::write(&tracked, fake_secret).unwrap();
        std::fs::write(root.join("docs/generated/ignored.md"), fake_secret).unwrap();
        std::fs::write(root.join("docs/committed.md"), fake_secret).unwrap();
        fixture_git(
            root,
            &[
                "add",
                "-f",
                "docs/committed.md",
                "docs/generated/tracked.md",
            ],
        );
        fixture_git(root, &["commit", "-q", "-m", "change during step"]);
        let rejected = audit_rejections(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert_eq!(
            rejected
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["docs/committed.md", "docs/generated/tracked.md"]
        );
        let after = snapshot_docs(root).await.unwrap();
        assert_eq!(
            after.files.len(),
            2,
            "ignored untracked files must not be fingerprinted"
        );
        for path in [
            "docs/committed.md",
            "docs/generated/tracked.md",
            "docs/generated/ignored.md",
        ] {
            assert_eq!(
                std::fs::read_to_string(root.join(path)).unwrap(),
                fake_secret
            );
        }
        assert_eq!(
            fixture_git(root, &["show", ":docs/generated/tracked.md"]),
            fake_secret.as_bytes()
        );
    }

    #[tokio::test]
    async fn audit_bounds_changed_content_without_rejecting_unchanged_large_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let path = root.join("docs/large.md");
        std::fs::write(&path, vec![b'a'; MAX_AUDIT_BUFFER_BYTES]).unwrap();
        let document = read_document(&path, true).unwrap().unwrap();
        assert_eq!(document.content.unwrap().len(), MAX_AUDIT_BUFFER_BYTES);
        let before = snapshot_docs(root).await.unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len((MAX_AUDIT_BUFFER_BYTES + 1) as u64).unwrap();
        let audit = audit_docs_writes(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        let [error] = audit.incomplete.as_slice() else {
            panic!("{:?}", audit.incomplete);
        };
        assert!(error.contains("16 MiB audit buffer"));
        assert!(error.contains("file was preserved"));
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            (MAX_AUDIT_BUFFER_BYTES + 1) as u64
        );
        assert!(read_document(&path, true)
            .unwrap()
            .unwrap()
            .content
            .is_none());
        let unchanged = snapshot_docs(root).await.unwrap();
        assert!(
            audit_rejections(root, &SensitiveSubstrings::new(), &unchanged)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn audit_preserves_non_git_projects_without_inspecting_them() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        let before = snapshot_docs(dir.path()).await.unwrap();
        let path = dir.path().join("docs/new.md");
        let fake_secret = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
        std::fs::write(&path, fake_secret).unwrap();
        assert!(
            audit_rejections(dir.path(), &SensitiveSubstrings::new(), &before)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), fake_secret);
    }

    #[tokio::test]
    async fn audit_tolerates_documents_removed_during_the_step() {
        let dir = tempfile::tempdir().unwrap();
        fixture_git(dir.path(), &["init", "-q"]);
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        let path = dir.path().join("docs/temporary.md");
        std::fs::write(&path, "ordinary document").unwrap();
        let before = snapshot_docs(dir.path()).await.unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(
            read_document(&path, false).unwrap().is_none(),
            "a listed file can vanish before open"
        );
        assert!(
            audit_rejections(dir.path(), &SensitiveSubstrings::new(), &before)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(!path.exists(), "audit never restores deleted files");
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[tokio::test]
    async fn audit_does_not_follow_document_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        fixture_git(dir.path(), &["init", "-q"]);
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        let path = outside.path().join("private.md");
        let original = "sk-1234567890abcdefghijklmnopqrstuvwxyz";
        std::fs::write(&path, original).unwrap();
        let before = snapshot_docs(dir.path()).await.unwrap();
        std::os::unix::fs::symlink(&path, dir.path().join("docs/link.md")).unwrap();
        assert!(
            audit_rejections(dir.path(), &SensitiveSubstrings::new(), &before)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[tokio::test]
    async fn audit_ignores_lines_present_before_the_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let known = "Origin: https://internal.example/v1/some-long-sensitive-value";
        let entropy = format!("Value {BASE64_TOKEN} here.");
        let path = root.join("docs/guide.md");
        std::fs::write(&path, format!("# Guide\n{known}\n{entropy}\n")).unwrap();
        let sensitive = leak_sensitive();
        let before = snapshot_docs(root).await.unwrap();

        // The step edits another line: the old ones are not its doing.
        std::fs::write(&path, format!("# Guide\nNew prose.\n{known}\n{entropy}\n")).unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_nothing_flagged(&audit);

        // The step adds the same substring and another run: both are seen,
        // at their real lines.
        std::fs::write(
            &path,
            format!(
                "# Guide\n{known}\n{entropy}\nCopy: some-long-sensitive-value\nAlso {HEX_TOKEN}\n"
            ),
        )
        .unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_eq!(audit.rejections.len(), 1);
        assert!(matches!(
            audit.rejections[0].1,
            SecretRejection::SensitiveFileSubstring { line: 4, .. }
        ));
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/guide.md".to_string(), vec![5])]
        );
    }

    // A step that rebases on origin's default branch brings documents and
    // lines it did not write: they are already upstream and fail nothing,
    // in a document the step also edits as in one it never touched.
    #[tokio::test]
    async fn audit_ignores_lines_a_rebase_brings_from_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_guide_repo(root);
        let known = "Origin: https://internal.example/v1/some-long-sensitive-value";
        let entropy = format!("Value {BASE64_TOKEN} here.");
        std::fs::write(&path, format!("# Guide\n{known}\n")).unwrap();
        std::fs::write(root.join("docs/notes.md"), format!("{entropy}\n")).unwrap();
        fixture_git(root, &["add", "docs"]);
        fixture_git(root, &["commit", "-q", "-m", "upstream"]);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let up = String::from_utf8(fixture_git(root, &["rev-parse", "HEAD"])).unwrap();
        fixture_git(root, &["reset", "-q", "--hard", "HEAD~1"]);
        let sensitive = leak_sensitive();
        let before = snapshot_with_upstream(root, &remote).await;

        // The step rebases: both documents now hold upstream lines.
        fixture_git(root, &["reset", "-q", "--hard", up.trim()]);
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_nothing_flagged(&audit);

        // What the step itself adds is still seen, in either document.
        std::fs::write(
            &path,
            format!("# Guide\n{known}\nCopy: some-long-sensitive-value\n"),
        )
        .unwrap();
        std::fs::write(
            root.join("docs/notes.md"),
            format!("{entropy}\nAlso {HEX_TOKEN}\n"),
        )
        .unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_substring_leak_at(&audit, 3);
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2])]
        );
    }

    // A worktree shares its refs and replace refs: a step that points
    // `origin/HEAD` at its own commit, or makes the upstream commit "be" it with
    // `git replace`, must not make what it wrote "upstream". The ref is read
    // before the step, replace refs are not honoured.
    #[tokio::test]
    async fn audit_ignores_refs_a_step_rewrote_after_the_snapshot() {
        for tamper in [
            ["update-ref", "refs/remotes/origin/HEAD", "HEAD"],
            ["replace", "BASE", "HEAD"],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let path = fixture_guide_repo(root);
            let scratch = tempfile::tempdir().unwrap();
            let remote = fixture_remote(root, "HEAD", scratch.path());
            let base = String::from_utf8(fixture_git(root, &["rev-parse", "HEAD"])).unwrap();
            let before = snapshot_with_upstream(root, &remote).await;

            // The step commits a leak, then rewrites the ref around it.
            std::fs::write(&path, "# Guide\nCopy: some-long-sensitive-value\n").unwrap();
            fixture_git(root, &["commit", "-q", "-am", "step"]);
            fixture_git(
                root,
                &tamper.map(|arg| if arg == "BASE" { base.trim() } else { arg }),
            );
            let audit = audit_docs_writes(root, &leak_sensitive(), &before)
                .await
                .unwrap();
            assert_substring_leak_at(&audit, 2);
        }
    }

    // A step that grafts its commit under the upstream tip must not make its own
    // lines upstream: the audit asks the checkout nothing after the step.
    #[tokio::test]
    async fn audit_ignores_grafts_a_step_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_guide_repo(root);
        fixture_git(root, &["checkout", "-q", "-b", "up"]);
        std::fs::write(&path, "# Guide\nUpstream.\n").unwrap();
        fixture_git(root, &["commit", "-q", "-am", "upstream"]);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let tip = String::from_utf8(fixture_git(root, &["rev-parse", "HEAD"])).unwrap();
        fixture_git(root, &["checkout", "-q", "work"]);
        let sensitive = leak_sensitive();
        let before = snapshot_with_upstream(root, &remote).await;

        // The step commits a leak, then grafts the upstream tip on top of it.
        std::fs::write(&path, "# Guide\nCopy: some-long-sensitive-value\n").unwrap();
        fixture_git(root, &["commit", "-q", "-am", "step"]);
        let step = String::from_utf8(fixture_git(root, &["rev-parse", "HEAD"])).unwrap();
        std::fs::write(
            root.join(".git/info/grafts"),
            format!("{} {}\n", tip.trim(), step.trim()),
        )
        .unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_substring_leak_at(&audit, 2);
    }

    // What is upstream is read before the step. A step that destroys the
    // upstream tip afterwards (or forges a cache that describes it, such as the
    // commit-graph) changes nothing: the audit asks the repository no more.
    #[tokio::test]
    async fn audit_reads_upstream_lines_before_the_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_guide_repo(root);
        fixture_git(root, &["checkout", "-q", "-b", "up"]);
        std::fs::write(&path, "# Guide\nUpstream: first-sensitive-value\n").unwrap();
        fixture_git(root, &["commit", "-q", "-am", "upstream"]);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        fixture_git(root, &["checkout", "-q", "work"]);
        let mut sensitive = SensitiveSubstrings::new();
        sensitive.add("first-sensitive-value", "application/.env");
        sensitive.add("second-sensitive-value", "application/.env");
        let before = snapshot_with_upstream(root, &remote).await;

        // The step brings the upstream line in, adds a leak, then wipes the
        // upstream commit from the repository.
        std::fs::write(
            &path,
            "# Guide\nUpstream: first-sensitive-value\nCopy: second-sensitive-value\n",
        )
        .unwrap();
        fixture_git(root, &["branch", "-q", "-D", "up"]);
        fixture_git(root, &["reflog", "expire", "--expire=now", "--all"]);
        fixture_git(root, &["gc", "-q", "--prune=now"]);
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_substring_leak_at(&audit, 3);
    }

    // What counts as upstream is read from the private mirror of the remote,
    // not from `refs/remotes/origin/*`, which a worker (or a sibling worker
    // sharing the repository) can write: an `origin/HEAD` pointed, before the
    // snapshot, at a commit holding the leak exempts nothing.
    #[tokio::test]
    async fn audit_ignores_an_origin_head_a_worker_rewrote() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_guide_repo(root);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let leak = "Copy: some-long-sensitive-value";
        std::fs::write(&path, format!("# Guide\n{leak}\n")).unwrap();
        fixture_git(root, &["commit", "-q", "-am", "planted"]);
        fixture_git(root, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
        fixture_git(root, &["reset", "-q", "--hard", "HEAD~1"]);
        let sensitive = leak_sensitive();
        let before = snapshot_with_upstream(root, &remote).await;

        std::fs::write(&path, format!("# Guide\n{leak}\n")).unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_substring_leak_at(&audit, 2);
    }

    // What a step adds under a line the document already held is still seen:
    // a keyword line (`password:`), a PEM header with or without a blank line
    // under it, a header whose block already closed. The known line alone, or
    // prose after the block, fails nothing. Cases: (before, rejected after,
    // line of the leak, before of the clean case, clean after).
    #[tokio::test]
    async fn audit_rejects_a_secret_added_under_a_known_line() {
        let header = "-----BEGIN PRIVATE KEY-----";
        let end = "-----END PRIVATE KEY-----";
        let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwgg";
        let cases = [
            (
                "# Guide\npassword:\n".to_string(),
                "# Guide\npassword:\n  \"hunter2-prod\"\n".to_string(),
                3,
                "# Guide\npassword:\n".to_string(),
                "# Guide\npassword:\nProse.\n".to_string(),
            ),
            // A block with no END line stays open over the blank lines under its
            // header until a body line is seen; once one was, a blank line closes it.
            (
                format!("# Guide\n{header}\n"),
                format!("# Guide\n{header}\n\n{key}\n"),
                4,
                format!("# Guide\n{header}\nAAAA\n"),
                format!("# Guide\n{header}\nAAAA\n\nProse after the block.\n"),
            ),
            (
                format!("# Guide\n{header}\n{end}\n"),
                format!("# Guide\n{header}\n{key}\n{end}\nTail.\n"),
                3,
                format!("# Guide\n{header}\n{end}\n"),
                format!("# Guide\n{header}\n{end}\nTail.\n"),
            ),
        ];
        for (initial, bad, line, ok_initial, ok_after) in cases {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let path = fixture_plain_docs(root);
            std::fs::write(&path, &initial).unwrap();
            let before = snapshot_docs(root).await.unwrap();
            std::fs::write(&path, &bad).unwrap();
            assert_denylist_leak_at(&audit_without_sensitive(root, &before).await, line);

            std::fs::write(&path, &ok_initial).unwrap();
            let before = snapshot_docs(root).await.unwrap();
            std::fs::write(&path, &ok_after).unwrap();
            let audit = audit_without_sensitive(root, &before).await;
            assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        }
    }

    // A match that spans lines is rejected when ANY line it covers is added,
    // not only the one it ends on: the value may sit between a known keyword
    // line and a known closing-quote line.
    #[tokio::test]
    async fn audit_rejects_a_multiline_secret_between_known_lines() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_plain_docs(root);
        std::fs::write(&path, "# Guide\npassword: \"\nKnown closing line\n\"\n").unwrap();
        let before = snapshot_docs(root).await.unwrap();
        std::fs::write(
            &path,
            "# Guide\npassword: \"\nhunter2-prod\nKnown closing line\n\"\n",
        )
        .unwrap();
        assert_denylist_leak_at(&audit_without_sensitive(root, &before).await, 3);
    }

    // Line endings do not make a line new: a checkout in CRLF holds lines the
    // mirror's blobs (LF) hold too, and the other way round.
    #[tokio::test]
    async fn audit_ignores_line_ending_differences_with_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_guide_repo(root);
        let known = "Origin: https://internal.example/v1/some-long-sensitive-value";
        std::fs::write(&path, format!("# Guide\n{known}\n")).unwrap();
        fixture_git(root, &["add", "docs"]);
        fixture_git(root, &["commit", "-q", "-m", "upstream"]);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        fixture_git(root, &["reset", "-q", "--hard", "HEAD~1"]);
        let before = snapshot_with_upstream(root, &remote).await;

        // The rebased checkout holds the upstream lines with CRLF endings.
        std::fs::write(&path, format!("# Guide\r\n{known}\r\n")).unwrap();
        let audit = audit_docs_writes(root, &leak_sensitive(), &before)
            .await
            .unwrap();
        assert_nothing_flagged(&audit);

        // A CRLF line already in the checkout is known when the step saves it in LF.
        std::fs::write(&path, format!("# Guide\r\n{known}\r\n")).unwrap();
        let before = snapshot_docs(root).await.unwrap();
        std::fs::write(&path, format!("# Guide\n{known}\n")).unwrap();
        let audit = audit_docs_writes(root, &leak_sensitive(), &before)
            .await
            .unwrap();
        assert_nothing_flagged(&audit);
    }

    // A line is known when the document held it before the step OR holds it
    // upstream: neither source alone covers both.
    #[tokio::test]
    async fn audit_knows_the_lines_of_both_the_snapshot_and_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = fixture_guide_repo(root);
        let upstream_line = "Origin: https://internal.example/v1/some-long-sensitive-value";
        let local_line = "Local: https://internal.example/v1/other-long-sensitive-value";
        std::fs::write(&path, format!("# Guide\n{upstream_line}\n")).unwrap();
        fixture_git(root, &["commit", "-q", "-am", "upstream"]);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let up = String::from_utf8(fixture_git(root, &["rev-parse", "HEAD"])).unwrap();
        fixture_git(root, &["reset", "-q", "--hard", "HEAD~1"]);
        std::fs::write(&path, format!("# Guide\n{local_line}\n")).unwrap();
        let mut sensitive = leak_sensitive();
        sensitive.add("other-long-sensitive-value", "application/.env");
        let before = snapshot_with_upstream(root, &remote).await;

        // The step moves onto upstream, keeping its own edit.
        fixture_git(root, &["reset", "-q", "--soft", up.trim()]);
        std::fs::write(
            &path,
            format!("# Guide\n{upstream_line}\n{local_line}\nNew prose.\n"),
        )
        .unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);

        std::fs::write(
            &path,
            format!("# Guide\n{upstream_line}\n{local_line}\nCopy: some-long-sensitive-value\n"),
        )
        .unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_eq!(audit.rejections.len(), 1, "{:?}", audit.rejections);
    }

    // A document too large to fingerprint before the step has no known lines:
    // what it holds now is inspected whole, upstream lines included.
    #[tokio::test]
    async fn audit_inspects_whole_a_document_too_large_before_the_step() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q", "-b", "work"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let path = root.join("docs/guide.md");
        std::fs::write(&path, "# Guide\nCopy: some-long-sensitive-value\n").unwrap();
        fixture_git(root, &["add", "docs"]);
        fixture_git(root, &["commit", "-q", "-m", "base"]);
        let scratch = tempfile::tempdir().unwrap();
        let remote = fixture_remote(root, "HEAD", scratch.path());
        std::fs::write(&path, vec![b'a'; MAX_AUDIT_BUFFER_BYTES + 1]).unwrap();
        let sensitive = leak_sensitive();
        let before = snapshot_with_upstream(root, &remote).await;

        std::fs::write(&path, "# Guide\nCopy: some-long-sensitive-value\nMore.\n").unwrap();
        let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
        assert_substring_leak_at(&audit, 2);
    }

    /// The rejections of an audit alone.
    async fn audit_rejections(
        worktree: &Path,
        sensitive: &SensitiveSubstrings,
        before: &DocsSnapshot,
    ) -> Result<Vec<(String, SecretRejection)>, String> {
        audit_docs_writes(worktree, sensitive, before)
            .await
            .map(|audit| audit.rejections)
    }

    fn empty_subs() -> SensitiveSubstrings {
        SensitiveSubstrings::new()
    }

    // ─── Size cap ─────────────────────────────────────────────────────

    #[test]
    fn under_size_cap_passes() {
        let content = "A".repeat(MAX_ENTRY_BYTES - 1);
        assert!(check_docs_write(&content, &empty_subs()).is_ok());
    }

    #[test]
    fn at_size_cap_passes() {
        let content = "A".repeat(MAX_ENTRY_BYTES);
        assert!(check_docs_write(&content, &empty_subs()).is_ok());
    }

    #[test]
    fn over_size_cap_rejects() {
        let content = "A".repeat(MAX_ENTRY_BYTES + 1);
        let result = check_docs_write(&content, &empty_subs());
        assert!(matches!(result, Err(SecretRejection::TooLarge { .. })));
    }

    // ─── Denylist patterns ────────────────────────────────────────────

    #[test]
    fn rejects_anthropic_style_sk_token() {
        let content = "API key: sk-ant-api03-abcdefghijklmnopqrstuvwxyz1234567890";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
        ));
    }

    #[test]
    fn rejects_github_personal_access_token() {
        let content = "Token: ghp_abcdefghij1234567890ABCDEFGHIJKLMNOPQR";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
        ));
    }

    #[test]
    fn rejects_aws_access_key() {
        let content = "AWS_ACCESS_KEY_ID=AKIAIOSFODNN7EXAMPLE";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
        ));
    }

    #[test]
    fn rejects_pem_private_key_header() {
        let content = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA...\n-----END OPENSSH PRIVATE KEY-----";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
        ));
    }

    #[test]
    fn rejects_jwt_shape() {
        let content = "Auth: eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTYifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
        ));
    }

    #[test]
    fn rejects_atlassian_token() {
        let content = "JIRA_API_TOKEN=ATATT3xFfGF0vYP6UlRp1OlyjoMRdzPOFx_DT8J974jJsLCiOOQNlDOy45fwxxDLJ8dAHL6VTsbeNq1jN_st6Y3";
        let result = check_docs_write(content, &empty_subs());
        // Hits both ATATT and entropy run; either rejection is acceptable.
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
                | Err(SecretRejection::HighEntropyRun { .. })
        ));
    }

    #[test]
    fn rejects_password_assignment() {
        let content = "config has password=\"verysecretpassword\"";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::DenylistPattern { .. })
        ));
    }

    #[test]
    fn passes_clean_documentation_without_secrets() {
        let content = "BrandContext lives at application/src/Services/Brand/BrandContext.php.\n\
            It resolves brand from the request hostname.";
        assert!(check_docs_write(content, &empty_subs()).is_ok());
    }

    #[test]
    fn passes_when_password_keyword_is_part_of_prose() {
        // No `password=value` shape — just discussion.
        let content =
            "The login flow validates a password against bcrypt hashes stored in the users table.";
        assert!(check_docs_write(content, &empty_subs()).is_ok());
    }

    // ─── High-entropy detector ────────────────────────────────────────

    #[test]
    fn rejects_high_entropy_random_string() {
        // 32+ alphanumeric chars with healthy digit/letter mix.
        let content = "Saw this in the logs: aB3xZ9pQ7mK2vN4tL5fH6gJ8wR1sY0uT9oI2";
        let result = check_docs_write(content, &empty_subs());
        assert!(matches!(
            result,
            Err(SecretRejection::HighEntropyRun { .. })
        ));
    }

    #[test]
    fn passes_long_path_or_kebab_identifier() {
        // No digits in long stretch → not a token shape.
        let content = "See application/src/Services/Brand/BrandContextResolverFactoryAdapterImpl.php for details.";
        assert!(check_docs_write(content, &empty_subs()).is_ok());
    }

    #[test]
    fn passes_short_token_under_threshold() {
        let content = "Run: docker exec abc123def456";
        // 12 chars — under HIGH_ENTROPY_MIN_LEN, no other rule trips.
        assert!(check_docs_write(content, &empty_subs()).is_ok());
    }

    // ─── Sensitive file substring match ──────────────────────────────

    #[test]
    fn rejects_when_content_overlaps_env_value() {
        let mut subs = SensitiveSubstrings::new();
        subs.add("supersecretdbpassword123", ".env");
        let content = "DB connection uses supersecretdbpassword123 as the password.";
        let result = check_docs_write(content, &subs);
        match result {
            Err(SecretRejection::SensitiveFileSubstring { source, .. }) => {
                assert_eq!(source, ".env");
            }
            other => panic!("expected SensitiveFileSubstring, got {:?}", other),
        }
    }

    #[test]
    fn passes_when_substring_too_short_to_match() {
        let mut subs = SensitiveSubstrings::new();
        // < BLOOM_MIN_SUBSTRING_LEN (12) — should be silently dropped on add().
        subs.add("short", ".env");
        assert_eq!(subs.len(), 0, "short substrings must not be tracked");
        let content = "The string short appears here innocently.";
        assert!(check_docs_write(content, &subs).is_ok());
    }

    // ─── Detector ordering ───────────────────────────────────────────

    #[test]
    fn detectors_run_in_order_size_first() {
        let mut subs = SensitiveSubstrings::new();
        subs.add("AKIAIOSFODNN7EXAMPLE", ".env");
        // Construct content that's both too large AND has a denylist match.
        // Size cap should fire first (cheaper check).
        let content = format!("AKIAIOSFODNN7EXAMPLE\n{}", "A".repeat(MAX_ENTRY_BYTES));
        let result = check_docs_write(&content, &subs);
        assert!(matches!(result, Err(SecretRejection::TooLarge { .. })));
    }

    #[test]
    fn explain_returns_human_message() {
        let r = SecretRejection::DenylistPattern {
            pattern: "AKIA (AWS)",
            line: 1,
        };
        assert!(r.explain().contains("AKIA"));
        let r = SecretRejection::TooLarge { bytes: 9999 };
        assert!(r.explain().contains("9999"));
    }

    // ─── scan_sensitive_files ─────────────────────────────────────────

    #[test]
    fn scan_picks_up_env_values() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join(".env"),
            "DB_PASSWORD=actuallySecretValue123\nAPI_KEY=anothersecretkey4567\n# COMMENT=ignored\n",
        )
        .unwrap();
        let subs = scan_sensitive_files(tmp.path());
        assert!(
            subs.len() >= 2,
            "expected at least 2 substrings, got {}",
            subs.len()
        );
        // Substring should be matchable now.
        let content = "Note: this contains actuallySecretValue123 by accident.";
        assert!(matches!(
            check_docs_write(content, &subs),
            Err(SecretRejection::SensitiveFileSubstring { .. })
        ));
    }

    /// What a document may not quote after the scan of `root`, the values `remote`
    /// publishes forgotten (KT-2280).
    fn known_after(root: &Path, remote: Option<&UpstreamTips>) -> SensitiveSubstrings {
        let mut known = scan_sensitive_files(root);
        if let Some(remote) = remote {
            known.forget_published(root, remote);
        }
        known
    }

    fn leaks(known: &SensitiveSubstrings, secret: &str) -> bool {
        matches!(
            check_docs_write(&format!("Note: {secret} here."), known),
            Err(SecretRejection::SensitiveFileSubstring { .. })
        )
    }

    /// A repo whose first commit holds `file` with `content`.
    fn fixture_committed(root: &Path, file: &str, content: &str) {
        fixture_git(root, &["init", "-q"]);
        if let Some(parent) = Path::new(file).parent() {
            std::fs::create_dir_all(root.join(parent)).unwrap();
        }
        std::fs::write(root.join(file), content).unwrap();
        fixture_git(root, &["add", file]);
        fixture_git(root, &["commit", "-q", "-m", "fixture"]);
    }

    #[test]
    fn a_published_env_default_is_forgotten_but_not_a_local_value() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, ".env", "URLS_BASE=local.example.test\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        assert!(
            leaks(&known_after(root, None), "local.example.test"),
            "read"
        );
        assert!(!leaks(
            &known_after(root, Some(&remote)),
            "local.example.test"
        ));

        // The published line kept, a value added beside it and in another `.env*`.
        std::fs::write(
            root.join(".env"),
            "URLS_BASE=local.example.test\nAPI_KEY=actuallySecretValue123\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".env.local"),
            "DB_PASSWORD=anotherSecretValue456\n",
        )
        .unwrap();
        let known = known_after(root, Some(&remote));
        assert!(!leaks(&known, "local.example.test"));
        assert!(leaks(&known, "actuallySecretValue123"));
        assert!(leaks(&known, "anotherSecretValue456"));
    }

    /// An `.ENV` is read and its published default forgotten like an `.env`: a
    /// case-insensitive disk opens one as the other.
    #[test]
    fn an_uppercase_env_is_scanned_and_its_published_default_forgotten() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, ".ENV", "URLS_BASE=local.example.test\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        assert!(
            leaks(&known_after(root, None), "local.example.test"),
            "read"
        );
        assert!(!leaks(
            &known_after(root, Some(&remote)),
            "local.example.test"
        ));
        std::fs::write(
            root.join(".ENV"),
            "URLS_BASE=local.example.test\nAPI_KEY=actuallySecretValue123\n",
        )
        .unwrap();
        let known = known_after(root, Some(&remote));
        assert!(!leaks(&known, "local.example.test"));
        assert!(leaks(&known, "actuallySecretValue123"));
    }

    /// A long published run is forgotten from a local copy that differs, whole
    /// or in part; what the copy adds is not.
    #[test]
    fn a_long_published_run_is_forgotten_from_a_copy_that_differs() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        let published = "Xq7Lm2Pv9Rt4Wz8Kb3Nc6Hd1Fg5Js0Ya";
        fixture_committed(root, ".env", &format!("SAMPLE_TOKEN={published}Ue\n"));
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let added = "Pf4Kd8Ws2Lq6Zm0Xr3Vb7Nt1Hc5Gy9Ja";
        std::fs::write(
            root.join(".env"),
            format!("SAMPLE_TOKEN={published}Ue\nLOCAL_TOKEN={added}Qo\n"),
        )
        .unwrap();
        let known = known_after(root, Some(&remote));
        assert!(!leaks(&known, &format!("{published}Ue")));
        assert!(!leaks(&known, published), "a part of the published run");
        assert!(leaks(&known, added), "a part of the added run");
        assert!(leaks(&known_after(root, None), published));
    }

    /// The worker commits an `.env` and moves its branch and remote-tracking refs:
    /// none of them is a tip of the remote, the value stays known.
    #[test]
    fn a_worker_commit_or_ref_never_publishes_an_env() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, "README.md", "# Project\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        std::fs::write(root.join(".env"), "API_KEY=actuallySecretValue123\n").unwrap();
        fixture_git(root, &["add", ".env"]);
        fixture_git(root, &["commit", "-q", "-m", "worker"]);
        for name in [
            "refs/remotes/origin/main",
            "refs/remotes/origin/HEAD",
            "refs/upstream/default",
        ] {
            fixture_git(root, &["update-ref", name, "HEAD"]);
        }
        assert!(fixture_git(root, &["status", "--porcelain"]).is_empty());
        assert!(leaks(
            &known_after(root, Some(&remote)),
            "actuallySecretValue123"
        ));
    }

    #[test]
    fn a_skip_worktree_or_assume_unchanged_env_keeps_its_local_value() {
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let root = tmp.path();
            fixture_committed(root, ".env", "API_KEY=publishedPlaceholder1\n");
            let remote = fixture_remote(root, "HEAD", scratch.path());
            fixture_git(root, &["update-index", flag, ".env"]);
            std::fs::write(root.join(".env"), "API_KEY=actuallySecretValue123\n").unwrap();
            assert!(fixture_git(root, &["diff", "--name-only", "HEAD"]).is_empty());
            assert!(
                leaks(&known_after(root, Some(&remote)), "actuallySecretValue123"),
                "{flag}"
            );
        }
    }

    /// The published blob holds what a clean filter wrote, the checkout the plaintext.
    #[test]
    fn an_env_that_a_clean_filter_rewrites_keeps_its_local_value() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_git(root, &["init", "-q"]);
        fixture_git(
            root,
            &["config", "filter.rot.clean", "tr a-zA-Z n-za-mN-ZA-M"],
        );
        fixture_git(
            root,
            &["config", "filter.rot.smudge", "tr a-zA-Z n-za-mN-ZA-M"],
        );
        std::fs::write(root.join(".gitattributes"), ".env filter=rot\n").unwrap();
        std::fs::write(root.join(".env"), "API_KEY=actuallySecretValue123\n").unwrap();
        fixture_git(root, &["add", ".gitattributes", ".env"]);
        fixture_git(root, &["commit", "-q", "-m", "fixture"]);
        let remote = fixture_remote(root, "HEAD", scratch.path());
        assert!(fixture_git(root, &["diff", "--name-only", "HEAD"]).is_empty());
        assert!(leaks(
            &known_after(root, Some(&remote)),
            "actuallySecretValue123"
        ));
    }

    /// A worker's worktree whose `.git` names another repository is refused:
    /// nothing is forgotten, even a value the remote publishes.
    #[test]
    fn a_redirected_worktree_forgets_nothing() {
        use crate::core::cmd::hostile_git::{git, managed_worktree, repo};
        let (main, scratch) = (repo(), tempfile::tempdir().unwrap());
        let worktree = managed_worktree(main.path());
        let pointer = std::fs::read(worktree.join(".git")).unwrap();
        std::fs::write(worktree.join(".env"), "API_KEY=publishedPlaceholder1\n").unwrap();
        git(&worktree, &["add", ".env"]);
        git(&worktree, &["commit", "-q", "-m", "lane"]);
        let remote = fixture_remote(&worktree, "HEAD", scratch.path());
        let other = tempfile::TempDir::new().unwrap();
        git(other.path(), &["init", "-q"]);
        let gitdir = format!("gitdir: {}\n", other.path().join(".git").display());
        std::fs::write(worktree.join(".git"), gitdir).unwrap();
        assert!(leaks(
            &known_after(&worktree, Some(&remote)),
            "publishedPlaceholder1"
        ));
        std::fs::write(worktree.join(".git"), pointer).unwrap();
        assert!(!leaks(
            &known_after(&worktree, Some(&remote)),
            "publishedPlaceholder1"
        ));
    }

    /// A `.env*` name does not make a key file a published default.
    #[test]
    fn a_published_key_or_credentials_file_is_never_forgotten() {
        for file in [
            "id_rsa",
            "server.pem",
            "credentials.json",
            ".env.pem",
            ".env.key",
            ".env.keys",
            ".aws/.env",
            ".ssh/.env",
            ".env.KEY",
            ".env.Pem",
            ".AWS/.env",
            "SERVER.PEM",
        ] {
            let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let root = tmp.path();
            fixture_committed(root, file, "actuallySecretValue123\n");
            let remote = fixture_remote(root, "HEAD", scratch.path());
            assert!(
                leaks(&known_after(root, Some(&remote)), "actuallySecretValue123"),
                "{file}"
            );
        }
    }

    #[test]
    fn a_subdirectory_project_reads_the_published_env_at_its_own_path() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, "sub/.env", "URLS_BASE=local.example.test\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let sub = root.join("sub");
        assert!(!leaks(
            &known_after(&sub, Some(&remote)),
            "local.example.test"
        ));
        std::fs::write(sub.join(".env"), "API_KEY=actuallySecretValue123\n").unwrap();
        assert!(leaks(
            &known_after(&sub, Some(&remote)),
            "actuallySecretValue123"
        ));
        // A remote holding that `.env` at its root publishes no `sub/.env`.
        let (flat, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fixture_committed(flat.path(), ".env", "URLS_BASE=local.example.test\n");
        let elsewhere = fixture_remote(flat.path(), "HEAD", scratch.path());
        std::fs::write(sub.join(".env"), "URLS_BASE=local.example.test\n").unwrap();
        assert!(leaks(
            &known_after(&sub, Some(&elsewhere)),
            "local.example.test"
        ));
    }

    /// The key-file rule reads the path in the repository: a project under `.ssh/`
    /// publishes a key file, whatever its own `.env` name.
    #[test]
    fn a_project_under_a_key_directory_forgets_nothing() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, ".ssh/app/.env", "API_KEY=actuallySecretValue123\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let project = root.join(".ssh/app");
        assert!(leaks(
            &known_after(&project, Some(&remote)),
            "actuallySecretValue123"
        ));
    }

    #[test]
    fn without_a_tip_nothing_is_forgotten() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, ".env", "URLS_BASE=local.example.test\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let none = UpstreamTips {
            tips: Vec::new(),
            ..remote
        };
        assert!(leaks(&known_after(root, Some(&none)), "local.example.test"));
    }

    /// KT-2280 — a lookup that forgets nothing logs one line naming the project and
    /// the reason, never a value: no tip, a project whose place in its repository
    /// cannot be read, a project under a key directory, a mirror git cannot read.
    #[test]
    fn each_lookup_that_forgets_nothing_logs_why() {
        #[derive(Clone, Default)]
        struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(move || writer.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        const SECRET: &str = "actuallySecretValue123";
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, ".ssh/app/.env", &format!("API_KEY={SECRET}\n"));
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let project = root.join(".ssh/app");
        assert!(leaks(&known_after(&project, Some(&remote)), SECRET));
        let none = UpstreamTips {
            tips: Vec::new(),
            ..remote.clone()
        };
        assert!(leaks(&known_after(&project, Some(&none)), SECRET));
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join(".env"), format!("API_KEY={SECRET}\n")).unwrap();
        assert!(leaks(&known_after(outside.path(), Some(&remote)), SECRET));
        // A published default the mirror answers is forgotten; one it cannot is not.
        let (published, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fixture_committed(published.path(), ".env", &format!("API_KEY={SECRET}\n"));
        let readable = fixture_remote(published.path(), "HEAD", scratch.path());
        assert!(!leaks(
            &known_after(published.path(), Some(&readable)),
            SECRET
        ));
        let gone = UpstreamTips {
            mirror: scratch.path().join("gone.git"),
            ..readable.clone()
        };
        assert!(leaks(&known_after(published.path(), Some(&gone)), SECRET));
        let not_a_repository = UpstreamTips {
            mirror: scratch.path().to_path_buf(),
            ..readable.clone()
        };
        assert!(leaks(
            &known_after(published.path(), Some(&not_a_repository)),
            SECRET
        ));

        let logs = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        for (level, reason) in [
            (
                "INFO",
                "each `.env*` path is a key file's path in the repository",
            ),
            ("WARN", "the remote has no known tip"),
            (
                "WARN",
                "the project's place in its repository cannot be read",
            ),
            ("WARN", "git cannot be started on the private mirror"),
            ("WARN", "the private mirror's answers cannot be read"),
        ] {
            let line = logs
                .lines()
                .find(|line| line.contains(reason))
                .unwrap_or_else(|| panic!("no line for « {reason} »: {logs}"));
            assert!(line.contains(level), "{line}");
            assert!(line.contains(&remote.project), "{line}");
            assert!(line.contains("every `.env*` file stays scanned"), "{line}");
        }
        assert!(
            !logs.contains(SECRET) && !logs.contains("API_KEY"),
            "{logs}"
        );
    }

    /// KT-2280 — a mirror that cannot answer for a document's upstream lines logs
    /// why: none of them is exempted.
    #[test]
    fn a_mirror_that_cannot_answer_for_upstream_lines_logs_why() {
        #[derive(Clone, Default)]
        struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let sink = Sink::default();
        let writer = sink.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(move || writer.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fixture_committed(tmp.path(), "docs/a.md", "# A\n\nA published line.\n");
        let gone = UpstreamTips {
            mirror: scratch.path().join("gone.git"),
            ..fixture_remote(tmp.path(), "HEAD", scratch.path())
        };
        let lines = upstream_lines(tmp.path(), &gone, &[std::path::PathBuf::from("docs/a.md")]);
        assert!(lines.is_empty(), "{lines:?}");
        let logs = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        let line = logs
            .lines()
            .find(|line| line.contains("git cannot be started on the private mirror"))
            .unwrap_or_else(|| panic!("no line: {logs}"));
        assert!(
            line.contains("WARN") && line.contains(&gone.project),
            "{line}"
        );
        assert!(line.contains("is not exempted"), "{line}");
    }

    /// Through the audit: the tips read before the step forget the published
    /// default; without them (no `repo_url`, a failed fetch) it is rejected.
    #[tokio::test]
    async fn the_audit_forgets_a_published_default_only_with_the_tips() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        let path = fixture_guide_repo(root);
        std::fs::write(root.join(".env"), "URLS_BASE=local.example.test\n").unwrap();
        fixture_git(root, &["add", ".env"]);
        fixture_git(root, &["commit", "-q", "-m", "defaults"]);
        let remote = fixture_remote(root, "HEAD", scratch.path());
        std::fs::write(
            root.join(".env"),
            "URLS_BASE=local.example.test\nAPI_KEY=actuallySecretValue123\n",
        )
        .unwrap();
        let with_tips = snapshot_with_upstream(root, &remote).await;
        let without = snapshot_docs(root).await.unwrap();
        std::fs::write(
            &path,
            "# Guide\nOpen `local.example.test`.\nThe key is actuallySecretValue123.\n",
        )
        .unwrap();
        let known = scan_sensitive_files(root);
        let rejected_at = |audit: &DocsAudit| match audit.rejections.as_slice() {
            [(_, SecretRejection::SensitiveFileSubstring { line, .. })] => *line,
            other => panic!("{other:?}"),
        };
        let audit = audit_docs_writes(root, &known, &with_tips).await.unwrap();
        assert_eq!(rejected_at(&audit), 3);
        let audit = audit_docs_writes(root, &known, &without).await.unwrap();
        assert_eq!(rejected_at(&audit), 2);
    }

    /// The published `.env` forgets its own copy of a value, never the copy a key file
    /// or another `.env*` holds: whatever the order the files were read in, and after
    /// the merge with what the run start knew of a file the step deleted.
    #[test]
    fn a_value_another_file_holds_stays_known_when_the_published_env_forgets_it() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        let value = "Xq7Lm2Pv9Rt4Wz8Kb3Nc6Hd1Fg5Js0Ya";
        let content = format!("API_KEY={value}\n");
        fixture_committed(root, ".env", &content);
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let read = |sources: &[&str]| {
            let mut known = SensitiveSubstrings::new();
            for source in sources {
                known.add_file(content.as_bytes(), source);
            }
            known
        };
        for other in ["credentials.json", ".env.local"] {
            for order in [[".env", other], [other, ".env"]] {
                let mut known = read(&order);
                known.forget_published(root, &remote);
                assert!(leaks(&known, value), "{order:?}");
                // The other file's text alone would reject it: its entry must stay too.
                let held = |(v, s): &(String, String)| v == value && s == other;
                assert!(known.entries.iter().any(held), "{order:?}");
            }
            let mut step = read(&[".env"]);
            step.extend_from(&read(&[".env", other]));
            step.forget_published(root, &remote);
            assert!(leaks(&step, value), "{other} deleted during the step");
        }
        let mut alone = read(&[".env"]);
        alone.forget_published(root, &remote);
        assert!(!leaks(&alone, value));
    }

    /// One read answers every name: what is missing, too large, a directory or a name
    /// with a line break or a NUL is left out, and the names after it are still read.
    #[test]
    fn blobs_at_commit_reads_each_blob_within_the_cap() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, "big.txt", &"x".repeat(64));
        std::fs::create_dir(root.join("dir")).unwrap();
        std::fs::write(root.join("dir/small.txt"), "small\n").unwrap();
        fixture_git(root, &["add", "dir"]);
        fixture_git(root, &["commit", "-q", "-m", "more"]);
        let remote = fixture_remote(root, "HEAD", scratch.path());
        let names = [
            "big.txt",
            "missing.txt",
            "dir",
            "a\nb",
            "dir/small.txt\r",
            // git would read the name up to the NUL: `dir/small.txt`.
            "dir/small.txt\0",
            "dir/small.txt",
        ]
        .map(String::from);
        let mut found = Vec::new();
        let read = blobs_at_commit(
            &remote.mirror,
            &remote.tips[0],
            &names,
            32,
            &mut |at, body| found.push((at, body.to_vec())),
        );
        assert_eq!(found, vec![(6, b"small\n".to_vec())]);
        assert_eq!(read, Ok(()), "a name left out is no failure to read");
    }

    /// A snapshot without documents asked the remote nothing: the audit asks it once,
    /// for an `.env*` value it would reject, and the published default is forgotten.
    #[tokio::test]
    async fn the_audit_asks_the_remote_only_for_an_env_value_it_rejects() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        fixture_committed(root, ".env", "URLS_BASE=local.example.test\n");
        let remote = fixture_remote(root, "HEAD", scratch.path());
        std::fs::create_dir(root.join("docs")).unwrap();
        let path = root.join("docs/guide.md");
        let known = scan_sensitive_files(root);
        let asked = AtomicUsize::new(0);
        let tips = |found: Option<UpstreamTips>| {
            asked.fetch_add(1, Ordering::SeqCst);
            async move { found }
        };

        let mut before = snapshot_docs(root).await.unwrap();
        assert!(!before.has_documents());
        std::fs::write(&path, "# Guide\nNo value here.\n").unwrap();
        let passed = audit_docs_writes_asking_upstream(root, &known, &mut before, || {
            tips(Some(remote.clone()))
        })
        .await
        .unwrap();
        assert!(passed.rejections.is_empty(), "{:?}", passed.rejections);
        assert_eq!(asked.load(Ordering::SeqCst), 0, "nothing to reject");

        std::fs::write(&path, "# Guide\nOpen `local.example.test`.\n").unwrap();
        let unreachable =
            audit_docs_writes_asking_upstream(root, &known, &mut before, || tips(None))
                .await
                .unwrap();
        assert_substring_leak_at(&unreachable, 2);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        let forgotten = audit_docs_writes_asking_upstream(root, &known, &mut before, || {
            tips(Some(remote.clone()))
        })
        .await
        .unwrap();
        assert!(
            forgotten.rejections.is_empty(),
            "{:?}",
            forgotten.rejections
        );
        assert_eq!(asked.load(Ordering::SeqCst), 2);

        // The tips are the snapshot's now: a local value is rejected, nothing asked.
        std::fs::write(root.join(".env.local"), "API_KEY=actuallySecretValue123\n").unwrap();
        std::fs::write(&path, "# Guide\nThe key is actuallySecretValue123.\n").unwrap();
        let known = scan_sensitive_files(root);
        let rejected = audit_docs_writes_asking_upstream(root, &known, &mut before, || async {
            unreachable!("the snapshot holds the tips")
        })
        .await
        .unwrap();
        assert_substring_leak_at(&rejected, 2);
    }

    /// A project in a subdirectory reads the upstream lines of its own documents: a
    /// line its document holds at the tip is skipped, one only the repository root's
    /// document of the same name holds is not.
    #[tokio::test]
    async fn a_subdirectory_project_reads_its_own_upstream_documents() {
        let (tmp, scratch) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = tmp.path();
        let (own, other) = ("sub-documented-value-1", "root-documented-value-2");
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir_all(root.join("sub/docs")).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(
            root.join("docs/guide.md"),
            format!("# Guide\nSee {other}.\n"),
        )
        .unwrap();
        let path = root.join("sub/docs/guide.md");
        std::fs::write(&path, format!("# Guide\nSee {own}.\n")).unwrap();
        fixture_git(root, &["add", "docs", "sub"]);
        fixture_git(root, &["commit", "-q", "-m", "docs"]);
        let remote = fixture_remote(root, "HEAD", scratch.path());
        std::fs::write(&path, "# Guide\n").unwrap();
        let sub = root.join("sub");
        let before = snapshot_with_upstream(&sub, &remote).await;
        std::fs::write(&path, format!("# Guide\nSee {own}.\nSee {other}.\n")).unwrap();
        let mut sensitive = SensitiveSubstrings::new();
        sensitive.add(own, ".env");
        sensitive.add(other, ".env");
        let audit = audit_docs_writes(&sub, &sensitive, &before).await.unwrap();
        assert_substring_leak_at(&audit, 3);
    }

    /// Two links to the project's root name it under ever longer paths: it is walked once.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn scan_walks_a_directory_once_whatever_links_lead_to_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(tmp.path().join(".env"), "API_KEY=actuallySecretValue123\n").unwrap();
        std::os::unix::fs::symlink(".", tmp.path().join("a")).unwrap();
        std::os::unix::fs::symlink(".", tmp.path().join("b")).unwrap();
        let subs = scan_sensitive_files(tmp.path());
        let sources: HashSet<&str> = subs.entries.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(sources, HashSet::from([".env"]));
    }

    /// A directory a link also reaches is named by its own path, whichever comes first.
    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn scan_names_a_linked_directory_by_its_own_path() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("releases/v2")).unwrap();
        std::fs::create_dir(tmp.path().join("a")).unwrap();
        std::fs::write(
            tmp.path().join("releases/v2/.env"),
            "API_KEY=actuallySecretValue123\n",
        )
        .unwrap();
        std::os::unix::fs::symlink("releases/v2", tmp.path().join("current")).unwrap();
        std::os::unix::fs::symlink("../releases/v2", tmp.path().join("a/v2")).unwrap();
        let subs = scan_sensitive_files(tmp.path());
        let sources: HashSet<&str> = subs.entries.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(sources, HashSet::from(["releases/v2/.env"]));
    }

    #[test]
    fn scan_ignores_node_modules_and_target() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("node_modules")).unwrap();
        std::fs::write(
            tmp.path().join("node_modules/.env"),
            "FAKE_KEY=this_should_be_ignored_long_enough",
        )
        .unwrap();
        let subs = scan_sensitive_files(tmp.path());
        assert_eq!(subs.len(), 0, "node_modules/.env must not be scanned");
    }

    #[test]
    fn scan_picks_up_pem_blocks() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join("server.key"),
            "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwgg\n-----END PRIVATE KEY-----",
        ).unwrap();
        let subs = scan_sensitive_files(tmp.path());
        assert!(
            !subs.is_empty(),
            "expected to capture at least one pem line"
        );
    }

    // ─── KT-1796 — identifiers, runs already there, line numbers ─────

    /// 40 base64 characters, 14 of them digits.
    const BASE64_TOKEN: &str = "q8Z3vL0xT5mR2nB7kW9cY4hJ1pF6dS3gA8eU0iO2";
    /// 43 base64 characters with a `/`, as `openssl rand -base64 32` gives
    /// before its padding.
    const SLASH_TOKEN: &str = "Zk3xT9qLm2Vw8rYpB1nC/4hJ7dF0sG5aE6uKoI2tXbQ";
    /// 40 hexadecimal characters (a SHA-1).
    const HEX_TOKEN: &str = "3f786850e387550fdab836ed7e6dc881de23001b";

    #[test]
    fn a_rejection_names_its_line_without_the_content() {
        let content = format!("# Title\n\nIntro.\n\nValue {BASE64_TOKEN}\n");
        let explained = check_docs_write(&content, &SensitiveSubstrings::new())
            .unwrap_err()
            .explain();
        assert!(explained.contains("line 5"), "{explained}");
        assert!(!explained.contains(BASE64_TOKEN), "{explained}");

        let content = "one\ntwo\nkey sk-1234567890abcdefghijklmnopqrstuvwxyz\n";
        let explained = check_docs_content(content, &SensitiveSubstrings::new())
            .unwrap_err()
            .explain();
        assert!(explained.contains("line 3"), "{explained}");

        let mut subs = SensitiveSubstrings::new();
        subs.add("supersecretdbpassword123", ".env");
        let explained = check_docs_content("a\nuses supersecretdbpassword123\n", &subs)
            .unwrap_err()
            .explain();
        assert!(explained.contains("line 2"), "{explained}");
        assert!(
            !explained.contains("supersecretdbpassword123"),
            "{explained}"
        );
    }

    /// A document with one line of prose, then `lines`, changed by a step.
    async fn audit_of(lines: &[&str], sensitive: &SensitiveSubstrings) -> DocsAudit {
        let content = format!("# Notes\n{}\n", lines.join("\n"));
        audit_of_bytes(content.as_bytes(), sensitive).await
    }

    /// `audit_of`, for a document that is not plain UTF-8 text.
    async fn audit_of_bytes(content: &[u8], sensitive: &SensitiveSubstrings) -> DocsAudit {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/notes.md"), "# Notes\n").unwrap();
        let before = snapshot_docs(root).await.unwrap();
        std::fs::write(root.join("docs/notes.md"), content).unwrap();
        audit_docs_writes(root, sensitive, &before).await.unwrap()
    }

    /// KT-1796 — form cannot tell a token from an identifier: neither fails
    /// the step, both are reported with their line.
    #[tokio::test]
    async fn a_high_entropy_run_is_reported_and_fails_nothing() {
        let token = format!("Value {BASE64_TOKEN} here.");
        let lines = [
            "Debt TD-20260218-contexts-vs-serverdata-features is open.",
            "Prose only.",
            token.as_str(),
            "Commit 3f786850e387550fdab836ed7e6dc881de23001b fixed it.",
        ];
        let audit = audit_of(&lines, &SensitiveSubstrings::new()).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2, 4, 5])]
        );
    }

    #[tokio::test]
    async fn a_line_with_two_runs_is_reported_once() {
        let line = format!("{BASE64_TOKEN} then {HEX_TOKEN}");
        let audit = audit_of(&[line.as_str()], &SensitiveSubstrings::new()).await;
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2])]
        );
    }

    /// A possible secret earlier in the document never hides a known one.
    #[tokio::test]
    async fn a_known_secret_after_a_possible_one_still_fails_the_step() {
        let possible = format!("Value {BASE64_TOKEN} here.");
        let lines = [
            possible.as_str(),
            "key sk-1234567890abcdefghijklmnopqrstuvwxyz",
        ];
        let audit = audit_of(&lines, &SensitiveSubstrings::new()).await;
        assert!(
            matches!(
                audit.rejections.as_slice(),
                [(path, SecretRejection::DenylistPattern { line: 3, .. })] if path == "docs/notes.md"
            ),
            "{:?}",
            audit.rejections
        );

        let mut subs = SensitiveSubstrings::new();
        subs.add("supersecretdbpassword123", ".env");
        let lines = [possible.as_str(), "uses supersecretdbpassword123"];
        let audit = audit_of(&lines, &subs).await;
        assert!(
            matches!(
                audit.rejections.as_slice(),
                [(_, SecretRejection::SensitiveFileSubstring { line: 3, .. })]
            ),
            "{:?}",
            audit.rejections
        );
        // The possible one is still told; the rejected line is not told twice.
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2])]
        );
        assert_eq!(audit.inspected, vec!["docs/notes.md".to_string()]);

        // A rejected line can hold another run: it is told too.
        let known = format!("key sk-1234567890abcdefghijklmnopqrstuvwxyz and {BASE64_TOKEN}");
        let audit = audit_of(&[known.as_str()], &SensitiveSubstrings::new()).await;
        assert_eq!(audit.rejections.len(), 1);
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2])]
        );
    }

    /// What a document quotes from a sensitive file is rarely the whole
    /// value as the file spells it: a key cut out of a URL, one line of a
    /// key stored as a JSON string, a fragment, a value on a commented line
    /// or in a UTF-16 file.
    #[tokio::test]
    async fn a_part_of_a_sensitive_value_fails_the_step() {
        let long = format!("{BASE64_TOKEN}{HEX_TOKEN}{BASE64_TOKEN}");
        let utf16: Vec<u8> = format!("KEY={HEX_TOKEN}\n")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let cases: Vec<(&str, Vec<u8>, String)> = vec![
            (
                ".env",
                format!("SENTRY_DSN=https://{HEX_TOKEN}@sentry.example.com/42\n").into_bytes(),
                format!("Key {HEX_TOKEN} here."),
            ),
            (
                ".env",
                format!("HOOK_URL=https://ci.example.com/hooks/{BASE64_TOKEN}\n").into_bytes(),
                format!("Call https://other.example.org/x/{BASE64_TOKEN} now."),
            ),
            (
                "credentials.json",
                format!("{{\"private_key\": \"-----BEGIN X-----\\n{BASE64_TOKEN}\\n{HEX_TOKEN}\\n\"}}\n")
                    .into_bytes(),
                format!("Line {HEX_TOKEN} of the key."),
            ),
            (
                ".env",
                format!("TOKEN={long}\n").into_bytes(),
                format!("Starts with {} then stops.", &long[..45]),
            ),
            (
                ".env",
                format!("# LEGACY_API_SECRET_FOR_THE_OLD_GATEWAY={HEX_TOKEN}\n").into_bytes(),
                format!("Value {HEX_TOKEN} here."),
            ),
            (".env", utf16, format!("Value {HEX_TOKEN} here.")),
            // A base64 value with `/`, after a comment hid it from the
            // `KEY=VALUE` reading, glued to a name in the document.
            (
                ".env",
                format!("SESSION_SECRET={SLASH_TOKEN}= # rotate monthly\n").into_bytes(),
                format!("SESSION_SECRET_PRODUCTION_GATEWAY={SLASH_TOKEN}="),
            ),
            (
                "credentials.json",
                format!("{{\"id\":\"svc\",\"session_secret\":\"{SLASH_TOKEN}=\"}}\n").into_bytes(),
                format!("SECRET={SLASH_TOKEN}="),
            ),
            (
                ".env",
                format!("export K=\"{SLASH_TOKEN}\";\n").into_bytes(),
                format!("prefix_{SLASH_TOKEN}"),
            ),
        ];
        for (index, (name, body, line)) in cases.into_iter().enumerate() {
            let secrets = tempfile::tempdir().unwrap();
            std::fs::write(secrets.path().join(name), &body).unwrap();
            let subs = scan_sensitive_files(secrets.path());
            let audit = audit_of(&[line.as_str()], &subs).await;
            assert!(
                matches!(
                    audit.rejections.as_slice(),
                    [(_, SecretRejection::SensitiveFileSubstring { line: 2, .. })]
                ),
                "case {index} ({name}): {:?}",
                audit.rejections
            );
        }
    }

    /// A document glues what it quotes to a name (`hook_…`, `…-prod`,
    /// Markdown italics) where the file had a `/` or a quote: the run is
    /// no longer the file's, the 32 characters they share still are.
    #[tokio::test]
    async fn a_sensitive_value_glued_to_other_characters_fails_the_step() {
        let long = format!("{BASE64_TOKEN}{HEX_TOKEN}{BASE64_TOKEN}");
        let hook = format!("HOOK_URL=https://ci.example.com/hooks/{HEX_TOKEN}\n");
        let split = "aaaa1111bbbb2222=cccc3333dddd4444eeee";
        let cases: Vec<(&str, String, String)> = vec![
            (".env", hook.clone(), format!("hook_{HEX_TOKEN}")),
            (".env", hook.clone(), format!("In _{HEX_TOKEN}_ italics.")),
            (".env", hook.clone(), format!("id-{HEX_TOKEN}")),
            (".env", hook.clone(), format!("{HEX_TOKEN}-prod")),
            (".env", hook.clone(), format!("x{HEX_TOKEN}")),
            (".env", hook, format!("KEY={HEX_TOKEN}_v2")),
            (
                ".env",
                format!("GIT_URL=https://{HEX_TOKEN}@github.com/org/repo.git\n"),
                format!("tok-{HEX_TOKEN}"),
            ),
            (
                "credentials.json",
                format!("{{\n  \"conn\": \"{split}\",\n  \"id\": \"svc\"\n}}\n"),
                format!("conn_{split}"),
            ),
            (
                ".env",
                format!("T={long}\n"),
                format!("tok_{}", &long[..45]),
            ),
        ];
        for (index, (name, body, line)) in cases.into_iter().enumerate() {
            let secrets = tempfile::tempdir().unwrap();
            std::fs::write(secrets.path().join(name), &body).unwrap();
            let subs = scan_sensitive_files(secrets.path());
            let audit = audit_of(&[line.as_str()], &subs).await;
            assert!(
                matches!(
                    audit.rejections.as_slice(),
                    [(_, SecretRejection::SensitiveFileSubstring { line: 2, .. })]
                ),
                "case {index} ({name}): {:?}",
                audit.rejections
            );
        }
    }

    /// What a sensitive file holds is known, whatever its share of digits
    /// and whatever the document glues it to or cuts from it.
    #[tokio::test]
    async fn a_run_shared_with_a_sensitive_file_fails_the_step_whatever_its_digits() {
        // 42 characters, 4 digits: under the share a possible secret needs.
        let low = "kQwErTyUiOpAsDfGhJkLzXcVbNmQwErTyU1p2A3s4D";
        // 74 characters, 10 digits.
        let long = "mNbVcXzLkJhGfDsApOiUyTrEwQmNbVcXzLkJhGfDsApOiUyTrEwQmN0b1V2c3X4z5L6k7J8h9G";
        // 36 characters, 5 digits.
        let short = "hGfDsApOiUyTrEwQzXcVbNmLkJh1G2f3D4s5";
        let cases: Vec<(&str, String, String)> = vec![
            (
                "credentials.json",
                format!("{{\n  \"client_secret\": \"{low}\",\n  \"id\": \"svc\"\n}}\n"),
                format!("Secret {low} here."),
            ),
            (
                ".env",
                format!("APP_SIGNING={low} # rotate yearly\n"),
                format!("Secret {low} here."),
            ),
            (
                ".env",
                format!("APP_SIGNING={low}aBc==\n"),
                format!("Secret {low} here."),
            ),
            (
                ".env",
                format!("API_VALUE={long}\n"),
                format!("configurationprefixletters_{}", &long[..40]),
            ),
            (
                ".env",
                format!("API_VALUE={short}-production-environment-eu\n"),
                format!("id_9912345_{short}-production-env"),
            ),
            // Its digits at the end, past the first 32 characters.
            (
                ".env",
                format!("K={}12345678\n", &low[..32]),
                format!("x_{}1234", &low[..32]),
            ),
            // `+` as a JSON serialiser escapes it.
            (
                "credentials.json",
                format!("{{\"key\":\"{}\\u002b{}\"}}\n", &low[..20], &low[20..]),
                format!("key: {}+{}", &low[..20], &low[20..]),
            ),
        ];
        for (index, (name, body, line)) in cases.into_iter().enumerate() {
            let secrets = tempfile::tempdir().unwrap();
            std::fs::write(secrets.path().join(name), &body).unwrap();
            let subs = scan_sensitive_files(secrets.path());
            let audit = audit_of(&[line.as_str()], &subs).await;
            assert!(
                matches!(
                    audit.rejections.as_slice(),
                    [(_, SecretRejection::SensitiveFileSubstring { line: 2, .. })]
                ),
                "case {index} ({name}): {:?}",
                audit.rejections
            );
        }
    }

    /// What a sensitive file and a document share by convention is no
    /// secret: a rule, a variable name, a path without a digit.
    #[tokio::test]
    async fn the_ordinary_text_of_a_sensitive_file_fails_nothing() {
        let rule = "-".repeat(40);
        let bar = "=".repeat(40);
        let name = "REACT_APP_FIREBASE_MESSAGING_SENDER_ID";
        let path = "/srv/app/config/production/secrets/README";
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(
            secrets.path().join(".env"),
            format!("# {rule}\n#{bar}\n{name}=42\n# see {path}\n"),
        )
        .unwrap();
        let subs = scan_sensitive_files(secrets.path());
        let table = format!("|{rule}|{rule}|");
        let named = format!("Set `{name}` first.");
        let cited = format!("Read {path} before.");
        let lines = [
            "Title",
            bar.as_str(),
            table.as_str(),
            named.as_str(),
            cited.as_str(),
        ];
        let audit = audit_of(&lines, &subs).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
    }

    /// A document that cannot be read whole leaves the audit incomplete,
    /// not blind: what the others hold is still told.
    #[tokio::test]
    async fn a_document_too_large_leaves_the_others_audited() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        let before = snapshot_docs(root).await.unwrap();
        std::fs::write(
            root.join("docs/a.md"),
            format!("Value {BASE64_TOKEN} here.\n"),
        )
        .unwrap();
        std::fs::write(root.join("docs/dump.md"), vec![b'a'; 17 * 1024 * 1024]).unwrap();
        std::fs::write(
            root.join("docs/z.md"),
            "key sk-1234567890abcdefghijklmnopqrstuvwxyz\n",
        )
        .unwrap();
        let audit = audit_docs_writes(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert_eq!(audit.incomplete.len(), 1, "{:?}", audit.incomplete);
        assert!(
            audit.incomplete[0].contains("docs/dump.md"),
            "{:?}",
            audit.incomplete
        );
        assert_eq!(
            audit.possible_secrets,
            vec![
                ("docs/a.md".to_string(), vec![1]),
                ("docs/z.md".to_string(), vec![1])
            ]
        );
        assert_eq!(audit.rejections.len(), 1);
    }

    /// Nothing is set aside as binary: a file full of control bytes, a
    /// UTF-16 document in another script or a pasted terminal capture is
    /// read like any other, for known secrets and for possible ones.
    #[tokio::test]
    async fn no_document_is_set_aside_as_binary() {
        let noise: Vec<u8> = (0..4096u32).map(|i| (i * 131 % 251) as u8).collect();
        let mut bytes = noise.clone();
        bytes.extend_from_slice(b"\nkey sk-1234567890abcdefghijklmnopqrstuvwxyz\n");
        let audit = audit_of_bytes(&bytes, &SensitiveSubstrings::new()).await;
        assert_eq!(audit.rejections.len(), 1);

        let mut blob = noise;
        blob.extend_from_slice(format!("\n/ID <{HEX_TOKEN}>\n").as_bytes());
        let russian: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(
                format!("\u{414}\u{43e}\u{43a}\u{443}\u{43c}\u{435}\u{43d}\u{442}.\n\u{43a}\u{43b}\u{44e}\u{447}: {BASE64_TOKEN}\n")
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        let capture = format!("id\u{8}: {BASE64_TOKEN}\nrotate soon\n").into_bytes();
        for (index, bytes) in [blob, russian, capture].iter().enumerate() {
            let audit = audit_of_bytes(bytes, &SensitiveSubstrings::new()).await;
            assert!(audit.rejections.is_empty(), "case {index}");
            assert_eq!(audit.possible_secrets.len(), 1, "case {index}");
        }
    }

    /// The pattern list stays fast on the largest document the audit reads.
    #[test]
    fn a_large_binary_document_is_searched_in_seconds() {
        // A quarter of the audit buffer: 5 s for the whole of it, measured
        // on a debug build.
        let bytes: Vec<u8> = (0..(MAX_AUDIT_BUFFER_BYTES / 4) as u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        let started = std::time::Instant::now();
        let text = document_text(&bytes);
        let _ = check_docs_content(&text, &SensitiveSubstrings::new());
        let _ = possible_secret_lines(&text);
        let elapsed = started.elapsed();
        assert!(elapsed < std::time::Duration::from_secs(60), "{elapsed:?}");
    }

    /// Prose in an 8-bit encoding is text: accents are no reason to skip it.
    #[tokio::test]
    async fn a_document_in_a_legacy_encoding_is_read_as_text() {
        // Latin-1: one byte per accented letter, no UTF-8.
        let prose = "Pr\u{e9}sentation g\u{e9}n\u{e9}rale de la cl\u{e9} d\u{e9}ploy\u{e9}e \u{e0} l'\u{e9}t\u{e9}.\n";
        let latin1 = |text: &str| -> Vec<u8> { text.chars().map(|c| c as u8).collect() };
        let known = latin1(&format!(
            "{prose}cl\u{e9} : sk-1234567890abcdefghijklmnopqrstuvwxyz\n"
        ));
        let audit = audit_of_bytes(&known, &SensitiveSubstrings::new()).await;
        assert_eq!(audit.rejections.len(), 1);

        let possible = latin1(&format!("{prose}valeur {BASE64_TOKEN}\n"));
        let audit = audit_of_bytes(&possible, &SensitiveSubstrings::new()).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2])]
        );
    }

    /// Two places of a sensitive file can each hold a part of what the
    /// document quotes: what they hold together is judged, not each alone.
    #[tokio::test]
    async fn a_value_held_in_two_places_of_a_sensitive_file_fails_the_step() {
        let head = format!("aBcDeFg{}", "h".repeat(33));
        let secret = format!("{head}iJkLmN");
        let decoys: String = (0..70)
            .map(|index| format!("  \"k{index}\": \"x_{head}iJ\",\n"))
            .collect();
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(
            secrets.path().join("credentials.json"),
            format!("{{\n{decoys}  \"client_secret\": \"{secret}\"\n}}\n"),
        )
        .unwrap();
        let subs = scan_sensitive_files(secrets.path());
        for line in [
            format!("rotation note: x_{secret}"),
            format!("secret {secret}"),
        ] {
            let audit = audit_of(&[line.as_str()], &subs).await;
            assert_eq!(audit.rejections.len(), 1, "{line}");
        }

        let serial = format!("0123456789{}", "0".repeat(31));
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(
            secrets.path().join(".env"),
            format!("# serial: {serial}\n# api_secret: {}ab\n", &serial[1..]),
        )
        .unwrap();
        let subs = scan_sensitive_files(secrets.path());
        let line = format!("value {serial}ab");
        let audit = audit_of(&[line.as_str()], &subs).await;
        assert_eq!(audit.rejections.len(), 1);
    }

    /// A document that is not plain UTF-8 is still read: UTF-16 text, or
    /// text with a stray byte, hides nothing.
    #[tokio::test]
    async fn a_document_in_another_encoding_is_still_audited() {
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(secrets.path().join(".env"), format!("KEY={HEX_TOKEN}\n")).unwrap();
        let subs = scan_sensitive_files(secrets.path());
        let text = format!("# Notes\nValue {HEX_TOKEN} here.\n");
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let with_bom: Vec<u8> = [0xff, 0xfe].into_iter().chain(utf16.clone()).collect();
        let mut stray = text.clone().into_bytes();
        stray.insert(3, 0xff);
        let denied: Vec<u8> = "# Notes\nkey sk-1234567890abcdefghijklmnopqrstuvwxyz\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        for (index, bytes) in [utf16, with_bom, stray, denied].iter().enumerate() {
            let audit = audit_of_bytes(bytes, &subs).await;
            assert_eq!(audit.rejections.len(), 1, "case {index}");
            assert_eq!(
                audit.inspected,
                vec!["docs/notes.md".to_string()],
                "case {index}"
            );
        }
        let possible: Vec<u8> = format!("# Notes\nValue {BASE64_TOKEN} here.\n")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let audit = audit_of_bytes(&possible, &subs).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2])]
        );
    }

    /// One pass over a document made of runs, however many it holds.
    #[test]
    fn the_lines_of_many_runs_are_counted_in_one_pass() {
        let content = format!("{HEX_TOKEN}\n").repeat(60_000);
        let started = std::time::Instant::now();
        let lines = possible_secret_lines(&content);
        assert_eq!(lines.len(), 60_000);
        assert_eq!(lines.last(), Some(&60_000));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// The public metadata of a credential file is not a secret.
    #[tokio::test]
    async fn the_public_fields_of_a_credential_file_fail_nothing() {
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(
            secrets.path().join("credentials.json"),
            "{\n  \"type\": \"service_account\",\n  \"project_id\": \"my-proj-123456\",\n  \"token_uri\": \"https://oauth2.googleapis.com/token\"\n}\n",
        )
        .unwrap();
        let subs = scan_sensitive_files(secrets.path());
        let lines = [
            "We call storage.googleapis.com from the worker of my-proj-123456.",
            "It is a service_account, see https://oauth2.googleapis.com/token.",
        ];
        let audit = audit_of(&lines, &subs).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
    }

    /// A name glued to a token does not hide it from the reader.
    #[tokio::test]
    async fn a_token_after_its_name_is_still_reported() {
        let lines = [
            "GATEWAY_API_SECRET_KEY=q8ZvL0xTmR2nBkW9cYhJ1pFdS3gAeU0iOabc",
            "https://hooks.example.com/services/q8ZvL0xTmR2nBkW9cYhJ1pFdS3gAeU0iOabc",
            "PLAIN_NAME_WITHOUT_ANY_VALUE=see-the-vault-for-this-one",
        ];
        let audit = audit_of(&lines, &SensitiveSubstrings::new()).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        assert_eq!(
            audit.possible_secrets,
            vec![("docs/notes.md".to_string(), vec![2, 3])]
        );
    }

    #[test]
    fn a_rescan_adds_nothing_it_already_holds() {
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(secrets.path().join(".env"), format!("KEY={HEX_TOKEN}\n")).unwrap();
        let first = scan_sensitive_files(secrets.path());
        let mut again = scan_sensitive_files(secrets.path());
        let (entries, texts) = (again.entries.len(), again.texts.len());
        assert_eq!(entries, 1, "{:?}", again.entries);
        again.extend_from(&first);
        assert_eq!((again.entries.len(), again.texts.len()), (entries, texts));
    }

    /// A run no sensitive file holds only warns, sensitive files or not.
    #[tokio::test]
    async fn a_run_no_sensitive_file_holds_still_fails_nothing() {
        let secrets = tempfile::tempdir().unwrap();
        std::fs::write(secrets.path().join(".env"), format!("KEY={HEX_TOKEN}\n")).unwrap();
        let subs = scan_sensitive_files(secrets.path());
        let line = format!("Value {BASE64_TOKEN} here.");
        let audit = audit_of(&[line.as_str()], &subs).await;
        assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
        assert_eq!(audit.possible_secrets.len(), 1);
    }

    /// A value the scanner does not extract verbatim (JSON, YAML, a trailing
    /// comment, a file that is not UTF-8) is still a known secret.
    #[tokio::test]
    async fn a_run_of_a_sensitive_file_fails_the_step_whatever_its_syntax() {
        for (name, body) in [
            (
                ".env",
                format!("SESSION_SECRET={BASE64_TOKEN} # rotate monthly\n").into_bytes(),
            ),
            (
                "credentials.json",
                format!("{{\n  \"private_key_id\": \"{HEX_TOKEN}\",\n}}\n").into_bytes(),
            ),
            (
                "credentials.yml",
                format!("token: {BASE64_TOKEN}\n").into_bytes(),
            ),
            (
                ".env.local",
                [
                    b"\xff\xfe name\n".as_slice(),
                    format!("KEY={HEX_TOKEN}\n").as_bytes(),
                ]
                .concat(),
            ),
        ] {
            let secrets = tempfile::tempdir().unwrap();
            std::fs::write(secrets.path().join(name), &body).unwrap();
            let subs = scan_sensitive_files(secrets.path());
            let token = if body
                .windows(BASE64_TOKEN.len())
                .any(|w| w == BASE64_TOKEN.as_bytes())
            {
                BASE64_TOKEN
            } else {
                HEX_TOKEN
            };
            let line = format!("Value {token} here.");
            let audit = audit_of(&[line.as_str()], &subs).await;
            assert!(
                matches!(
                    audit.rejections.as_slice(),
                    [(_, SecretRejection::SensitiveFileSubstring { line: 2, .. })]
                ),
                "{name}: {:?}",
                audit.rejections
            );
        }
    }

    /// What a step removed or changed is named, so that what was known of
    /// it is replaced; an untouched document is not.
    #[tokio::test]
    async fn the_audit_names_every_document_the_step_changed_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture_git(root, &["init", "-q"]);
        std::fs::create_dir(root.join("docs")).unwrap();
        for name in ["kept.md", "changed.md", "removed.md"] {
            std::fs::write(root.join("docs").join(name), format!("{BASE64_TOKEN}\n")).unwrap();
        }
        fixture_git(root, &["add", "docs"]);
        let before = snapshot_docs(root).await.unwrap();
        std::fs::write(root.join("docs/changed.md"), "Clean now.\n").unwrap();
        std::fs::remove_file(root.join("docs/removed.md")).unwrap();

        let audit = audit_docs_writes(root, &SensitiveSubstrings::new(), &before)
            .await
            .unwrap();
        assert_eq!(audit.inspected, vec!["docs/changed.md", "docs/removed.md"]);
        assert_eq!(audit.possible_secrets, vec![]);
    }

    /// A value of a sensitive file is rejected whatever its form: the
    /// detector that only warns never takes it over.
    #[tokio::test]
    async fn a_sensitive_file_value_shaped_like_a_token_still_fails_the_step() {
        let mut subs = SensitiveSubstrings::new();
        subs.add(BASE64_TOKEN, ".env");
        let line = format!("Value {BASE64_TOKEN} here.");
        let audit = audit_of(&[line.as_str()], &subs).await;
        assert!(
            matches!(
                audit.rejections.as_slice(),
                [(_, SecretRejection::SensitiveFileSubstring { line: 2, .. })]
            ),
            "{:?}",
            audit.rejections
        );
    }

    /// A memory entry has no reader to warn.
    #[test]
    fn a_memory_entry_with_a_possible_secret_is_rejected() {
        for content in [
            format!("Value {BASE64_TOKEN} here."),
            "Debt TD-20260218-contexts-vs-serverdata-features is open.".to_string(),
        ] {
            assert!(
                matches!(
                    check_docs_write(&content, &empty_subs()),
                    Err(SecretRejection::HighEntropyRun { line: 1 })
                ),
                "{content}"
            );
        }
    }
}
