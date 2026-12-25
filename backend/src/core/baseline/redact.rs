//! Shared secret-redaction utility (0.8.6 #57).
//!
//! Single source of truth for "this looks like a credential, hide it" —
//! used by `db::api_call_logs` (in-place redact of stored excerpts) AND
//! the upcoming 0.10.0 `learning_candidates` (refuse content that looks
//! secret-y to avoid persisting tokens in `docs/AGENTS.md`).
//!
//! Mirrors `frontend/src/lib/bug-report.ts::redactSecrets` with a
//! superset of patterns so Rust-side coverage is at least as wide as
//! the FE-side bug-report flow.
//!
//! Design: conservative. False positives = redacted real text (still
//! readable, just less precise). False negatives = exposed credentials.
//! We err on the side of hiding.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use regex_lite::Regex;

/// One redaction pattern: source regex + replacement template. `$N`
/// back-references behave like `regex_lite::Regex::replace_all`.
struct Pattern {
    re: Regex,
    replacement: &'static str,
    gate: Gate,
    /// A match this says to leave is left as written, whatever the caller
    /// the call that wraps a value another pattern already masked).
    leave: Option<LeaveMatch>,
    /// Written in code rather than replaced by `replacement`: the regex only
    /// finds where it starts ([`mask_private_keys`]).
    mask: Option<MaskInCode>,
}

/// See [`Pattern::mask`]: the text masked, and how many secrets it held.
type MaskInCode = fn(&str) -> (String, usize);

/// See [`Pattern::leave`]: reads the match and the text it was found in.
type LeaveMatch = fn(&regex_lite::Captures<'_>, &str) -> bool;

/// A cheap test that runs before a pattern's regex: most text holds no secret,
/// and `regex_lite` (a plain NFA simulation) is slow on it, so text that cannot
/// match is turned away without reaching the regex.
///
/// The rule that keeps this safe: **a gate must hold for every text its
/// pattern matches.** It may admit too much (the regex then decides), never too
/// little. Each gate below names the literal every match of its pattern must
/// contain; `regex_lite` folds case for ASCII only, so an ASCII needle also
/// covers the `(?i)` patterns. The `gates_*` tests check the rule against the
/// regexes themselves.
#[derive(Clone, Copy)]
enum Gate {
    /// The text contains one of these substrings, byte for byte.
    Contains(&'static [&'static str]),
    /// The text contains one of these lowercase ASCII substrings, ignoring
    /// ASCII case.
    ContainsAsciiCi(&'static [&'static str]),
    /// A secret-ish name, then optional whitespace, then `:` or `=` — the tail
    /// every secret-assignment pattern shares (see [`assignment_gate`]). A
    /// quoted-value pattern also needs its quote right after the `:`/`=`, past
    /// optional whitespace; `None` for the one that takes a bare value.
    Assignment(Option<u8>),
    /// As [`Gate::Assignment`], for a value wrapped in a call (`Some("…")`,
    /// `Secret::new('…')`, the first byte past the `:`/`=` that is not
    /// up to a space opens an identifier, or a closure (`|| "…"`, .
    WrappedAssignment,
    /// As [`Gate::Assignment`], for a quoted object key (`"NAME": "value"`,
    /// `'NAME': 'value'`): the name is followed by its closing quote (escaped or
    /// not) before the `:`. Carries the quote of the key, then the quote the
    /// value opens with (`"`, `'` or the `\` of `\"`).
    QuotedKey(u8, u8),
    /// A `://` followed, before any whitespace, by a `:` and then an `@`: the
    /// userinfo of a URL of any scheme .
    UserInfo,
}

impl Gate {
    fn admits(self, text: &str) -> bool {
        match self {
            Gate::Contains(needles) => needles.iter().any(|needle| text.contains(needle)),
            Gate::ContainsAsciiCi(needles) => {
                let lowered = text.to_ascii_lowercase();
                needles.iter().any(|needle| lowered.contains(needle))
            }
            Gate::Assignment(quote) => {
                assignment_gate(text, quote.map_or(Opener::Any, Opener::Quote), None)
            }
            Gate::WrappedAssignment => assignment_gate(text, Opener::Call, None),
            Gate::QuotedKey(key, quote) => assignment_gate(text, Opener::Quote(quote), Some(key)),
            Gate::UserInfo => userinfo_gate(text),
        }
    }

    /// The literals every text this gate admits contains, for
    /// [`Prefilter::literals`]; `None` when the gate is not of that shape.
    fn literals(self) -> Option<&'static [&'static str]> {
        match self {
            Gate::Contains(needles) | Gate::ContainsAsciiCi(needles) => Some(needles),
            Gate::UserInfo => Some(&["://"]),
            Gate::Assignment(_) | Gate::WrappedAssignment | Gate::QuotedKey(..) => None,
        }
    }
}

/// ASCII whitespace: the `\s` of `regex_lite`.
fn is_regex_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// Gate of [`Gate::UserInfo`].
fn userinfo_gate(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(at) = text[from..].find("://") {
        let start = from + at + 3;
        let mut colon = false;
        for byte in &bytes[start..] {
            match *byte {
                b':' => colon = true,
                b'@' if colon => return true,
                byte if is_regex_space(byte) => break,
                _ => {}
            }
        }
        from = start;
    }
    false
}

/// One pass over a text that turns it away for a whole list of patterns at
/// once, when none of their gates can admit it: a text of short identifiers and
/// paths (the bulk of what a resource holds) then costs a single scan instead of
/// one gate per pattern. Like a gate it may admit too much, never too little.
enum Prefilter {
    /// Admits everything: what a list falls back to when its gates are not of a
    /// shape this can summarise.
    Open,
    /// Three neighbouring bytes (ASCII case folded) that begin a literal of one
    /// of the list's gates, in a bitmap indexed by a hash of the triple. A text
    /// that holds a literal holds its first three bytes side by side, so a text
    /// with no such triple holds none of the literals; a hash collision only
    /// lets a text through that the gates then turn away.
    Triples(Vec<u64>),
    /// A `:` or `=`, which every secret-assignment pattern needs.
    Separator,
}

/// Slot of a triple of bytes in the [`Prefilter::Triples`] bitmap (16 bits).
///
/// `| 0x20` folds ASCII case in one step. It also folds a few non-letters
/// together (`-` and `\r`), which only ever lets more through, and the needle
/// side and the text side fold the same way.
fn triple_slot(first: u8, second: u8, third: u8) -> usize {
    (usize::from(first | 0x20) * 961 + usize::from(second | 0x20) * 31 + usize::from(third | 0x20))
        & 0xFFFF
}

impl Prefilter {
    fn literals(gates: impl Iterator<Item = Gate>) -> Self {
        let mut slots = vec![0u64; 1 << 10];
        for gate in gates {
            let Some(needles) = gate.literals() else {
                return Prefilter::Open;
            };
            for needle in needles {
                let &[first, second, third, ..] = needle.as_bytes() else {
                    return Prefilter::Open;
                };
                let slot = triple_slot(first, second, third);
                slots[slot >> 6] |= 1 << (slot & 63);
            }
        }
        Prefilter::Triples(slots)
    }

    fn admits(&self, text: &str) -> bool {
        match self {
            Prefilter::Open => true,
            Prefilter::Triples(slots) => {
                // A plain loop: this runs on every string of every resource, and
                // an iterator chain costs several times more in a debug build.
                let bytes = text.as_bytes();
                let mut start = 0;
                while start + 3 <= bytes.len() {
                    let slot = triple_slot(bytes[start], bytes[start + 1], bytes[start + 2]);
                    if (slots[slot >> 6] >> (slot & 63)) & 1 == 1 {
                        return true;
                    }
                    start += 1;
                }
                false
            }
            Prefilter::Separator => text.bytes().any(|byte| byte == b':' || byte == b'='),
        }
    }
}

/// The BEGIN line of a PEM private key (RSA, EC, OPENSSH, ENCRYPTED, PGP);
/// what follows it is masked in code, see [`mask_private_keys`].
const PRIVATE_KEY_HEADER: &str = r"-----BEGIN ((?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?)-----";

// Source list: (regex_src, replacement, gate). Wrapped in a LazyLock so the
// regex compilation happens once on first use, not at every call.
// Invalid patterns are skipped (filtered) — the test suite verifies all
// listed patterns compile, so a runtime skip means a typo was introduced.
//
// Changing a pattern means re-checking its gate: the gate must still hold for
// everything the new pattern matches.
//
// Order matters: catch-all-line patterns (Authorization headers, JSON
// credential fields, connection strings) MUST match BEFORE the bare
// vendor prefixes so we collapse a whole header instead of only the
// token suffix.
const RAW_PATTERNS: &[(&str, &str, Gate)] = &[
    // ── Catch-all-line patterns (must run first) ───────────────────
    //
    // A PEM private key, masked whole ([`mask_private_keys`]). Public keys
    // and certificates are no secret.
    (
        PRIVATE_KEY_HEADER,
        "***REDACTED***",
        Gate::Contains(&["PRIVATE KEY"]),
    ),
    //
    // Authorization headers — case-insensitive header, scheme keyword,
    // value to whitespace. Captures Bearer / Basic / Token / Digest.
    //
    // The value never takes a `"` or a lone backslash: in JSON text the
    // header is followed by `\"` (inside a string) or `"` (ending it), and a
    // value that swallowed that backslash or quote would leave the document
    // unparseable . A backslash is part of the value only with the
    // character it escapes (`\\`, `\n`), so an escape is taken whole or not at
    // all. A value that opens with an escaped quote keeps it (group 3). An
    // escaped quote with a value character right behind it (`head\"tail`) is
    // inside the value, not its closing quote: JSON text never writes one.
    (
        r#"(?i)(authorization\s*:\s*)(bearer|basic|token|digest)\s+(\\")?(?:[^\s\\"]|\\[^\s"]|\\"[^\s\\"'`,;}\])])+"#,
        "$1$2 $3***REDACTED***",
        Gate::ContainsAsciiCi(&["authorization"]),
    ),
    // JSON-encoded credentials. `"password": "..."`, `"token": "..."`,
    // `"api_key"`, `"apiKey"`, `"secret"`, `"access_token"`, `"refresh_token"`,
    // `"client_secret"`, `"private_key"`. Ported from FE bug-report.ts
    // (one entry there) + expanded. The value reads an escaped quote (`\"`)
    // as part of it, up to the first bare quote. An excerpt cut inside the
    // value (maybe right after a backslash) has no closing quote: the value
    // then runs to the end of the text.
    (
        r#"("(?:password|token|api_key|apiKey|secret|access_token|refresh_token|client_secret|private_key)"\s*:\s*")(?:(?:\\[\s\S]|[^"\\])+\\?|\\)("|$)"#,
        "$1***REDACTED***$2",
        Gate::Contains(&[
            "\"password\"",
            "\"token\"",
            "\"api_key\"",
            "\"apiKey\"",
            "\"secret\"",
            "\"access_token\"",
            "\"refresh_token\"",
            "\"client_secret\"",
            "\"private_key\"",
        ]),
    ),
    // Connection strings with embedded credentials: scheme://user:pwd@host.
    // Covers postgres, mongodb, mysql, redis, amqp. Redacts the pwd only,
    // keeping the host visible (useful for debugging).
    (
        r"(?i)\b(postgres|postgresql|mongodb(?:\+srv)?|mysql|redis|amqp|amqps)://([^:@\s]+):([^@\s]+)@",
        "$1://$2:***REDACTED***@",
        Gate::ContainsAsciiCi(&[
            "postgres://",
            "postgresql://",
            "mongodb://",
            "mongodb+srv://",
            "mysql://",
            "redis://",
            "amqp://",
            "amqps://",
        ]),
    ),
    // the same for any other scheme (`rediss://`, `mssql://`,
    // `jdbc:sqlserver://`, `ftp://`), with or without a user (`redis://:pwd@`).
    // Neither part takes a `/`, which userinfo never holds unescaped: an `@`
    // further down a path (`https://host:443/@scope/pkg`) is no password.
    (
        r"(?i)\b([a-z][a-z0-9+.-]*)://([^:@\s/]*):([^@\s/]+)@",
        "$1://$2:***REDACTED***@",
        Gate::UserInfo,
    ),
    // Bearer / token tokens that appear bare on a line (logs without
    // explicit header). Same shape as FE but tightened to avoid common
    // false positives ("bearer-brand-name").
    (
        r"\b(Bearer|Token|Basic)\s+([A-Za-z0-9._\-+/=]{20,})",
        "$1 ***REDACTED***",
        Gate::Contains(&["Bearer", "Token", "Basic"]),
    ),
    // ── Vendor-prefixed bare tokens ────────────────────────────────
    //
    // OpenAI / Anthropic sk-* keys (live + project + service variants).
    (
        r"\bsk-[A-Za-z0-9_-]{20,}\b",
        "sk-***REDACTED***",
        Gate::Contains(&["sk-"]),
    ),
    // Anthropic Admin keys (p8e-* prefix).
    (
        r"\bp8e-[A-Za-z0-9_-]{8,}\b",
        "p8e-***REDACTED***",
        Gate::Contains(&["p8e-"]),
    ),
    // Google API keys.
    (
        r"\bAIza[0-9A-Za-z_-]{30,}\b",
        "AIza***REDACTED***",
        Gate::Contains(&["AIza"]),
    ),
    // GitHub personal / fine-grained / app / refresh / server tokens.
    (
        r"\bgh[opsur]_[A-Za-z0-9_]{30,}\b",
        "gh*_***REDACTED***",
        Gate::Contains(&["ghp_", "gho_", "ghs_", "ghu_", "ghr_"]),
    ),
    // GitHub fine-grained personal access tokens (`github_pat_<22>_<59>`): the
    // `gh*_` shape above does not read them .
    (
        r"\bgithub_pat_[A-Za-z0-9_]{30,}\b",
        "github_pat_***REDACTED***",
        Gate::Contains(&["github_pat_"]),
    ),
    // Google OAuth access (`ya29.…`) and refresh (`1//0…`) tokens, the ones of
    // `~/.gemini/oauth_creds.json` and of `gcloud` .
    (
        r"\bya29\.[A-Za-z0-9_-]{20,}",
        "ya29.***REDACTED***",
        Gate::Contains(&["ya29."]),
    ),
    (
        r"\b1//0[A-Za-z0-9_-]{40,}",
        "1//0***REDACTED***",
        Gate::Contains(&["1//0"]),
    ),
    // Slack tokens (bot, user, app, app-level, webhook).
    (
        r"\bxox[abprs]-[A-Za-z0-9-]{10,}\b",
        "xox*-***REDACTED***",
        Gate::Contains(&["xoxa-", "xoxb-", "xoxp-", "xoxr-", "xoxs-"]),
    ),
    // JWT (three dot-separated base64 segments). Conservative length
    // floor (≥20 on the header) so we don't redact arbitrary text.
    (
        r"\beyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\b",
        "***REDACTED-JWT***",
        Gate::Contains(&["eyJ"]),
    ),
    // AWS access keys.
    (
        r"\bAKIA[0-9A-Z]{16}\b",
        "AKIA***REDACTED***",
        Gate::Contains(&["AKIA"]),
    ),
    // AWS temporary (STS) access keys: the `ASIA` twin of `AKIA` .
    (
        r"\bASIA[0-9A-Z]{16}\b",
        "ASIA***REDACTED***",
        Gate::Contains(&["ASIA"]),
    ),
    // Stripe live + restricted keys (rk_live_*, rk_test_*, pk_live_*, etc.).
    // Note `${1}_${2}_` (not `$1_$2_`): regex_lite parses `$1_` as a
    // reference to group named "1_" (nonexistent → empty). Braces are
    // mandatory whenever a reference is followed by an identifier char.
    (
        r"\b(rk|pk)_(live|test)_[A-Za-z0-9]{20,}\b",
        "${1}_${2}_***REDACTED***",
        Gate::Contains(&["rk_live_", "rk_test_", "pk_live_", "pk_test_"]),
    ),
    // Stripe secret keys.
    (
        r"\bsk_(live|test)_[A-Za-z0-9]{16,}\b",
        "sk_${1}_***REDACTED***",
        Gate::Contains(&["sk_live_", "sk_test_"]),
    ),
    // GitLab personal tokens, npm and Hugging Face tokens.
    (
        r"\bglpat-[A-Za-z0-9_-]{16,}",
        "glpat-***REDACTED***",
        Gate::Contains(&["glpat-"]),
    ),
    (
        r"\bnpm_[A-Za-z0-9]{30,}\b",
        "npm_***REDACTED***",
        Gate::Contains(&["npm_"]),
    ),
    (
        r"\bhf_[A-Za-z0-9]{30,}\b",
        "hf_***REDACTED***",
        Gate::Contains(&["hf_"]),
    ),
    // Kronn's own bridge tokens (`core::bridge_token`).
    (
        r"\bkbt_[A-Za-z0-9]{16,}\b",
        "kbt_***REDACTED***",
        Gate::Contains(&["kbt_"]),
    ),
    // NVIDIA API keys (`nvapi-` and 64 characters, .
    (
        r"\bnvapi-[A-Za-z0-9_-]{20,}",
        "nvapi-***REDACTED***",
        Gate::Contains(&["nvapi-"]),
    ),
];

static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    RAW_PATTERNS
        .iter()
        .filter_map(|(src, repl, gate)| {
            Regex::new(src)
                .map(|re| Pattern {
                    re,
                    replacement: repl,
                    gate: *gate,
                    leave: None,
                    mask: (*src == PRIVATE_KEY_HEADER).then_some(mask_private_keys as MaskInCode),
                })
                .map_err(|e| {
                    tracing::warn!(pattern = %src, error = %e, "core::redact: invalid pattern skipped");
                })
                .ok()
        })
        .collect()
});

/// The prefilter of [`PATTERNS`]: built from every gate of [`RAW_PATTERNS`], a
/// superset of the patterns that compiled, so it can only admit more.
static VENDOR_PREFILTER: LazyLock<Prefilter> =
    LazyLock::new(|| Prefilter::literals(RAW_PATTERNS.iter().map(|(_, _, gate)| *gate)));

/// The prefilter of [`ASSIGNMENT`].
static ASSIGNMENT_PREFILTER: Prefilter = Prefilter::Separator;

/// Apply `patterns` sequentially and count only matches whose expanded
/// replacement differs from the matched bytes. Counting marker substrings is
/// unsafe: a secret may itself contain `***REDACTED***`, making a marker delta
/// zero even though the output changed. Using `Captures::expand` mirrors the
/// exact back-reference semantics used by `replace_all` while preserving the
/// important invariant `count > 0` iff the returned text changed.
fn apply_patterns(input: &str, patterns: &[Pattern], prefilter: &Prefilter) -> (String, usize) {
    apply_patterns_guarded(input, patterns, prefilter, None)
}

/// Decides whether a match is a credential worth masking, from its captures and
/// the text it was found in; a match it refuses is left as written.
type MatchGuard<'a> = &'a dyn Fn(&regex_lite::Captures<'_>, &str) -> bool;

/// [`apply_patterns`], with a `guard` that can leave a match as it is.
fn apply_patterns_guarded(
    input: &str,
    patterns: &[Pattern],
    prefilter: &Prefilter,
    guard: Option<MatchGuard<'_>>,
) -> (String, usize) {
    let mut out = input.to_string();
    let mut count = 0usize;
    // The prefilter's verdict on `out` as it stands: asked again each time a
    // pattern rewrites the text, since the replacement can bring literals of its
    // own (`Bearer ***REDACTED***`).
    let mut open = prefilter.admits(&out);

    for pat in patterns {
        if !open {
            break;
        }
        // The gate is checked on the text as the previous patterns left it,
        // exactly what the regex is about to see.
        if !pat.gate.admits(&out) {
            continue;
        }
        if let Some(mask) = pat.mask {
            let (masked, changed) = mask(&out);
            if changed > 0 {
                out = masked;
                count = count.saturating_add(changed);
                open = prefilter.admits(&out);
            }
            continue;
        }
        // One scan: the same expansion `replace_all` would write, counted as it
        // goes. `regex_lite` matches with a plain NFA simulation, so a second
        // scan (one to count, one to replace) doubles the cost of every
        // pattern that does match.
        let mut next = String::with_capacity(out.len());
        let mut copied = 0usize;
        let mut changed = 0usize;
        for captures in pat.re.captures_iter(&out) {
            let Some(matched) = captures.get(0) else {
                continue;
            };
            if guard.is_some_and(|guard| !guard(&captures, &out))
                || pat.leave.is_some_and(|leave| leave(&captures, &out))
            {
                continue;
            }
            next.push_str(&out[copied..matched.start()]);
            let written = next.len();
            captures.expand(pat.replacement, &mut next);
            if next[written..] != *matched.as_str() {
                changed += 1;
            }
            copied = matched.end();
        }

        if changed == 0 {
            continue;
        }
        next.push_str(&out[copied..]);
        out = next;
        count = count.saturating_add(changed);
        open = prefilter.admits(&out);
    }

    if out == input {
        (out, 0)
    } else {
        // Defensive floor: future pattern changes must never let callers see
        // changed content with a zero behavioral signal.
        (out, count.max(1))
    }
}

/// Apply every pattern once. Idempotent: running this on its own output
/// returns the same string (the replacement tokens don't match any
/// pattern themselves — verified by `redact_is_idempotent` test).
///
/// UTF-8 safe: `regex_lite::Regex::replace_all` works on `&str` so all
/// boundary handling is delegated to the regex engine.
pub fn redact_secrets(input: &str) -> String {
    redact_json_aware(input, |text| {
        apply_patterns(text, PATTERNS.as_slice(), &VENDOR_PREFILTER)
    })
    .0
}

/// Boolean version: returns `true` if ANY pattern would match. Used by
/// future 0.10.0 `learning_candidates` to *refuse* persisting content
/// that smells secret rather than just hiding it after the fact.
///
/// Cheaper than `redact_secrets` because it stops at the first match.
pub fn looks_like_secret(input: &str) -> bool {
    VENDOR_PREFILTER.admits(input)
        && PATTERNS
            .iter()
            .any(|pat| pat.gate.admits(input) && pat.re.is_match(input))
}

/// The six catch-all-line patterns that open [`RAW_PATTERNS`]; every pattern
/// after them is a vendor token shape.
const CATCH_ALL_PATTERNS: usize = 6;

/// The vendor token shapes of [`RAW_PATTERNS`] as they are looked for in a KEY NAME
/// , DERIVED from it mechanically: the same body and the same minimum
/// lengths, only the `\b` on either side dropped (a label glued to a token,
/// `old_sk-…`, `myAKIA…`, `AKIA…_old`, hides it from an anchored pattern: `_` is a
/// word character), and the vendors' own case kept. A name is a few words, so a
/// token shape inside it is a secret pasted as a key. A new vendor pattern in
/// [`RAW_PATTERNS`] is therefore covered by name without a second list to update.
fn name_token_shapes() -> impl Iterator<Item = &'static str> {
    RAW_PATTERNS
        .iter()
        .skip(CATCH_ALL_PATTERNS)
        .map(|(src, _, _)| {
            let src = src.strip_prefix(r"\b").unwrap_or(src);
            src.strip_suffix(r"\b").unwrap_or(src)
        })
}

static NAME_TOKEN_REGEXES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    name_token_shapes()
        .filter_map(|s| Regex::new(s).ok())
        .collect()
});

/// Whether a vendor token shape ([`name_token_shapes`]) appears in `name`,
/// anywhere, glued to a label or not. One exception: `sk-` inside an ordinary
/// word (`di|sk-cache-max-size-bytes`, `ta|sk-runner-…`) counts only when the
/// match holds a decimal digit or a capital, as every real `sk-` key does; a
/// kebab-case setting name holds neither. Every start is tried, so a rejected
/// match never hides a later one. The caller bounds the length of `name` (see
/// `config_salvage`).
pub fn name_embeds_vendor_token(name: &str) -> bool {
    NAME_TOKEN_REGEXES.iter().any(|re| {
        let word_prefix = re.as_str().starts_with("sk-");
        let mut from = 0;
        while let Some(m) = re.find_at(name, from) {
            let glued = name[..m.start()]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphabetic());
            let token_like = m
                .as_str()
                .bytes()
                .any(|b| b.is_ascii_digit() || b.is_ascii_uppercase());
            if !(word_prefix && glued) || token_like {
                return true;
            }
            from = m.start() + name[m.start()..].chars().next().map_or(1, char::len_utf8);
        }
        false
    })
}

// ── Secret-ASSIGNMENT patterns for audit artifacts (0.9.0 blocker) ─────
//
// `redact_secrets` above only catches vendor-prefixed (`sk-`, `AIza`…) or
// JSON-keyword (`"secret": "…"`) shapes. Audit findings exposure a different
// shape: a bare `NAME=value` / `name: value` where the NAME is secret-ish
// (`APP_SECRET=61cc…`, `apikey=…`) and the value has NO vendor prefix — so
// none of the patterns above fire. We anchor on the secret-ish NAME: this
// masks the value while NEVER touching ordinary hex checksums (which are
// path-keyed, e.g. `"docs/x.md": "<hex>"`, with no secret NAME), so the
// audit's own `docs/checksums.json` and `content_hash` fields stay intact.
//
// Two shapes, applied in order. The NAME alternation is repeated in both
// (regex_lite has no subroutines). We mask ANY non-empty value — quoted (may
// contain spaces/specials) or bare — because a short PIN or a symbol-laden
// password is just as much a exposure (Codex review P0#4); no length floor.
//   1. quoted:   NAME [:=] "…"  → keep the quotes, mask the inside. Each
//      delimiter has its own pattern so a different quote inside the secret
//      cannot terminate the match early and exposure the remaining suffix.
//   2. escaped-quoted: NAME [:=] \"…\" → the same inside JSON text, where the
//      quotes around a value are written `\"`. Keep the escaped quotes, mask
//      what they hold.
//   3. unquoted: NAME [:=] token → mask the token up to the next whitespace
//      / quote / separator. The token never ends in a backslash that escapes a
//      quote: in JSON text it would take the escape of the closing quote and
//      the document would no longer parse . A backslash belongs to the
//      token only with the character it escapes, so an escape is taken whole or
//      not at all (`\'` and `` \` `` are no JSON escapes and never end a token).
//      An escaped quote with a value character right behind it (`head\"tail`)
//      is inside the token too. A token may open with an escaped quote (a value
//      cut before its closing one), which is kept.
// Before them,  review: the value EXPRESSION of every secret NAME
// ([`mask_value_expressions`]) has each of its quoted literals masked — `"…"`,
// `'…'`, backtick, `\"…\"`, prefixed (`b"…"`, `r#"…"#`, `f"…"`, `u'…'`), in
// any position: after a type (`token: &str = "…"`), a reference (`&"…"`), a
// method call (`os.getenv("X", "…")`), as a later argument
// (`env::var_or("KEY", "…")`). The expression runs from the `:` / `=` to a `,`
// `;` `)` `]` `}` at depth 0 or the end of the line ([`expression_literals`]).
// The shapes above then keep a call readable around a masked value
// (`Some("***REDACTED***")`) and mask a bare value.
// Anchored on the secret NAME, so ordinary path-keyed hex checksums (no NAME)
// are never touched. Quoted MUST run before unquoted (the unquoted value class
// excludes quotes, so it can't consume a quoted value itself).
// `pwd` alone given a path is the shell's working directory, never a secret
// ([`working_directory`](crate::core::baseline::export_secrets::working_directory),
// Round 11, B3).
const ASSIGNMENT_NAMES: &str = r"secret|apikey|api[_-]?key|passwd|password|pwd|pin|passcode|passphrase|access[_-]?key|private[_-]?key|signing[_-]?key|encryption[_-]?key|hmac[_-]?key|client[_-]?secret|token";

/// What can follow a secret word in a name that still holds the secret
/// (`SECRET_KEY`, `TOKEN_VALUE`, `passwordString`): . A name is otherwise
/// read by its *last* word (`APP_SECRET`, `iris_token`).
const NAME_QUALIFIERS: &[&str] = &["key", "value", "string", "str"];

/// `name` (lowercase bytes) without a trailing qualifier of [`NAME_QUALIFIERS`]
/// and the whole run of `_` / `-` before it (`SECRET__KEY`, `secret--value`);
/// `None` when it has none, or nothing else.
fn without_qualifier(name: &[u8]) -> Option<&[u8]> {
    NAME_QUALIFIERS.iter().find_map(|qualifier| {
        let qualifier = qualifier.as_bytes();
        let split = name.len().checked_sub(qualifier.len())?;
        if !name[split..].eq_ignore_ascii_case(qualifier) {
            return None;
        }
        let stem = name[..split]
            .iter()
            .rposition(|byte| *byte != b'_' && *byte != b'-')
            .map_or(&name[..0], |last| &name[..=last]);
        (!stem.is_empty()).then_some(stem)
    })
}

/// Whether `name` ends with a secret word of [`ASSIGNMENT_NAMES`], with or
/// without a [`NAME_QUALIFIERS`] word after it.
fn ends_with_secret_word(name: &[u8], tails: &[Vec<u8>]) -> bool {
    let ends = |name: &[u8]| {
        tails.iter().any(|tail| {
            name.len() >= tail.len() && name[name.len() - tail.len()..].eq_ignore_ascii_case(tail)
        })
    };
    ends(name) || without_qualifier(name).is_some_and(ends)
}

/// The secret-ish name every assignment pattern opens with: a word ending in a
/// word of [`ASSIGNMENT_NAMES`], optionally followed by a [`NAME_QUALIFIERS`] one.
fn assignment_name() -> String {
    format!(
        "[a-z0-9_.-]*(?:{ASSIGNMENT_NAMES})(?:[_-]*(?:{NAME_QUALIFIERS}))?",
        NAME_QUALIFIERS = NAME_QUALIFIERS.join("|"),
    )
}

static ASSIGNMENT: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let name = assignment_name();
    let quoted_dq = format!("(?i)(\\b{name}\\b\\s*[:=]\\s*)\"((?:\\\\[\\s\\S]|[^\"\\\\])+)\"");
    let quoted_sq = format!("(?i)(\\b{name}\\b\\s*[:=]\\s*)'((?:\\\\[\\s\\S]|[^'\\\\])+)'");
    let quoted_bt = format!("(?i)(\\b{name}\\b\\s*[:=]\\s*)`((?:\\\\[\\s\\S]|[^`\\\\])+)`");
    // the inside of a `\"…\"` value. It lives in a string printed with
    // `{:?}` (or in JSON text), so it is read as that string escaped once more:
    // a plain character, an escape other than `\\` (`\n`, `\t`), or `\\` with the
    // character it escapes in the value, itself written plain or escaped. A `"`
    // inside the value is then `\\\"`, read whole, and never the closing `\"`. A
    // bare `"` ends the printed string, so the value never takes one.
    let escaped_unit = r#"[^\\"]|\\[^\\"]|\\\\(?:\\[\s\S]|[^\\"])"#;
    // The same, cut before its closing quote: it may end on the `\\` of an
    // escape whose character was cut (`token: \"abc\\`).
    let escaped_cut = format!(r#"(?:{escaped_unit})+(?:\\\\)?|\\\\"#);
    let quoted_escaped = format!(r#"(?i)(\b{name}\b\s*[:=]\s*\\")((?:{escaped_unit})+)(\\")"#);
    // a quoted value wrapped in a call, as `{:?}` prints an
    // `Option<String>` (`api_key: Some("…")`) and `{:#?}` across lines
    // (`password: Some(\n    "…",\n)`), or as code builds a secret type
    // (`token = Secret::new('…')`). The call is kept; the bare pattern below then
    // leaves it alone ([`call_of_a_masked_value`]). calls nest
    // (`Some(Token("…"))`, `Secret::new(Box::new('…'))`), so the opener repeats.
    // a space may come before the parenthesis (`strdup ("…")`), a path
    // segment may be a turbofish (`Secret::<String>::new(`; its types are a flat
    // class, so generics of any depth and lifetimes are read:
    // `::<Vec<Box<str>>>`, `::<&'static str>`), an opener may be a closure
    // (`unwrap_or_else(|| "…")`, `move |_|`), and the space after an opener may
    // be a printed `\n` / `\r` / `\t` (`{:#?}` inside a `{:?}`-printed string).
    // [`past_call_openers`], [`call_path_len`] and [`name_before_value`] read the
    // same syntax. These shapes only keep the call readable: every literal of the
    // value is masked by [`mask_value_expressions`] whatever its call.
    let ident = "[a-z_][a-z0-9_]*";
    let generic = r"<[a-z0-9_:, &'<>]*>";
    let path = format!("{ident}(?:::(?:{ident}|{generic}))*");
    let closure = r"(?:move[ \t]+)?\|[a-z0-9_, ]*\|";
    let call_space = r"(?:\s|\\[nrt])*";
    let call = format!(r"(?:(?:{path}[ \t]*\(|{closure}){call_space})+");
    let wrapped_dq = format!(r#"(?i)(\b{name}\b\s*[:=]\s*{call})"((?:\\[\s\S]|[^"\\])+)""#);
    let wrapped_sq = format!(r#"(?i)(\b{name}\b\s*[:=]\s*{call})'((?:\\[\s\S]|[^'\\])+)'"#);
    let wrapped_escaped =
        format!(r#"(?i)(\b{name}\b\s*[:=]\s*{call}\\")((?:{escaped_unit})+)(\\")"#);
    // A quoted value cut before its closing quote: the closed shapes above ran
    // first, so no closing quote is left to find — mask to the end of the text.
    // A lone backslash ending the text is part of the value (`\\?`); the quote
    // that opens it is kept, nothing is appended.
    let truncated = |quote: &str| {
        format!(r#"(?i)(\b{name}\b\s*[:=]\s*){quote}((?:\\[\s\S]|[^{quote}\\])+\\?|\\)$"#)
    };
    let truncated_dq = truncated("\"");
    let truncated_sq = truncated("'");
    let truncated_bt = truncated("`");
    // The escaped-quote form (`\"…`) lives in JSON text, so the string it opens
    // may end at its own bare closing quote: stop there, and keep that quote.
    let truncated_escaped = format!(r#"(?i)(\b{name}\b\s*[:=]\s*\\")({escaped_cut})(\\?$|")"#);
    // the same inside a call (`password: Some("…` at the end of a
    // capped stream or block): the call and the opening quote are kept.
    let truncated_wrapped = |quote: &str| {
        format!(r#"(?i)(\b{name}\b\s*[:=]\s*{call}{quote})((?:\\[\s\S]|[^{quote}\\])+\\?|\\)$"#)
    };
    let truncated_wrapped_dq = truncated_wrapped("\"");
    let truncated_wrapped_sq = truncated_wrapped("'");
    let truncated_wrapped_escaped =
        format!(r#"(?i)(\b{name}\b\s*[:=]\s*{call}\\")({escaped_cut})(\\?$|")"#);
    let unquoted = format!(
        r#"(?i)(\b{name}\b\s*[:=]\s*(?:\\")?)((?:[^\s\\"'`,;]|\\[^\s"]|\\"[^\s\\"'`,;}}\])])+)"#
    );
    // a credential file printed whole (`~/.gemini/settings.json`,
    // `.npmrc`-like JSON): the secret-ish name is a quoted object key, closed
    // by its quote before the `:`, which the shapes above never read.
    let json_key_dq = format!(r#"(?i)("{name}"\s*:\s*)"((?:\\[\s\S]|[^"\\])+)""#);
    let json_key_escaped = format!(r#"(?i)(\\"{name}\\"\s*:\s*\\")((?:{escaped_unit})+)(\\")"#);
    // the same with single quotes, as Node's `util.inspect` prints an
    // object (`{ 'x-api-key': '…' }`) and Python a dict.
    let json_key_sq = format!(r#"(?i)('{name}'\s*:\s*)'((?:\\[\s\S]|[^'\\])+)'"#);
    // a key in one quote and its value in the other: `util.inspect`
    // and Python's `repr` print `{ 'x-api-key': "it's…" }` when the value holds
    // a `'`, and a JS literal can read `{ "token": '…' }`.
    let json_key_sq_dq = format!(r#"(?i)('{name}'\s*:\s*)"((?:\\[\s\S]|[^"\\])+)""#);
    let json_key_dq_sq = format!(r#"(?i)("{name}"\s*:\s*)'((?:\\[\s\S]|[^'\\])+)'"#);
    // the same inside a string printed with `{:?}`, where the double
    // quotes are escaped: `{ \"token\": '…' }`, `{ 'token': \"…\" }`. A
    // single-quoted value there is read as escaped once more, as `escaped_unit`
    // reads a `\"…\"` one (a `"` inside it is `\\\"`).
    let json_key_escaped_sq =
        format!(r#"(?i)(\\"{name}\\"\s*:\s*)'((?:[^\\']|\\[^\\]|\\\\(?:\\[\s\S]|[^\\]))+)'"#);
    let json_key_sq_escaped = format!(r#"(?i)('{name}'\s*:\s*\\")((?:{escaped_unit})+)(\\")"#);
    let leave_call: Option<LeaveMatch> = Some(call_of_a_masked_value);
    [
        (quoted_dq, "$1\"***REDACTED***\"", Gate::Assignment(Some(b'"')), None),
        (quoted_sq, "$1'***REDACTED***'", Gate::Assignment(Some(b'\'')), None),
        (quoted_bt, "$1`***REDACTED***`", Gate::Assignment(Some(b'`')), None),
        (quoted_escaped, "$1***REDACTED***$3", Gate::Assignment(Some(b'\\')), None),
        (wrapped_dq, "$1\"***REDACTED***\"", Gate::WrappedAssignment, None),
        (wrapped_sq, "$1'***REDACTED***'", Gate::WrappedAssignment, None),
        (wrapped_escaped, "$1***REDACTED***$3", Gate::WrappedAssignment, None),
        (truncated_dq, "$1\"***REDACTED***", Gate::Assignment(Some(b'"')), None),
        (truncated_sq, "$1'***REDACTED***", Gate::Assignment(Some(b'\'')), None),
        (truncated_bt, "$1`***REDACTED***", Gate::Assignment(Some(b'`')), None),
        (truncated_escaped, "$1***REDACTED***$3", Gate::Assignment(Some(b'\\')), None),
        (truncated_wrapped_dq, "$1***REDACTED***", Gate::WrappedAssignment, None),
        (truncated_wrapped_sq, "$1***REDACTED***", Gate::WrappedAssignment, None),
        (truncated_wrapped_escaped, "$1***REDACTED***$3", Gate::WrappedAssignment, None),
        (unquoted, "$1***REDACTED***", Gate::Assignment(None), leave_call),
        (json_key_dq, "$1\"***REDACTED***\"", Gate::QuotedKey(b'"', b'"'), None),
        (json_key_escaped, "$1***REDACTED***$3", Gate::QuotedKey(b'"', b'\\'), None),
        (json_key_sq, "$1'***REDACTED***'", Gate::QuotedKey(b'\'', b'\''), None),
        (json_key_sq_dq, "$1\"***REDACTED***\"", Gate::QuotedKey(b'\'', b'"'), None),
        (json_key_dq_sq, "$1'***REDACTED***'", Gate::QuotedKey(b'"', b'\''), None),
        (json_key_escaped_sq, "$1'***REDACTED***'", Gate::QuotedKey(b'"', b'\''), None),
        (json_key_sq_escaped, "$1***REDACTED***$3", Gate::QuotedKey(b'\'', b'\\'), None),
    ]
    .into_iter()
    .filter_map(|(src, repl, gate, leave)| {
        Regex::new(&src)
            .map(|re| Pattern {
                re,
                replacement: repl,
                gate,
                leave,
                mask: None,
            })
            .map_err(|e| {
                tracing::warn!(pattern = %src, error = %e, "core::redact: invalid assignment pattern skipped");
            })
            .ok()
    })
    .collect()
});

/// whether a bare-value match (group 2) is only the calls
/// that wrap a quoted value the wrapped patterns already masked: it is then left
/// as written, so the mask reads `api_key: Some("***REDACTED***")` rather than
/// swallowing the `Some(`.
///
/// The text from group 2 on is read as call openers ([`past_call_openers`]:
/// `Some(`, `Some(Token(`, `Secret::new(`, `strdup (`, `Secret::<String>::new(`,
/// `unwrap_or_else(||`). That is the case when there is at least one and either
/// - group 2 goes on past them with only the escaped opening quote and the mask
///   (`Some(\"***REDACTED***`, inside a printed string), followed by the closing
///   quote (`\"`, or the bare `"` of the string around it) or by the end of the
///   text (a value cut before its closing quote);
/// - or group 2 ends within them the bare value stops at the space of
///   `strdup (`, or at the `,` of a turbofish) and the text after them is a
///   closed mask (`"***REDACTED***"`) or a mask cut at the end of the text
///   (`"***REDACTED***`, left by the patterns of a wrapped value cut before its
///   closing quote). The openers take the whitespace after each of them,
///   `{:#?}` putting each on its own line.
///
/// Anything else after the call (a value not masked, nothing at all) has the
/// call masked with it.
fn call_of_a_masked_value(captures: &regex_lite::Captures<'_>, text: &str) -> bool {
    const MASKED: &[&str] = &[
        "\"***REDACTED***\"",
        "'***REDACTED***'",
        "`***REDACTED***`",
        "\\\"***REDACTED***\\\"",
    ];
    const MASKED_TO_THE_END: &[&str] = &["\"***REDACTED***", "'***REDACTED***"];
    let (Some(value), Some(matched)) = (captures.get(2), captures.get(0)) else {
        return false;
    };
    let from = &text[value.start()..];
    let (rest, openers) = past_call_openers(from);
    if openers == 0 {
        return false;
    }
    // The openers are ASCII: `consumed` is a character boundary.
    let consumed = from.len() - rest.len();
    // An escaped mask, then its closing quote (`\"`, or the bare `"` of the
    // string around it) or the end of the text (a value cut before it).
    let escaped_mask_ends = |text: &str| {
        text.strip_prefix(ESCAPED_MASK).is_some_and(|after| {
            after.starts_with('"') || after.starts_with("\\\"") || after.is_empty() || after == "\\"
        })
    };
    match value.as_str().get(consumed..) {
        Some(inside) if !inside.is_empty() => {
            inside == ESCAPED_MASK && escaped_mask_ends(&text[matched.end() - inside.len()..])
        }
        _ => {
            MASKED.iter().any(|masked| rest.starts_with(masked))
                || MASKED_TO_THE_END.contains(&rest)
                || escaped_mask_ends(rest)
        }
    }
}

/// The mask of a `\"…\"` value, from its opening quote.
const ESCAPED_MASK: &str = "\\\"***REDACTED***";

/// `text` past the call openers it starts with, and how many there were: the
/// `call` of [`ASSIGNMENT`], read by hand. An opener is a call path
/// ([`call_path_len`]) then `(`, with spaces or tabs between them (`strdup (`,
/// , or a closure ([`closure_len`]); each takes the whitespace after
/// it, printed `\n` / `\r` / `\t` included ([`past_call_space`]).
fn past_call_openers(mut text: &str) -> (&str, usize) {
    let mut openers = 0;
    loop {
        let opener = closure_len(text).or_else(|| {
            let path = call_path_len(text);
            if path == 0 {
                return None;
            }
            let spaced = text[path..].trim_start_matches([' ', '\t']);
            spaced
                .starts_with('(')
                .then(|| text.len() - spaced.len() + 1)
        });
        let Some(length) = opener else {
            return (text, openers);
        };
        text = past_call_space(&text[length..]);
        openers += 1;
    }
}

/// A byte of a closure's parameters (`|x, _|`), as the `closure` of
/// [`ASSIGNMENT`] reads them.
fn closure_param_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b',' | b' ')
}

/// A byte inside a turbofish's angle brackets (`::<String>`,
/// `::<Vec<Box<str>>>`, `::<&'static str>`), as the flat class of the `generic`
/// of [`ASSIGNMENT`] reads it: nested angle brackets and lifetimes included.
fn generic_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(byte, b'_' | b':' | b',' | b' ' | b'&' | b'\'' | b'<' | b'>')
}

/// Length of the closure opener `text` starts with (`||`, `|x|`, `move |_|`;
/// , or `None`.
fn closure_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut at = 0;
    if bytes.len() > 4 && bytes[..4].eq_ignore_ascii_case(b"move") {
        let spaces = bytes[4..]
            .iter()
            .take_while(|byte| matches!(byte, b' ' | b'\t'))
            .count();
        if spaces > 0 && bytes.get(4 + spaces) == Some(&b'|') {
            at = 4 + spaces;
        }
    }
    if bytes.get(at) != Some(&b'|') {
        return None;
    }
    let params = bytes[at + 1..]
        .iter()
        .take_while(|byte| closure_param_byte(**byte))
        .count();
    (bytes.get(at + 1 + params) == Some(&b'|')).then_some(at + params + 2)
}

/// `text` past the whitespace after a call opener: ASCII whitespace, and the
/// `\n`, `\r`, `\t` escapes of a `{:#?}` dump printed again with `{:?}`.
fn past_call_space(mut text: &str) -> &str {
    loop {
        text = text.trim_start_matches(is_regex_space_char);
        match text.as_bytes() {
            [b'\\', escape, ..] if matches!(escape.to_ascii_lowercase(), b'n' | b'r' | b't') => {
                text = &text[2..];
            }
            _ => return text,
        }
    }
}

/// `text` without the whitespace a call opener may have after it, read from
/// the end ([`past_call_space`]).
fn before_call_space(mut text: &str) -> &str {
    loop {
        text = text.trim_end_matches(is_regex_space_char);
        match text.as_bytes() {
            [.., b'\\', escape] if matches!(escape.to_ascii_lowercase(), b'n' | b'r' | b't') => {
                text = &text[..text.len() - 2];
            }
            _ => return text,
        }
    }
}

/// Length of the call path `text` starts with (`Some`, `Secret::new`,
/// `Secret::<Vec<Box<str>>>::new`): ASCII identifiers joined by `::`, a segment
/// being a turbofish , as the `path` of [`ASSIGNMENT`] reads them; 0
/// when it starts with none. A turbofish is the longest run of [`generic_byte`]
/// after its `<`, up to the last `>` in it, as the greedy flat class of the
/// regex takes it.
fn call_path_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let identifier_end = |from: usize| -> Option<usize> {
        let first = bytes.get(from)?;
        if !(first.is_ascii_alphabetic() || *first == b'_') {
            return None;
        }
        let length = bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
            .count();
        Some(from + length)
    };
    let generic_end = |from: usize| -> Option<usize> {
        if bytes.get(from) != Some(&b'<') {
            return None;
        }
        let inside = &bytes[from + 1..];
        let run = inside
            .iter()
            .take_while(|byte| generic_byte(**byte))
            .count();
        inside[..run]
            .iter()
            .rposition(|byte| *byte == b'>')
            .map(|last| from + 2 + last)
    };
    let Some(mut end) = identifier_end(0) else {
        return 0;
    };
    while text[end..].starts_with("::") {
        match identifier_end(end + 2).or_else(|| generic_end(end + 2)) {
            Some(next) => end = next,
            None => break,
        }
    }
    end
}

/// `text` without the call path it ends with ([`call_path_len`] read from the
/// end): `Some`, `Secret::new`, `Secret::<String>::new`.
fn before_call_path(mut text: &str) -> &str {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    loop {
        text = text.trim_end_matches(word);
        if let Some(path) = text.strip_suffix("::") {
            text = path;
        } else if let Some(path) = before_turbofish(text) {
            text = path;
        } else {
            return text;
        }
    }
}

/// `text` without the turbofish it ends with (`::<String>`,
/// `::<Vec<Box<str>>>`, `::<&'static str>`): the run of [`generic_byte`] the
/// text ends with is cut at its first `::<`, where the flat class of the regex,
/// read from the left, opens it.
fn before_turbofish(text: &str) -> Option<&str> {
    if !text.ends_with('>') {
        return None;
    }
    let run = text
        .bytes()
        .rev()
        .take_while(|byte| generic_byte(*byte))
        .count();
    // The run is ASCII: its start is a character boundary.
    let start = text.len() - run;
    // `::` is part of the run (`:` is a type byte), so a `::<` is inside it.
    let opens = text[start..].find("::<")?;
    Some(&text[..start + opens])
}

/// `text` without the closure opener it ends with ([`closure_len`] read from
/// the end): `||`, `|x|`, `move |_|`.
fn before_closure(text: &str) -> Option<&str> {
    let before = text
        .strip_suffix('|')?
        .trim_end_matches(|c: char| u8::try_from(c).is_ok_and(closure_param_byte))
        .strip_suffix('|')?;
    let spaced = before.trim_end_matches([' ', '\t']);
    let bytes = spaced.as_bytes();
    if spaced.len() < before.len()
        && bytes.len() >= 4
        && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b"move")
    {
        let head = &spaced[..spaced.len() - 4];
        if !head.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            return Some(head);
        }
    }
    Some(before)
}

fn is_regex_space_char(c: char) -> bool {
    u8::try_from(c).is_ok_and(is_regex_space)
}

// ──  review — every literal of a secret's value expression ──────
//
// The patterns of [`ASSIGNMENT`] read a quoted value right after `NAME [:=]` or
// after the calls their `call` reads. Anything else in front of the literal
// (a type: `token: &str = "…"`; a prefix: `b"…"`, `r#"…"#`, `&"…"`; a method:
// `os.getenv("X", "…")`) or a second literal (`env::var_or("KEY", "…")`) used
// to leave it in clear. This pass reads the value expression itself: from the
// `:` / `=` to its end, every quoted literal inside it is masked.
//
// Round 2: a quote after `.` `!` `?` opens the value unless it closes a
// sentence (`$salt."…"`, `ok?"…":"x"` vs `… the key Y.", "b"`); a line whose
// next non-blank line starts with a continuation operator goes on there
// (`\n    .unwrap_or("…")`, `\n  || "…"`); a bare `"` after a `\"…\"` literal
// closes the `{:?}` string around the expression; and the pass stays linear
// on any input ([`CutMemo`], tails judged once).
//
// Round 3: the line also goes on when nothing was read since the `:` / `=`
// (`const token =\n  process.env.T ?? "…"`) or when it ends with an operator
// (`x ||\n  "…"`, `ok ?\n  "…" :`, `salt +`, `$salt .`, Go's `f(…).\n\tOr("…")`),
// as [`Carry`] reads from the last bytes of the line, tracked as it is read.
//
// Round 4: a trailing comment (`x || // default`, `x || # fallback`,
// `x || /* … */`) is blanks for how the line ends, so it no longer hides the
// operator before it; a `//` with no text after it is Perl's defined-or and
// carries the line ([`Comment`]).
//
// Round 5: a unified diff is also read in its old and new versions
// ([`diff_versions`]), so the carry that enters a `-` run enters the `+` run
// after it and a context line after both goes on from either; a line also
// goes on after the word `or` / `and`, a ` ..` or a `^` ([`LineEnd`]); `--`
// comments (Lua's `--[[ … ]]` too) are blanks like `//`, and after an operator
// any `#` opens a comment (`x || #[c]`); a bare `#"…"#` is a raw string; a
// literal that its comment line does not close is masked whole, but the next
// line is still read as code.
//
// Round 6: the mirror of round 5, a next line that starts with the word `or` /
// `and` (`local t = os.getenv("T")\n  or "…"`), Lua's `..` or Perl's `//`
// also goes on, after a trailing comment and in both diff versions too
// ([`continued_at`], [`leading_word_operator`]).
//
// Round 7: a line that holds only comments (`--`, `#`, `//`, `/* … */`, Lua's
// `--[[ … ]]`, a block across lines) is skipped like a blank one when looking
// for that leading operator (`x\n  -- c\n  or "…"`), in diff versions too, and
// its literals are still read ([`comment_run`]); Lua's long bracket `[[…]]` /
// `[==[…]==]` is a literal where a value starts (not `a[[1]]`).
//
// Second security review: a generic stays open past a line break while its
// list goes on (`Option<\n    String,\n> = …`, [`generic_goes_on`]), and the
// `>` of `->` / `=>` closes none; after an operator `.` / `?` / `!` (`$p.":"`,
// `??":…"`, a ternary `?" ":`) a quote opens a literal, whatever starts it;
// a comment opens glued to `:` `(` `[` `{` `,` `^` too (`:/* c */`, `(// c`);
// a line comment's literal stops at its line end; a `[[…]]` body's own
// literals are read too (a nested array); line starts are tracked forward
// ([`CutMemo::line_start`]), `\r` a line break as everywhere else.
//
// Round 9: a `,` at the value's own depth ends it only before a new key
// (`name =`, `name:`, `"name":`, `'name' =>`, [`key_follows`]); otherwise the
// value goes on (`token = x, "…"`, a Python tuple), and a line that ends with
// that `,` carries it like `||`. A line that starts with a `,` (comma-first
// style) continues the value and an open generic like a leading `||`.

/// The name a value expression follows, then its `:` / `=`: the name of
/// [`ASSIGNMENT`], optionally closed by its key quote, escaped or not
/// (`"token":`, `\"token\":`, `'token' =>`). Group 1 is the name.
static VALUE_EXPRESSION_NAME: LazyLock<Regex> = LazyLock::new(|| {
    let name = assignment_name();
    Regex::new(&format!(r#"(?i)\b({name})\b(?:\\?["'])?\s*[:=]"#))
        .expect("static value-expression regex")
});

/// Gate of [`VALUE_EXPRESSION_NAME`]: a secret-ish name, its key quote (escaped
/// or not) if any, optional whitespace, then `:` or `=` ([`assignment_gate`]
/// with any opener, for a bare name and both key quotes).
fn value_expression_gate(text: &str) -> bool {
    [None, Some(b'"'), Some(b'\'')]
        .into_iter()
        .any(|key_quote| assignment_gate(text, Opener::Any, key_quote))
}

/// Literal prefixes read before any quote (Rust `b`, `r`, `br`; Python `b`,
/// `r`, `f`, `u` and their pairs), lowercase.
const LITERAL_PREFIXES: &[&str] = &["b", "r", "br", "rb", "f", "fr", "rf", "u", "ur", "ru"];

/// Literal prefixes read before a double quote only (Rust `c`, `cr`; C++ `L`,
/// `u8`): before a `'` they are words (`l'été`).
const DOUBLE_QUOTE_PREFIXES: &[&str] = &["c", "cr", "l", "u8"];

/// Whether `word` is a literal prefix of `quote` ([`LITERAL_PREFIXES`],
/// [`DOUBLE_QUOTE_PREFIXES`]), ASCII case ignored.
fn literal_prefix(word: &str, quote: u8) -> bool {
    let known = |list: &[&str]| list.iter().any(|known| word.eq_ignore_ascii_case(known));
    known(LITERAL_PREFIXES) || (quote == b'"' && known(DOUBLE_QUOTE_PREFIXES))
}

/// An identifier byte for the expression reader: ASCII word bytes and every
/// byte of a non-ASCII character (`l'été`: an apostrophe, not a quote).
fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// The quoted literals inside the value expression that starts at `from` (right
/// after the `:` / `=` of a secret-ish name), as the ranges of their bodies
/// between their quotes, and where the expression ends. `memo` remembers the
/// literals already found to run to the end of the text ([`CutMemo`]).
///
/// The expression ends at a `;` `)` `]` `}` at depth 0 (brackets, parens,
/// braces opened inside it; a `<` right after a word or a `:` opens a generic,
/// closed by `>` but not the `>` of `->` / `=>`, or by anything that closes
/// what holds it, or by a line break unless its list goes on there:
/// [`generic_goes_on`]), at a `,` at depth 0 that a new key follows
/// (`, name = …`, `, "name": …`: [`key_follows`]; before anything else the
/// value goes on: `token = x, "…"`), or at the end of
/// the line: a line break, or a printed `\n` / `\r` (a `{:#?}` dump printed
/// with `{:?}`), at depth 0 only, as the call shapes read one inside a call.
/// The line does not end it when nothing but blanks was read since the `:` /
/// `=`, when the line ends with a continuation operator (`||`, `?`, `+`, `^`,
/// a `,`, the word `or` / `and`, a ` ..`…, [`LineEnd`], [`Carry::after`]), or
/// when the next non-blank line starts with one (`.unwrap_or(…)`, `|| "…"`,
/// `, "…"`), lines that hold only
/// comments between them skipped like blank ones ([`comment_run`]): [`Carry`],
/// [`continued_at`]. A comment (`//`, `#`, `--`, `/* … */` or Lua's
/// `--[[ … ]]` after a blank or an operator; after an operator any `#`, even
/// `#[` or `#!`; glued to `:` `(` `[` `{` `,` `^` too: [`comment_opens`])
/// counts as blanks for how the line ends, and
/// its brackets, `,` and `;` end nothing, but a literal inside it is still
/// read; one that its line does not close is masked to that line's end, and
/// reading goes on at that line's break, as code. A `//` with nothing after it (Perl's
/// defined-or) carries the line, and a block comment runs across line breaks
/// to its end. A diff's two versions are read by [`mask_value_expressions`].
/// It also ends at a `"`, `\"` or backtick that cannot open a literal (right
/// after a word, a closer or an escaped backslash; after a `.` `!` `?` when it
/// closes a sentence rather than opens a value, as [`read_literal`] tells: an
/// operator `.` `?` `!`, as in `$p.":"` or `??":…"`, never does): that
/// quote closes the string the expression is written in (`left: "Cfg { token:
/// abc }"`, `"… password=X and the key Y."`), as does a bare `"` once an
/// escaped literal was read (`left: "token: \"…\""`: the expression is inside
/// a string printed with `{:?}`, which that `"` closes).
///
/// A literal is `"…"`, `'…'`, a backtick one, or `\"…\"` (inside a string
/// printed with `{:?}`, read as escaped twice), after an optional prefix
/// (`b`, `r`, `f`, `u`…, [`LITERAL_PREFIXES`]) and, after an `r` or no word,
/// `#`s that its end repeats (`r#"…"#`, Swift's `#"…"#`), or Lua's long
/// bracket `[[…]]` / `[=[…]=]` (closed by the same number of `=`s, across
/// lines) where a value starts: first, or after an operator, an opener or the
/// word `or` / `and`, never after a name or a closer (`a[[1]]` is an index);
/// the literals inside a `[[…]]` are read too, as it may be a nested array
/// (`new Map([[k, "…"]])`: [`literals_within`]).
/// A `'` right after a word is an apostrophe (`it's`),
/// and after `&` or `<` (or a `,` in a generic) a lifetime (`&'static`). A
/// literal not closed runs to the end of the text, and an escaped one stops at
/// a bare `"` (the string around it ends there), which ends the expression too.
/// A quote right after a mask (`***REDACTED***"`) closes what that mask
/// replaced, never opens a literal, so a second pass changes nothing.
fn expression_literals(
    text: &str,
    from: usize,
    memo: &mut CutMemo,
) -> (Vec<std::ops::Range<usize>>, usize) {
    let bytes = text.as_bytes();
    let mut literals = Vec::new();
    // What each open bracket expects; a generic's `>` is "soft": anything that
    // closes what holds it closes it too.
    let mut open: Vec<u8> = Vec::new();
    let pop_generics = |open: &mut Vec<u8>| {
        while open.last() == Some(&b'>') {
            open.pop();
        }
    };
    // Whether an escaped literal was read: the expression is then inside a
    // string printed with `{:?}`, and a bare `"` closes that string.
    let mut printed = false;
    // How the line read so far ends ([`LineEnd`]), which [`Carry::after`]
    // reads at a line break without looking back, and whether the byte read
    // last was a blank.
    let mut line = LineEnd::default();
    let mut blank = false;
    // The comment being read, if any ([`Comment`]): blanks for `line`, and
    // its brackets, `,` and `;` end nothing.
    let mut comment: Option<Comment> = None;
    // Whether a `lambda` was read: an `ident:` after a `,` is then one of its
    // parameters, not a new key ([`key_follows`]).
    let mut lambda = false;
    let mut at = from;
    let mut steps = 0usize;
    let ends = loop {
        if at >= bytes.len() {
            break bytes.len();
        }
        steps += 1;
        let byte = bytes[at];
        let printed_break = byte == b'\\' && matches!(bytes.get(at + 1), Some(b'n' | b'r'));
        let line_break = matches!(byte, b'\n' | b'\r') || printed_break;
        if let Some(kind) = comment.filter(|kind| kind.spans_lines() || !line_break) {
            if let Some(length) = kind.closes_at(bytes, at) {
                comment = None;
                blank = true;
                at += length;
                continue;
            }
            let printed_blank = byte == b'\\' && bytes.get(at + 1) == Some(&b't');
            if !matches!(byte, b' ' | b'\t' | b'\n' | b'\r') && !printed_blank && !printed_break {
                if let Some(Comment::Line { text }) = comment.as_mut() {
                    *text = true;
                }
            }
            // A literal inside it is still read (fail-closed: `$x // "…"` is
            // Perl's defined-or, and what was masked before stays masked).
            let escaped = match byte {
                b'"' if printed => break at,
                b'"' | b'\'' | b'`' => false,
                b'\\' if bytes.get(at + 1) == Some(&b'"') => true,
                _ => {
                    at += if byte == b'\\' { 2 } else { 1 };
                    continue;
                }
            };
            let found = read_literal(text, from, at, &open, memo);
            // A literal of a line comment that its line does not close is
            // masked to the end of that line: the comment ends with its line,
            // and the next line is read as code (`x || #"c\n  "…"`), its line
            // break and code kept  second security review).
            if !kind.spans_lines() {
                if let Quote::Literal { body, .. } | Quote::Cut(body) = &found {
                    let line_end = memo.line_break_after(bytes, at + 1);
                    if line_end < body.end {
                        if line_end > body.start {
                            literals.push(body.start..line_end);
                        }
                        at = line_end;
                        continue;
                    }
                }
            }
            match found {
                Quote::Literal { body, next } => {
                    literals.push(body);
                    printed |= escaped;
                    at = next;
                }
                Quote::Cut(body) => {
                    let end = body.end;
                    literals.push(body);
                    break end;
                }
                Quote::Skip(next) => at = next,
                Quote::Ends => break at,
            }
            continue;
        }
        if let Some((kind, length)) = comment_opens(bytes, from, at, line.operator()) {
            comment = Some(kind);
            blank = true;
            at += length;
            continue;
        }
        // How the line ends, read at a line break: a line comment with no text
        // (`$ENV{X} //`) is Perl's defined-or, which carries anything.
        let carry = match comment {
            Some(Comment::Line { text: false }) => Carry::Any,
            _ => Carry::after(line),
        };
        if line_break {
            comment = None;
        }
        // Where reading goes on past a line break ([`continued_at`]): the code
        // there, or a comment-only line  round 7) read as a comment.
        let go_on = |next: Next, comment: &mut Option<Comment>, blank: &mut bool| match next {
            Next::Code(index) => index,
            Next::Comment { at, kind, length } => {
                *comment = Some(kind);
                *blank = true;
                at + length
            }
        };
        // How the line ended before this byte, for a Lua long bracket.
        let line_before = line;
        // Python's `lambda a, b: …`: its `b:` is a parameter, not a key.
        if byte == b'l'
            && (at == from || !word_byte(bytes[at - 1]))
            && bytes[at..].starts_with(b"lambda")
            && !bytes.get(at + 6).copied().is_some_and(word_byte)
        {
            lambda = true;
        }
        let printed_blank = byte == b'\\' && matches!(bytes.get(at + 1), Some(b'n' | b'r' | b't'));
        if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') || printed_blank {
            blank = true;
        } else {
            line.read(bytes, at, blank);
            blank = false;
        }
        let quote = match byte {
            b'(' => {
                open.push(b')');
                None
            }
            b'[' => {
                //  round 7: Lua's long bracket `[[…]]` / `[=[…]=]` is a
                // literal where a value starts (first, or after an operator or
                // an opener), not after a name or a closer (`a[[1]]`).
                let equals = bytes[at + 1..]
                    .iter()
                    .take_while(|byte| **byte == b'=')
                    .count();
                expression_work(equals + 1);
                let previous = line_before.tail[1];
                let value_starts = previous == 0
                    || line_before.word_operator
                    || !(word_byte(previous)
                        || matches!(previous, b')' | b']' | b'}' | b'"' | b'\'' | b'`'));
                if value_starts && bytes.get(at + 1 + equals) == Some(&b'[') {
                    let close = format!("]{}]", "=".repeat(equals));
                    match scan_body(text, at + 2 + equals, b']', false, true, &close, memo) {
                        Quote::Literal { body, next } => {
                            literals.push(body.clone());
                            // A `[[` may also be a nested array (`new Map([[k,
                            // "…"]])`): the literals inside it are read too, so
                            // each is judged on its own  second
                            // security review).
                            if equals == 0 {
                                literals.extend(literals_within(text, body, &open, memo));
                            }
                            at = next;
                            continue;
                        }
                        Quote::Cut(body) => {
                            let end = body.end;
                            literals.push(body);
                            break end;
                        }
                        Quote::Skip(next) => {
                            at = next;
                            continue;
                        }
                        Quote::Ends => break at,
                    }
                }
                open.push(b']');
                None
            }
            b'{' => {
                open.push(b'}');
                None
            }
            b'<' => {
                if at > from && (word_byte(bytes[at - 1]) || bytes[at - 1] == b':') {
                    open.push(b'>');
                }
                None
            }
            b'>' => {
                // The `>` of `->` / `=>` closes no generic (`Result<fn() ->
                // String, E>`), unless that `-` is a diff line's marker.
                let arrow = at > from
                    && matches!(bytes[at - 1], b'-' | b'=')
                    && !(at - 1 == 0 || matches!(bytes[at - 2], b'\n' | b'\r'));
                if open.last() == Some(&b'>') && !arrow {
                    open.pop();
                }
                None
            }
            b')' | b']' | b'}' => {
                pop_generics(&mut open);
                match open.iter().rposition(|expected| *expected == byte) {
                    Some(index) => open.truncate(index),
                    None if open.is_empty() => break at,
                    None => {}
                }
                None
            }
            b';' => {
                pop_generics(&mut open);
                if open.is_empty() {
                    break at;
                }
                None
            }
            //  round 9: a `,` at the value's own depth ends it only
            // before a new key (`token = "…", name = …`); otherwise the value
            // goes on (a Python tuple, a Ruby array: `token = x, "…"`).
            b',' => {
                if open.is_empty() && key_follows(bytes, at, lambda, memo) {
                    break at;
                }
                None
            }
            b'\n' | b'\r' => {
                if !generic_goes_on(bytes, &open, line, at, false, memo) {
                    pop_generics(&mut open);
                }
                if open.is_empty() {
                    match continued_at(text, at, false, carry, memo) {
                        Some(next) => {
                            at = go_on(next, &mut comment, &mut blank);
                            continue;
                        }
                        None => break at,
                    }
                }
                None
            }
            b'\\' => match bytes.get(at + 1) {
                Some(b'n' | b'r') => {
                    if !generic_goes_on(bytes, &open, line, at, true, memo) {
                        pop_generics(&mut open);
                    }
                    if open.is_empty() {
                        match continued_at(text, at, true, carry, memo) {
                            Some(next) => {
                                at = go_on(next, &mut comment, &mut blank);
                                continue;
                            }
                            None => break at,
                        }
                    }
                    at += 2;
                    continue;
                }
                Some(b'"') => Some(true),
                _ => {
                    at += 2;
                    continue;
                }
            },
            b'"' if printed => break at,
            b'"' | b'\'' | b'`' => Some(false),
            _ => None,
        };
        let Some(escaped) = quote else {
            at += 1;
            continue;
        };
        match read_literal(text, from, at, &open, memo) {
            Quote::Literal { body, next } => {
                literals.push(body);
                printed |= escaped;
                at = next;
            }
            Quote::Cut(body) => {
                let end = body.end;
                literals.push(body);
                break end;
            }
            Quote::Skip(next) => at = next,
            Quote::Ends => break at,
        }
    };
    expression_work(steps);
    (literals, ends)
}

/// The quoted literals inside `body`, the body of a Lua long bracket `[[…]]`
/// that may as well be a nested array (`[[k, "…"]]`), each cut at the end of
/// `body`; `open` are the brackets open around it. Reads `body` once (a scan
/// past its end stops at the closing quote met first, so it reads no byte
/// another scan of the same quote reads).
fn literals_within(
    text: &str,
    body: std::ops::Range<usize>,
    open: &[u8],
    memo: &mut CutMemo,
) -> Vec<std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = body.start;
    while at < body.end {
        let quote = match bytes[at] {
            b'"' | b'\'' | b'`' => true,
            b'\\' => bytes.get(at + 1) == Some(&b'"'),
            _ => false,
        };
        if !quote {
            at += if bytes[at] == b'\\' { 2 } else { 1 };
            continue;
        }
        match read_literal(text, body.start, at, open, memo) {
            Quote::Literal { body: inner, next } if next <= body.end => {
                found.push(inner);
                at = next;
            }
            Quote::Literal { body: inner, .. } | Quote::Cut(inner) => {
                if inner.start < body.end {
                    found.push(inner.start..body.end);
                }
                break;
            }
            Quote::Skip(next) => at = next,
            Quote::Ends => at += 1,
        }
    }
    expression_work(at.min(body.end) - body.start + 1);
    found
}

/// Whether the generic open innermost (`open`) stays open past the line break
/// at `at` (a printed `\n` / `\r` when `printed`),  second security
/// review: when its type list goes on, that is the line ends with the `<` that
/// opened it or a `,` of its list (`Option<\n    String,\n`), or the next line
/// starts with its `>` (`\n> = Some(…)`) or a `,` of its list (comma-first:
/// `String\n    , String`,  round 9; in a diff, past the next line's
/// marker). Otherwise a line break closes it, as before: a `<` glued to a word
/// at the end of a line (`a<b`) opens nothing past it.
fn generic_goes_on(
    bytes: &[u8],
    open: &[u8],
    line: LineEnd,
    at: usize,
    printed: bool,
    memo: &mut CutMemo,
) -> bool {
    if open.last() != Some(&b'>') {
        return false;
    }
    if matches!(line.tail[1], b'<' | b',') {
        return true;
    }
    let diff = !printed && matches!(bytes.get(memo.line_start(bytes, at)), Some(b'+' | b'-'));
    //  round 9: a next line that starts with a `,` goes on with the
    // list too (comma-first style: `HashMap<\n    String\n    , String\n>`).
    matches!(
        bytes.get(line_after(bytes, at, diff, printed)),
        Some(b'>' | b',')
    )
}

///  round 9: whether the segment after the `,` at `comma` (at the value
/// expression's own depth) starts a new key, so that the value ends at that
/// `,`: an identifier (after an optional `$`, `@` or Ruby's `:`, before an
/// optional `?` / `!`) or a quoted key (`"…"`, `'…'`, `\"…\"`), then blanks,
/// then a `:` (not `::`) or a `=` (not `==` / `=~`; `=>` is one) — `name =`,
/// `name=`, `name:`, `"name":`, `'name' =>`. After a `lambda` (`lambda_read`)
/// an `ident:` is one of its parameters, not a key. Blanks, line breaks (a
/// printed `\n` / `\r` / `\t`, a diff line's `+` / `-` marker) and line
/// comments between are skipped. Anything else (a value, a closer, a call, a
/// block comment, the end of the text) is no key, so the value goes on past
/// the `,` (fail-closed: `token = x, "…"`).
///
/// It reads the blanks and comments after the `,` and the key's first 64 bytes
/// at most; the next `,` the value reads comes after them, so each byte is
/// looked at by one `,` only and the pass stays linear.
fn key_follows(bytes: &[u8], comma: usize, lambda_read: bool, memo: &mut CutMemo) -> bool {
    let mut at = comma + 1;
    loop {
        match bytes.get(at) {
            Some(b' ' | b'\t') => at += 1,
            Some(b'\n' | b'\r') => {
                at += 1;
                // A diff line's marker (`--` / `++` is something else).
                if matches!(bytes.get(at), Some(b'+' | b'-')) && bytes.get(at + 1) != bytes.get(at)
                {
                    at += 1;
                }
            }
            Some(b'\\') if matches!(bytes.get(at + 1), Some(b'n' | b'r' | b't')) => at += 2,
            Some(_) => match comment_line_opens(bytes, at) {
                Some((kind @ Comment::Line { .. }, length)) => {
                    let end = comment_ends(bytes, at, kind, length, memo);
                    at = end.unwrap_or(bytes.len());
                }
                // A block comment may hide a line break, or not close: no key.
                Some(_) => {
                    expression_work(at - comma);
                    return false;
                }
                None => break,
            },
            None => break,
        }
    }
    expression_work(at - comma);
    key_at(bytes, at, lambda_read)
}

/// Whether a key and its `:` / `=` start at `at` ([`key_follows`]).
fn key_at(bytes: &[u8], at: usize, lambda_read: bool) -> bool {
    const LONGEST: usize = 64;
    let mut index = at;
    let quote: Option<&[u8]> = match bytes.get(index) {
        Some(b'"') => Some(b"\""),
        Some(b'\'') => Some(b"'"),
        Some(b'\\') if bytes.get(index + 1) == Some(&b'"') => Some(b"\\\""),
        _ => None,
    };
    match quote {
        Some(quote) => {
            index += quote.len();
            let start = index;
            while index - start < LONGEST
                && bytes
                    .get(index)
                    .is_some_and(|byte| !matches!(byte, b'"' | b'\'' | b'\\' | b'\n' | b'\r'))
            {
                index += 1;
            }
            if index == start || !bytes[index..].starts_with(quote) {
                expression_work(index - at + 1);
                return false;
            }
            index += quote.len();
        }
        None => {
            if matches!(bytes.get(index), Some(b'$' | b'@' | b':')) {
                index += 1;
            }
            let start = index;
            while index - start <= LONGEST && bytes.get(index).copied().is_some_and(word_byte) {
                index += 1;
            }
            if index == start || index - start > LONGEST {
                expression_work(index - at + 1);
                return false;
            }
            if matches!(bytes.get(index), Some(b'?' | b'!')) && bytes.get(index + 1) == Some(&b':')
            {
                index += 1;
            }
        }
    }
    while matches!(bytes.get(index), Some(b' ' | b'\t')) && index - at <= 2 * LONGEST {
        index += 1;
    }
    expression_work(index - at + 2);
    match (bytes.get(index), bytes.get(index + 1)) {
        (Some(b':'), next) => next != Some(&b':') && !(lambda_read && quote.is_none()),
        (Some(b'='), next) => !matches!(next, Some(b'=' | b'~')),
        _ => false,
    }
}

/// A comment read by [`expression_literals`]  round 4): its bytes are
/// blanks for how the line ends, so `x || // default` still ends with `||`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Comment {
    /// `// …`, `# …` or `-- …`, to the end of the line; `text` once anything
    /// but blanks was read in it (a `//` with none is Perl's defined-or
    /// operator; an empty `#` or `--` carries the line too, fail-closed).
    Line { text: bool },
    /// `/* … */`, across line breaks, to its `*/` (or the end of the text).
    Block,
    /// Lua's `--[[ … ]]` (`--[==[ … ]==]` with `equals` `=`s), across line
    /// breaks, to the long bracket that closes it (or the end of the text).
    LongBracket { equals: usize },
}

impl Comment {
    fn spans_lines(self) -> bool {
        !matches!(self, Self::Line { .. })
    }

    /// The length of what closes this comment at `at`, if it closes there:
    /// `*/` for a block, `]` `=`… `]` for a long bracket.
    fn closes_at(self, bytes: &[u8], at: usize) -> Option<usize> {
        match self {
            Self::Line { .. } => None,
            Self::Block => (bytes[at] == b'*' && bytes.get(at + 1) == Some(&b'/')).then_some(2),
            Self::LongBracket { equals } => {
                if bytes[at] != b']' {
                    return None;
                }
                // Each `=` follows at most one `]` right before it: linear.
                let run = bytes[at + 1..]
                    .iter()
                    .take(equals)
                    .take_while(|byte| **byte == b'=')
                    .count();
                expression_work(run);
                (run == equals && bytes.get(at + 1 + equals) == Some(&b']')).then_some(equals + 2)
            }
        }
    }
}

/// The comment that starts at `at` in the expression that started at `from`,
/// and the length of its opening marker: a `//`, `/*`, `--` (`--[[` / `--[=[`
/// a Lua long comment) or `#` right after the `:` / `=`, a blank, a line break
/// or an operator (`|` `&` `?` `+` `=`), so that a URL (`https://x`), a word
/// (`C#`) or a decrement (`i--`) is none. A `#"`, `##`, `#[` or `#!` (a raw
/// string, an attribute, a shebang) is no comment either, unless the line so
/// far ends with an operator that needs a right-hand side (`after_operator`:
/// after `x || `, nothing but a comment starts with `#`). Glued to a `:` `(`
/// `[` `{` `,` `^`, a `/*` opens one, and a `//` `--` `#` when a blank or the
/// line's end follows it (a `//` after anything but `:` always: `://x` is a
/// URL).
fn comment_opens(
    bytes: &[u8],
    from: usize,
    at: usize,
    after_operator: bool,
) -> Option<(Comment, usize)> {
    let previous = (at > from).then(|| bytes[at - 1]);
    let after = previous.is_none_or(|byte| {
        matches!(
            byte,
            b' ' | b'\t' | b'\n' | b'\r' | b'|' | b'&' | b'?' | b'+' | b'='
        )
    });
    if !after {
        //  second security review: glued to a `:` `(` `[` `{` `,` or
        // `^` (`a :/* c */`, `(// c`), a comment opens too. There a `/*`
        // always does; a `//`, `--` or `#` when a blank or the line's end
        // follows it (not a URL's `://x`, a decrement `(--i`, a CSS
        // `color:#fff`, an attribute `(#[x]` or a raw string `(#"…"#`); a
        // `//` after anything but a `:` whatever follows it.
        let glued =
            previous.is_some_and(|byte| matches!(byte, b':' | b'(' | b'[' | b'{' | b',' | b'^'));
        if !glued {
            return None;
        }
        let spaced = |index: usize| match bytes.get(index) {
            None | Some(b' ' | b'\t' | b'\n' | b'\r') => true,
            Some(b'\\') => matches!(bytes.get(index + 1), Some(b'n' | b'r' | b't')),
            _ => false,
        };
        return match (bytes[at], bytes.get(at + 1)) {
            (b'/', Some(b'*')) => Some((Comment::Block, 2)),
            (b'/', Some(b'/')) if previous != Some(b':') || spaced(at + 2) => {
                Some((Comment::Line { text: false }, 2))
            }
            (b'-', Some(b'-')) => match long_comment(bytes, at) {
                Some(found) => Some(found),
                None => spaced(at + 2).then_some((Comment::Line { text: false }, 2)),
            },
            (b'#', _) if spaced(at + 1) => Some((Comment::Line { text: false }, 1)),
            _ => None,
        };
    }
    match (bytes[at], bytes.get(at + 1)) {
        (b'/', Some(b'/')) => Some((Comment::Line { text: false }, 2)),
        (b'/', Some(b'*')) => Some((Comment::Block, 2)),
        (b'-', Some(b'-')) => long_comment(bytes, at).or(Some((Comment::Line { text: false }, 2))),
        (b'#', Some(b'"' | b'#' | b'[' | b'!')) if !after_operator => None,
        (b'#', _) => Some((Comment::Line { text: false }, 1)),
        _ => None,
    }
}

/// Lua's long comment `--[[` / `--[=[` (`equals` `=`s) at `at`, and the length
/// of its marker.
fn long_comment(bytes: &[u8], at: usize) -> Option<(Comment, usize)> {
    if bytes.get(at + 2) != Some(&b'[') {
        return None;
    }
    let equals = bytes[at + 3..]
        .iter()
        .take_while(|byte| **byte == b'=')
        .count();
    expression_work(equals);
    (bytes.get(at + 3 + equals) == Some(&b'['))
        .then_some((Comment::LongBracket { equals }, equals + 4))
}

/// How the line a value expression has read so far ends, outside comments
/// ([`Comment`]): its last two non-blank bytes (`[before, last]`, `0` for none
/// read), whether blanks came right before each (`$salt .`, `"sk_" ..`), and
/// whether its last word is the operator `or` / `and` (ASCII case ignored).
/// Kept up to date byte by byte ([`LineEnd::read`]), never read backwards.
#[derive(Clone, Copy, Default, Debug)]
struct LineEnd {
    tail: [u8; 2],
    spaced: [bool; 2],
    /// The last run of word bytes, while it is the last non-blank thing read.
    word: Option<(usize, usize)>,
    word_operator: bool,
}

impl LineEnd {
    /// Reads the non-blank byte at `at`, after a blank when `spaced`.
    fn read(&mut self, bytes: &[u8], at: usize, spaced: bool) {
        let byte = bytes[at];
        self.tail = [self.tail[1], byte];
        self.spaced = [self.spaced[1], spaced];
        self.word = word_byte(byte).then(|| match self.word {
            Some((start, end)) if end == at => (start, at + 1),
            _ => (at, at + 1),
        });
        self.word_operator = self.word.is_some_and(|(start, end)| {
            let word = &bytes[start..end];
            word.eq_ignore_ascii_case(b"or") || word.eq_ignore_ascii_case(b"and")
        });
    }

    /// Whether the line ends with an operator that needs a right-hand side:
    /// `||` `&&` `?` (so `??`) `:` (so `::`) `+` `=` (so `==`) `^` (cmd's
    /// line continuation), Perl's `//` (`$ENV{X}//`), a `.` after a blank
    /// (`$salt .`: no sentence ends that way), a `..` after a blank (Lua's
    /// `"sk_" ..`), or the word `or` / `and`.
    fn operator(self) -> bool {
        self.word_operator
            || match self.tail {
                [_, b'?' | b':' | b'+' | b'=' | b'^'] => true,
                [before, last @ (b'|' | b'&' | b'/')] => before == last,
                [_, b'.'] if self.spaced[1] => true,
                [b'.', b'.'] => self.spaced[0],
                _ => false,
            }
    }
}

/// What the line a value expression has read so far lets the next line be,
/// from how that line ends ([`Carry::after`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Carry {
    /// Anything: nothing but blanks was read since the `:` / `=` (the value is
    /// on the next line: `const token =\n  process.env.T ?? "…"`), or the line
    /// ends with an operator that needs a right-hand side (`x ||\n  "…"`).
    Any,
    /// A chained call only: the line ends with a `.` (Go's `f(…).\n\tOr("…")`),
    /// which in prose ends a sentence (`abc.\nAnd then …`).
    Call,
    /// A line that starts with a continuation operator only ([`continued_at`]).
    Leading,
}

impl Carry {
    /// How a line that ends as `line` does carries on: nothing read, a
    /// trailing operator ([`LineEnd::operator`]: `||`, `??`, `+`, `or`, ` ..`,
    /// `^`…), a `(` or a `,` (one at the value's depth is read only when no
    /// new key follows it: [`key_follows`]) carry anything; a trailing `.` (not `..`) right after a
    /// word or a closer carries a chained call; anything else a leading
    /// operator. A trailing comment is not part of `line` ([`Comment`]).
    fn after(line: LineEnd) -> Self {
        match line.tail {
            // A `,` at the value's depth that no new key follows
            // round 9: `token = x,\n  "…"`).
            [_, 0 | b'(' | b','] => Self::Any,
            _ if line.operator() => Self::Any,
            [before, b'.'] if before != b'.' => Self::Call,
            _ => Self::Leading,
        }
    }
}

/// Where a value expression goes on past the line break at `at` (a real one, or
/// a printed `\n` / `\r` when `printed`), given how its line ends (`carry`):
/// the start of the next non-blank line when that line may continue it, `None`
/// when it may not, so the expression ends at the break.
///
/// With [`Carry::Any`] any next line continues it; with [`Carry::Call`] a line
/// that starts with an identifier right before `(` (a chained call: `Or("…")`,
/// not `And then …`); with [`Carry::Leading`] a line that starts with an
/// operator a formatter puts at the start of a continued line (rustfmt's
/// `.unwrap_or(…)` chains, a leading `|| "…"`, Lua's and Perl's leading
/// `or "…"`): `.` and Lua's `..` (not `...`), `?.`, `??`, the `?` and `:` of a
/// ternary (not `::`), `||`, `&&`, `+`, a `,` (comma-first style,
/// round 9; a new key after it still ends the value: [`key_follows`]),
/// Perl's `//` (a comment line read as
/// one masks its literals, fail-closed), and the word `or` / `and`
/// ([`leading_word_operator`]). Otherwise a word, a closer or a `{:#?}` field
/// ends the expression there, as does plain prose. How the line ends is judged
/// on its code, a trailing comment left out ([`Comment`]).
/// In a unified diff (the line of the break starts with `+` or `-`) the next
/// line's own `+` / `-` / ` ` marker is skipped first, and only that line is
/// looked at. Where that line starts is tracked forward
/// ([`CutMemo::line_start`], past a `\n` or a `\r`), never searched backwards.
///
/// With [`Carry::Leading`], a line that holds only comments (`--`, `#`, `//`,
/// `/* … */` or Lua's `--[[ … ]]`, either running across lines) is skipped like
/// a blank one when looking for that operator  round 7: `x\n  -- c\n
/// or "…"`), [`comment_run`]; the expression then goes on with that comment
/// ([`Next::Comment`]), so its literals are read too.
fn continued_at(
    text: &str,
    at: usize,
    printed: bool,
    carry: Carry,
    memo: &mut CutMemo,
) -> Option<Next> {
    let bytes = text.as_bytes();
    // Tracked forward ([`CutMemo::line_start`]), `\r` a line break too.
    let line_start = (!printed).then(|| memo.line_start(bytes, at));
    let diff = line_start.is_some_and(|start| matches!(bytes.get(start), Some(b'+' | b'-')));
    let index = line_after(bytes, at, diff, printed);
    let first = *bytes.get(index)?;
    let continues = match carry {
        Carry::Any => true,
        Carry::Call => {
            let name = bytes[index..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                .count();
            expression_work(name + 1);
            name > 0 && !first.is_ascii_digit() && bytes.get(index + name) == Some(&b'(')
        }
        Carry::Leading => {
            if !leading_operator(bytes, index) {
                return comment_run(bytes, at, index, diff, printed, memo);
            }
            true
        }
    };
    continues.then_some(Next::Code(index))
}

/// What a value expression goes on with past a line break ([`continued_at`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Next {
    /// The code at this index.
    Code(usize),
    /// A comment-only line before a line that starts with a continuation
    /// operator: the comment of kind `kind` whose `length`-byte marker starts
    /// at `at`.
    Comment {
        at: usize,
        kind: Comment,
        length: usize,
    },
}

/// The first byte after the line break at `at` and the blanks after it: in a
/// `diff`, one line break, the next line's `+` / `-` / ` ` marker, then its
/// indentation; otherwise every blank and line break (a printed `\n` / `\r` /
/// `\t` too when `printed`).
fn line_after(bytes: &[u8], at: usize, diff: bool, printed: bool) -> usize {
    let mut index = at;
    let blank = |index: usize, newlines: bool| match bytes.get(index) {
        Some(b' ' | b'\t') => Some(1),
        Some(b'\r' | b'\n') if newlines => Some(1),
        Some(b'\\') if printed && matches!(bytes.get(index + 1), Some(b'n' | b'r' | b't')) => {
            Some(2)
        }
        _ => None,
    };
    if diff {
        if bytes.get(index) == Some(&b'\r') {
            index += 1;
        }
        if bytes.get(index) == Some(&b'\n') {
            index += 1;
        }
        if matches!(bytes.get(index), Some(b'+' | b'-' | b' ')) {
            index += 1;
        }
        while let Some(width) = blank(index, false) {
            index += width;
        }
    } else {
        while let Some(width) = blank(index, true) {
            index += width;
        }
    }
    expression_work(index - at);
    index
}

/// Whether the line whose first non-blank byte is at `index` starts with an
/// operator a formatter puts at the start of a continued line
/// ([`continued_at`], [`Carry::Leading`]).
fn leading_operator(bytes: &[u8], index: usize) -> bool {
    let Some(&first) = bytes.get(index) else {
        return false;
    };
    let next = bytes.get(index + 1).copied();
    match first {
        // `.` and Lua's `..`, not a `...` (a spread, or an ellipsis).
        b'.' => next != Some(b'.') || bytes.get(index + 2) != Some(&b'.'),
        // A leading `,` (comma-first style,  round 9): a new key after
        // it still ends the value there ([`key_follows`]).
        b'?' | b'+' | b',' => true,
        b':' => next != Some(b':'),
        b'|' => next == Some(b'|'),
        b'&' => next == Some(b'&'),
        // Perl's defined-or (a comment line read as one fails closed).
        b'/' => next == Some(b'/'),
        // `or` / `and` as a whole word (Lua, Perl, Ruby, SQL).
        b'o' | b'O' | b'a' | b'A' => leading_word_operator(bytes, index),
        _ => false,
    }
}

/// The comment that starts a comment-only line at `at` and the length of its
/// marker: `/*`, `//`, `--` (`--[[` / `--[=[` a Lua long comment) or any `#`.
fn comment_line_opens(bytes: &[u8], at: usize) -> Option<(Comment, usize)> {
    match (bytes.get(at)?, bytes.get(at + 1)) {
        (b'/', Some(b'*')) => Some((Comment::Block, 2)),
        (b'/', Some(b'/')) => Some((Comment::Line { text: true }, 2)),
        (b'-', Some(b'-')) => long_comment(bytes, at).or(Some((Comment::Line { text: true }, 2))),
        (b'#', _) => Some((Comment::Line { text: true }, 1)),
        _ => None,
    }
}

/// Where the comment of kind `kind` whose `length`-byte marker starts at `at`
/// ends: the line break that ends a line comment (or the end of the text), or
/// right past the `*/` / long bracket that closes a block; `None` for a block
/// not closed.
fn comment_ends(
    bytes: &[u8],
    at: usize,
    kind: Comment,
    length: usize,
    memo: &mut CutMemo,
) -> Option<usize> {
    match kind {
        Comment::Line { .. } => Some(memo.line_break_after(bytes, at + length)),
        Comment::Block => memo
            .find_after(bytes, b"*/", at + length)
            .map(|end| end + 2),
        Comment::LongBracket { equals } => {
            let mut close = vec![b']'];
            close.extend(std::iter::repeat_n(b'=', equals));
            close.push(b']');
            memo.find_after(bytes, &close, at + length)
                .map(|end| end + close.len())
        }
    }
}

///  round 7: from the line break at `at`, whose next line starts at
/// `index` with neither a continuation operator nor code, the lines that hold
/// only comments ([`comment_line_opens`]; several on a line, a block across
/// lines) are crossed like blank ones. When the first line after them starts
/// with a continuation operator ([`leading_operator`]), the expression goes on
/// with the first of those comments ([`Next::Comment`]), else it ends at `at`.
///
/// What is found after each line break crossed is remembered ([`CutMemo`]):
/// [`expression_literals`] reads those comments and asks again at each of their
/// line breaks, and an expression of a name inside a comment of the run asks
/// from a break of the run, so each is answered at once and the pass stays
/// linear.
fn comment_run(
    bytes: &[u8],
    at: usize,
    index: usize,
    diff: bool,
    printed: bool,
    memo: &mut CutMemo,
) -> Option<Next> {
    if let Some(known) = memo.2.get(&at) {
        return *known;
    }
    comment_line_opens(bytes, index)?;
    // Each line break crossed, with what starts the line after it.
    let mut crossed: Vec<(usize, Next)> = Vec::new();
    let (mut line_break, mut start) = (at, index);
    let reaches = 'lines: loop {
        if line_break != at {
            if let Some(known) = memo.2.get(&line_break) {
                break known.is_some();
            }
        }
        if leading_operator(bytes, start) {
            crossed.push((line_break, Next::Code(start)));
            break true;
        }
        let Some((kind, length)) = comment_line_opens(bytes, start) else {
            break false;
        };
        crossed.push((
            line_break,
            Next::Comment {
                at: start,
                kind,
                length,
            },
        ));
        // The rest of the line: comments and blanks, then its break, or a
        // continuation operator (`/* c */ || "…"`).
        let (mut comment_at, mut comment) = (start, (kind, length));
        line_break = loop {
            let Some(mut end) = comment_ends(bytes, comment_at, comment.0, comment.1, memo) else {
                break 'lines false;
            };
            let from = end;
            while matches!(bytes.get(end), Some(b' ' | b'\t'))
                || (bytes.get(end) == Some(&b'\\') && bytes.get(end + 1) == Some(&b't'))
            {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            expression_work(end - from + 1);
            match bytes.get(end) {
                None => break 'lines false,
                Some(b'\n' | b'\r') => break end,
                Some(b'\\') if matches!(bytes.get(end + 1), Some(b'n' | b'r')) => break end,
                Some(_) if leading_operator(bytes, end) => break 'lines true,
                Some(_) => match comment_line_opens(bytes, end) {
                    Some(next) => (comment_at, comment) = (end, next),
                    None => break 'lines false,
                },
            }
        };
        let printed_break = printed || bytes[line_break] == b'\\';
        start = line_after(bytes, line_break, diff, printed_break);
    };
    let answer = crossed
        .first()
        .and_then(|(_, next)| reaches.then_some(*next));
    for (line_break, next) in crossed {
        memo.2.insert(line_break, reaches.then_some(next));
    }
    answer
}

/// Whether the line that starts at `index` starts with the word operator `or`
/// / `and`  round 6: `local t = os.getenv("T")\n  or "…"`), a whole
/// word ([`word_byte`]: not `order`, `android`, `or_else`). In lower or upper
/// case it always is one (`or`, `OR`); a capitalised `Or` / `And` starts a
/// sentence in prose (`And then she said "hello"`), so it is one only when no
/// letter follows it, within a few blanks (`Or "…"`, `And(…)`, `Or $x`, or the
/// end of the line; past the look, fail-closed). Reads at most 16 bytes.
fn leading_word_operator(bytes: &[u8], index: usize) -> bool {
    let length = bytes[index..]
        .iter()
        .take(4)
        .take_while(|byte| word_byte(**byte))
        .count();
    let word = &bytes[index..index + length];
    if !(word.eq_ignore_ascii_case(b"or") || word.eq_ignore_ascii_case(b"and")) {
        expression_work(length + 1);
        return false;
    }
    if word.iter().all(u8::is_ascii_lowercase) || word.iter().all(u8::is_ascii_uppercase) {
        expression_work(length + 1);
        return true;
    }
    let after = bytes[index + length..]
        .iter()
        .take(12)
        .find(|byte| !matches!(byte, b' ' | b'\t'));
    expression_work(16);
    !after.is_some_and(u8::is_ascii_alphabetic)
}

/// What a quote met by [`expression_literals`] is.
enum Quote {
    /// A literal: its body, and where reading resumes past its closing quote.
    Literal {
        body: std::ops::Range<usize>,
        next: usize,
    },
    /// A literal not closed, or an escaped one cut by a bare `"`: its body runs
    /// to where the expression ends.
    Cut(std::ops::Range<usize>),
    /// An apostrophe or a lifetime: reading resumes there.
    Skip(usize),
    /// The quote of the string around the expression: it ends there.
    Ends,
}

/// Reads the quote at `at` (`"`, `'`, a backtick, or the `\` of `\"`) of the
/// expression that started at `from`; `open` are its open brackets.
fn read_literal(text: &str, from: usize, at: usize, open: &[u8], memo: &mut CutMemo) -> Quote {
    let bytes = text.as_bytes();
    let escaped = bytes[at] == b'\\';
    let quote = if escaped { b'"' } else { bytes[at] };
    // The word right before `end` (a run of [`word_byte`], so it starts on a
    // character boundary), and whether it is a literal prefix of this quote.
    let word_before = |end: usize| {
        let mut length = bytes[from..end]
            .iter()
            .rev()
            .take_while(|byte| word_byte(**byte))
            .count();
        // A printed `\n` / `\r` / `\t` before it is whitespace, not a word
        // (`Some(\n\"…\"`): an odd run of backslashes escapes its letter.
        let backslashes = bytes[from..end - length]
            .iter()
            .rev()
            .take_while(|byte| **byte == b'\\')
            .count();
        expression_work(length + backslashes + 1);
        if backslashes % 2 == 1 && length > 0 && matches!(bytes[end - length], b'n' | b'r' | b't') {
            length -= 1;
        }
        let word = &text[end - length..end];
        (length, literal_prefix(word, quote))
    };
    // `r#"…"#`: hashes before the quote, after a prefix with an `r` or after
    // no word at all (Swift's `#"…"#`,  round 5: it closes only at
    // `"#`, else runs to the end).
    let hashes = if quote == b'"' {
        bytes[from..at]
            .iter()
            .rev()
            .take_while(|byte| **byte == b'#')
            .count()
    } else {
        0
    };
    let (raw_word, raw_prefix) = word_before(at - hashes);
    let raw = hashes > 0
        && (raw_word == 0
            || raw_prefix
                && text[at - hashes - raw_word..at - hashes]
                    .to_ascii_lowercase()
                    .contains('r'));
    let (hashes, (word, is_prefix)) = if raw {
        (hashes, (raw_word, raw_prefix))
    } else {
        (0, word_before(at))
    };
    let before = (at > from).then(|| bytes[at - 1]);
    // Right after an escaped backslash (`abc\\\"`), the quote ends a value too:
    // the reader takes `\x` in pairs, so a `\` before it is one of a pair.
    let closes = text[from..at].ends_with("***REDACTED***")
        || (!raw && word > 0 && !is_prefix)
        || (word == 0 && hashes == 0 && matches!(before, Some(b')' | b']' | b'}' | b'\\')));
    let closer = if quote == b'\'' && !escaped {
        Quote::Skip(at + 1)
    } else {
        Quote::Ends
    };
    if closes {
        return closer;
    }
    // A quote right after `.` `!` `?`: read below, once the literal is known.
    let sentence_end = word == 0 && hashes == 0 && matches!(before, Some(b'.' | b'!' | b'?'));
    if quote == b'\'' && !escaped && word == 0 {
        // A lifetime: `&'a`, `<'a>`, `, 'a` in a generic, a word not closed by
        // a `'` right after it (`'a'` is a char literal).
        // A generic's list may run across lines (`Foo<\n    'a,\n>`).
        let in_generic = open.last() == Some(&b'>')
            && text[from..at]
                .trim_end_matches([' ', '\t', '\n', '\r'])
                .ends_with([',', '<']);
        if matches!(before, Some(b'&' | b'<')) || in_generic {
            let name = bytes[at + 1..]
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                .count();
            let starts = bytes
                .get(at + 1)
                .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_');
            if starts && bytes.get(at + 1 + name) != Some(&b'\'') {
                return Quote::Skip(at + 1 + name);
            }
        }
    }
    let start = at + if escaped { 2 } else { 1 };
    let close = if raw {
        format!(
            "{}{}",
            if escaped { "\\\"" } else { "\"" },
            "#".repeat(hashes)
        )
    } else if escaped {
        "\\\"".to_string()
    } else {
        char::from(quote).to_string()
    };
    if sentence_end {
        //  review: after `.` `!` `?` the quote may close the sentence
        // the expression is written in (`… and the key Y.", "b": "c"`) or open
        // the value (`$salt."…";`, `ok?"…":"x"`, `env.TOKEN??"…"`, `!!"…"`).
        // It closes when the literal it would open starts with a blank or a
        // punctuation that follows a closing quote, or when the quote that
        // would close that literal is right before a word (it really is the
        // next opener: `Y.", "b`); otherwise it opens the value.
        //
        //  second security review: in an operator context the first
        // test is left out, as no sentence ends there. A `.` is an operator
        // after anything but a word (a blank, a closer, a quote: `f()."…"`,
        // `"a".."…"`; not an ellipsis `..."`) or after a word that is a
        // variable or a member (`$prefix.":"`, `$this->p.`, `self::P.`); a `?`
        // after a `?` (`??":…"`), after anything but a word or a blank, or
        // when the literal is followed by a ternary's `:` (`empty?" ":"…"`);
        // a `!` after anything but a word or a blank (`!!" …"`).
        let punct = bytes[at - 1];
        let previous = (at - 1 > from).then(|| bytes[at - 2]);
        let operator = match (punct, previous) {
            (_, None) => true,
            (b'.', Some(b'.')) => at - 2 == from || bytes[at - 3] != b'.',
            (b'.', Some(byte)) if word_byte(byte) => variable_before(bytes, from, at - 1),
            (b'.', Some(_)) => true,
            (b'?', Some(b'?')) => true,
            (_, Some(byte)) => !(word_byte(byte) || matches!(byte, b' ' | b'\t' | b'\n' | b'\r')),
        };
        let first = bytes.get(start).copied();
        let printed_blank =
            first == Some(b'\\') && matches!(bytes.get(start + 1), Some(b'n' | b'r' | b't'));
        let blank = match first {
            None => true,
            Some(byte) => {
                byte.is_ascii_whitespace()
                    || matches!(byte, b',' | b';' | b':' | b')' | b']' | b'}')
            }
        };
        let sentence = !operator && (blank || printed_blank);
        if sentence && punct != b'?' {
            return closer;
        }
        return match scan_body(text, start, quote, escaped, raw, &close, memo) {
            Quote::Literal { next, .. } if bytes.get(next).copied().is_some_and(word_byte) => {
                closer
            }
            Quote::Literal { next, .. } if sentence && !ternary_colon(bytes, next) => closer,
            Quote::Cut(_) if sentence => closer,
            found => found,
        };
    }
    scan_body(text, start, quote, escaped, raw, &close, memo)
}

/// Whether the word that ends right before `dot` (in the expression that
/// started at `from`) is a variable or a member: right after a `$` (PHP, Perl:
/// `$prefix.`), a `->` (`$this->prefix.`) or a `::` (`self::PREFIX.`).
fn variable_before(bytes: &[u8], from: usize, dot: usize) -> bool {
    let length = bytes[from..dot]
        .iter()
        .rev()
        .take_while(|byte| word_byte(**byte))
        .count();
    expression_work(length + 1);
    let head = &bytes[from..dot - length];
    head.ends_with(b"$") || head.ends_with(b"->") || head.ends_with(b"::")
}

/// Whether a ternary's `:` follows the literal that closed right before
/// `next`, past blanks (`empty?" ":"…"`); a `::` is a path.
fn ternary_colon(bytes: &[u8], next: usize) -> bool {
    let blanks = bytes[next.min(bytes.len())..]
        .iter()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    expression_work(blanks + 1);
    bytes.get(next + blanks) == Some(&b':') && bytes.get(next + blanks + 1) != Some(&b':')
}

/// Where a scan by [`scan_body`] ran to the end of the text without meeting
/// the quote that closes its literal, by closing sequence (`"`, `'`, a
/// backtick, `\"`, or the `"#…` of a raw literal): the lowest body start each
/// was scanned from.
///
/// A scan of the same sequence from any later body start runs to the end too,
/// so it is answered at once: an input full of unclosed raw literals
/// (`token = r#"a token = r#"a …`, each name read again from inside the one
/// before it) stays linear. For a raw literal `find` is exact. For a quote the
/// scan takes `\x` in pairs, and a later body starts right after an opening
/// quote of the same sequence: the earlier scan met that quote escaped (or it
/// would have closed there), so it resumed exactly at that body start.
///
/// It also remembers the last line break found by [`CutMemo::line_break_after`],
/// what [`comment_run`] found after each line break it crossed, the last
/// match of each closing sequence [`CutMemo::find_after`] looked for, and the
/// last line start [`CutMemo::line_start`] found.
#[derive(Default)]
struct CutMemo(
    Vec<(String, usize)>,
    Option<(usize, usize)>,
    std::collections::HashMap<usize, Option<Next>>,
    Vec<(Vec<u8>, usize, Option<usize>)>,
    Option<(usize, usize)>,
);

impl CutMemo {
    /// Where the line that holds `at` starts: right past the last `\n` or `\r`
    /// before it, or 0  second security review: a `\r`-only text has
    /// no `\n` to stop a search backwards). The last answer is remembered with
    /// the position it was asked at, so a later query scans forward from there
    /// only, and one between that line start and that position is answered at
    /// once: the pass asks at increasing positions, so it stays linear.
    fn line_start(&mut self, bytes: &[u8], at: usize) -> usize {
        let (scan_from, mut start) = match self.4 {
            Some((asked, start)) if at >= asked => (asked, start),
            Some((_, start)) if at >= start => return start,
            _ => {
                // Before anything asked: back to the previous line break.
                let back = bytes[..at]
                    .iter()
                    .rposition(|byte| matches!(byte, b'\n' | b'\r'))
                    .map_or(0, |index| index + 1);
                expression_work(at - back + 1);
                self.4 = Some((at, back));
                return back;
            }
        };
        for (offset, byte) in bytes[scan_from..at].iter().enumerate() {
            if matches!(byte, b'\n' | b'\r') {
                start = scan_from + offset + 1;
            }
        }
        expression_work(at - scan_from + 1);
        self.4 = Some((at, start));
        start
    }

    /// Where `close` first occurs at or after `at`, if it does. The last
    /// answer for each `close` is remembered with the position its search
    /// started from, so a query inside that range is answered at once and a
    /// query before it searches only up to it (as [`CutMemo::line_break_after`]):
    /// an input full of block comments that each look for the same `*/` stays
    /// linear.
    fn find_after(&mut self, bytes: &[u8], close: &[u8], at: usize) -> Option<usize> {
        let known = self.3.iter().position(|(sequence, ..)| sequence == close);
        let cached = known.map(|index| (self.3[index].1, self.3[index].2));
        if let Some((start, found)) = cached {
            if at >= start && found.is_none_or(|found| at <= found) {
                return found;
            }
        }
        let limit = cached.filter(|(start, _)| at < *start);
        let mut index = at;
        let found = loop {
            if let Some((start, found)) = limit {
                if index >= start {
                    break found;
                }
            }
            if index + close.len() > bytes.len() {
                break None;
            }
            if bytes[index..].starts_with(close) {
                break Some(index);
            }
            index += 1;
        };
        expression_work(index.saturating_sub(at) + close.len());
        let entry = (close.to_vec(), at, found);
        match known {
            Some(index) => self.3[index] = entry,
            None => self.3.push(entry),
        }
        found
    }

    fn runs_to_end(&self, close: &str, start: usize) -> bool {
        self.0
            .iter()
            .any(|(known, from)| known == close && *from <= start)
    }

    fn record(&mut self, close: &str, start: usize) {
        match self.0.iter_mut().find(|(known, _)| known == close) {
            Some((_, from)) => *from = (*from).min(start),
            None => self.0.push((close.to_string(), start)),
        }
    }

    /// The first line break at or after `at` (`\n`, `\r`, or a printed `\n` /
    /// `\r`), or the end of the text. The last answer is remembered as the
    /// range it holds for (no break between where its scan started and the
    /// break found), so a query inside that range is answered at once and a
    /// query before it scans only up to it: an input full of comment lines
    /// that each ask from inside the same long line stays linear.
    fn line_break_after(&mut self, bytes: &[u8], at: usize) -> usize {
        if let Some((start, found)) = self.1 {
            if (start..=found).contains(&at) {
                return found;
            }
        }
        let known = self.1.filter(|(start, _)| at < *start);
        let mut index = at;
        let found = loop {
            if let Some((start, found)) = known {
                if index >= start {
                    break found;
                }
            }
            match bytes.get(index) {
                None => break bytes.len(),
                Some(b'\n' | b'\r') => break index,
                Some(b'\\') if matches!(bytes.get(index + 1), Some(b'n' | b'r')) => break index,
                Some(_) => index += 1,
            }
        };
        expression_work(index.min(bytes.len()) - at.min(bytes.len()) + 1);
        self.1 = Some((at, found));
        found
    }
}

/// Counts the bytes the value-expression pass reads, so that a test can prove
/// it stays linear on an adversarial input. Nothing outside tests.
#[inline]
fn expression_work(bytes: usize) {
    #[cfg(test)]
    EXPRESSION_WORK.with(|work| work.set(work.get().saturating_add(bytes)));
    #[cfg(not(test))]
    let _ = bytes;
}

#[cfg(test)]
thread_local! {
    static EXPRESSION_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reads the body of a literal that starts at `start` up to `close`, its
/// closing sequence (the `"#…` of a `raw` literal, else `quote`, escaped once
/// more in an `escaped` literal): a [`Quote::Literal`], or a [`Quote::Cut`] when the text
/// ends first or, in an escaped literal, a bare `"` ends the string around it.
fn scan_body(
    text: &str,
    start: usize,
    quote: u8,
    escaped: bool,
    raw: bool,
    close: &str,
    memo: &mut CutMemo,
) -> Quote {
    let bytes = text.as_bytes();
    if memo.runs_to_end(close, start) {
        return Quote::Cut(start..text.len());
    }
    if raw {
        return match text[start..].find(close) {
            Some(length) => {
                expression_work(length);
                Quote::Literal {
                    body: start..start + length,
                    next: start + length + close.len(),
                }
            }
            None => {
                expression_work(text.len() - start);
                memo.record(close, start);
                Quote::Cut(start..text.len())
            }
        };
    }
    let mut index = start;
    let found = loop {
        if index >= bytes.len() {
            break None;
        }
        match bytes[index] {
            b'\\' if escaped => match bytes.get(index + 1) {
                Some(b'"') => {
                    break Some(Quote::Literal {
                        body: start..index,
                        next: index + 2,
                    });
                }
                // `\\`: a backslash of the value, with the character it
                // escapes there, itself written plain or escaped.
                Some(b'\\') => {
                    index += 2;
                    match bytes.get(index) {
                        Some(b'\\') => index += 2,
                        Some(b'"') | None => {}
                        Some(_) => index += 1,
                    }
                }
                _ => index += 2,
            },
            b'\\' => index += 2,
            b'"' if escaped => break Some(Quote::Cut(start..index)),
            byte if byte == quote && !escaped => {
                break Some(Quote::Literal {
                    body: start..index,
                    next: index + 1,
                });
            }
            _ => index += 1,
        }
    };
    expression_work(index.min(bytes.len()) - start);
    found.unwrap_or_else(|| {
        memo.record(close, start);
        Quote::Cut(start..text.len())
    })
}

/// Masks every quoted literal in the value expression of each secret-ish name
/// ([`expression_literals`]) for which `masks(name, body)` holds, keeping its
/// quotes and prefix. A body already masked is left as is. Returns the text and
/// the number of literals masked.
///
/// An expression holds the expression of any name inside it (it ends at the
/// same terminator or later), so it is read once, and a literal is masked when
/// `masks` holds for its own name or a name written between them
/// (`pin: Some(\n token = b"…"`). A literal left unmasked that runs to the end
/// of the text does not hide what follows it: reading resumes inside it, and a
/// later literal running to the end there is judged on its text up to the next
/// name (each byte judged once, so the pass stays linear on any input).
///
/// A unified diff holds two versions of its lines ([`diff_versions`]); the
/// literals masked are those of the text as it is and of each version, so a
/// value continued by a changed line (` token = a ||\n-  "x";\n+  "…";`) is
/// read in the version where it goes on.
fn mask_value_expressions(text: &str, masks: &dyn Fn(&str, &str) -> bool) -> (String, usize) {
    // A version only blanks bytes: it has no `:` / `=` the text lacks.
    if !text.contains([':', '=']) {
        return (text.to_string(), 0);
    }
    let versions = diff_versions(text);
    let gated = value_expression_gate(text)
        || versions
            .iter()
            .flatten()
            .any(|version| value_expression_gate(version));
    if !gated {
        return (text.to_string(), 0);
    }
    mask_value_expressions_in(text, versions.as_ref(), masks)
}

/// [`mask_value_expressions`] without its gate.
fn mask_value_expressions_ungated(
    text: &str,
    masks: &dyn Fn(&str, &str) -> bool,
) -> (String, usize) {
    mask_value_expressions_in(text, diff_versions(text).as_ref(), masks)
}

/// The old and the new version of a unified diff  round 5), each as
/// long as `text`, byte for byte, so a range in either is a range in `text`:
/// in the old one every line that starts with `+` is blanked and the `-`
/// marker of every other line is a blank, in the new one the other way round.
/// The carry that enters a `-` run thus enters the `+` run after it, and a
/// context line after both continues from either. `None` when no line starts
/// with `+` or `-`. A line blanked whole keeps the text valid UTF-8.
fn diff_versions(text: &str) -> Option<[String; 2]> {
    let bytes = text.as_bytes();
    let marked = bytes
        .first()
        .is_some_and(|byte| matches!(byte, b'+' | b'-'))
        || text.contains("\n+")
        || text.contains("\n-");
    if !marked {
        return None;
    }
    let (mut old, mut new) = (bytes.to_vec(), bytes.to_vec());
    let mut start = 0;
    while start < bytes.len() {
        let end = text[start..]
            .find('\n')
            .map_or(bytes.len(), |index| start + index);
        let (removed, kept) = match bytes[start] {
            b'+' => (&mut old, &mut new),
            b'-' => (&mut new, &mut old),
            _ => {
                start = end + 1;
                continue;
            }
        };
        removed[start..end].fill(b' ');
        kept[start] = b' ';
        start = end + 1;
    }
    expression_work(2 * bytes.len());
    Some([String::from_utf8(old).ok()?, String::from_utf8(new).ok()?])
}

/// Masks the literals [`value_expression_bodies`] finds in `text` and in each
/// of its diff `versions` (same offsets), overlapping ranges merged.
fn mask_value_expressions_in(
    text: &str,
    versions: Option<&[String; 2]>,
    masks: &dyn Fn(&str, &str) -> bool,
) -> (String, usize) {
    let mut bodies = value_expression_bodies(text, masks);
    for version in versions.into_iter().flatten() {
        bodies.extend(value_expression_bodies(version, masks));
    }
    // Overlapping bodies (a comment's literal its line does not close, the
    // same literal read in two versions) are masked as one.
    bodies.sort_by_key(|body| (body.start, body.end));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(bodies.len());
    for body in bodies {
        match merged.last_mut() {
            Some(last) if body.start < last.end => last.end = last.end.max(body.end),
            _ => merged.push(body),
        }
    }
    let bodies = merged;
    if bodies.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for body in &bodies {
        out.push_str(&text[copied..body.start]);
        out.push_str(VALUE_MASK);
        copied = body.end;
    }
    out.push_str(&text[copied..]);
    (out, bodies.len())
}

/// What [`mask_value_expressions`] writes in place of a literal's body.
const VALUE_MASK: &str = "***REDACTED***";

/// The bodies, in order, of the literals [`mask_value_expressions`] masks in
/// `text` (see there).
fn value_expression_bodies(
    text: &str,
    masks: &dyn Fn(&str, &str) -> bool,
) -> Vec<std::ops::Range<usize>> {
    const MASK: &str = VALUE_MASK;
    // Every name and where its `:` / `=` ends, in order.
    let names: Vec<(usize, usize, &str)> = VALUE_EXPRESSION_NAME
        .captures_iter(text)
        .filter_map(|captures| {
            let matched = captures.get(0)?;
            let name = captures.get(1)?;
            Some((matched.start(), matched.end(), name.as_str()))
        })
        .collect();
    let mut bodies = Vec::new();
    let mut from = 0;
    let mut index = 0;
    let mut memo = CutMemo::default();
    // Whether a literal running to the end of the text was already judged and
    // left: every later one is a suffix of it, inside the text read again.
    let mut tail_judged = false;
    while index < names.len() {
        let (start, separator_end, _) = names[index];
        if start < from {
            index += 1;
            continue;
        }
        let (literals, end) = expression_literals(text, separator_end, &mut memo);
        let mut resume = end.max(separator_end);
        // The names of the expression read so far (this one, then those inside
        // it), each once.
        let mut inside: Vec<String> = Vec::new();
        let mut next = index;
        for body in literals {
            while next < names.len() && names[next].1 <= body.start {
                let name = names[next].2.to_ascii_lowercase();
                if !inside.contains(&name) {
                    inside.push(name);
                }
                next += 1;
            }
            let value = &text[body.clone()];
            if value.is_empty() || value == MASK {
                continue;
            }
            let runs_to_end = body.end == text.len();
            // A literal running to the end inside the tail of one already left
            // is judged up to the next name, whose own expression reads the
            // rest: judging every suffix whole would be quadratic.
            let judged = if runs_to_end && tail_judged {
                let after = names.partition_point(|name| name.0 <= body.start);
                let until = names.get(after).map_or(body.end, |name| name.0);
                &text[body.start..until]
            } else {
                value
            };
            expression_work(judged.len().saturating_mul(inside.len()));
            if !inside.iter().any(|name| masks(name, judged)) {
                if runs_to_end {
                    resume = body.start;
                    tail_judged = true;
                }
                continue;
            }
            bodies.push(body);
        }
        from = resume;
        index += 1;
    }
    bodies
}

/// Lowercase spellings of every name in [`ASSIGNMENT_NAMES`], with `[_-]?`
/// expanded to its three readings (`api[_-]?key` → `apikey`, `api_key`,
/// `api-key`). `None` when the list uses any syntax this expansion does not
/// know: [`assignment_gate`] then admits everything rather than guess.
static ASSIGNMENT_TAILS: LazyLock<Option<Vec<Vec<u8>>>> = LazyLock::new(|| {
    let mut tails = Vec::new();
    for name in ASSIGNMENT_NAMES.split('|') {
        let spellings = match name.split_once("[_-]?") {
            Some((head, tail)) => ["", "_", "-"]
                .map(|separator| format!("{head}{separator}{tail}"))
                .to_vec(),
            None => vec![name.to_string()],
        };
        for spelling in spellings {
            let plain = !spelling.is_empty()
                && spelling
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_' || byte == b'-');
            if !plain {
                return None;
            }
            tails.push(spelling.into_bytes());
        }
    }
    Some(tails)
});

/// Gate of the secret-assignment patterns. Each of them needs a name from
/// [`ASSIGNMENT_NAMES`], then `\b\s*[:=]`, so a match always contains a `:` or
/// `=` preceded, past optional whitespace, by one of those names (ASCII case
/// ignored, as `regex_lite` folds no more than that). The name is a *suffix* of
/// a longer word (`APP_SECRET`, `iris_token`) and always ends in a letter, so
/// the closing `\b` holds whenever `:`/`=` or a space follows — nothing more to
/// check. `\s` is ASCII whitespace; any byte up to a space over-approximates it.
///
/// A quoted-value pattern reads its opening `quote` right after `[:=]\s*`, so
/// the first byte past the `:`/`=` that is not up to a space must be that quote;
/// a wrapped-value pattern reads the identifier of its call there, or the `|`
/// of a closure . A quoted-key
/// pattern has the key's closing quote (`key_quote`) right before the `:`.
fn assignment_gate(text: &str, opener: Opener, key_quote: Option<u8>) -> bool {
    let Some(tails) = ASSIGNMENT_TAILS.as_ref() else {
        return true;
    };
    let bytes = text.as_bytes();
    bytes.iter().enumerate().any(|(index, byte)| {
        if *byte != b':' && *byte != b'=' {
            return false;
        }
        let opens = bytes[index + 1..].iter().find(|byte| **byte > b' ');
        let opens_right = match opener {
            Opener::Any => true,
            Opener::Quote(quote) => opens == Some(&quote),
            Opener::Call => {
                opens.is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'|'))
            }
        };
        if !opens_right {
            return false;
        }
        let before = &bytes[..index];
        let end = before
            .iter()
            .rposition(|byte| *byte > b' ')
            .map_or(0, |last| last + 1);
        let mut before = &before[..end];
        if let Some(key_quote) = key_quote {
            // `NAME"` or `NAME\"`: the key's closing quote, escaped or not.
            let Some(unquoted) = before.strip_suffix(&[key_quote]) else {
                return false;
            };
            before = unquoted.strip_suffix(b"\\").unwrap_or(unquoted);
        }
        ends_with_secret_word(before, tails)
    })
}

/// What [`assignment_gate`] expects right after the `:`/`=`, past whitespace.
#[derive(Clone, Copy)]
enum Opener {
    /// Anything: the bare-value pattern.
    Any,
    /// This quote (or the `\` of `\"`).
    Quote(u8),
    /// An identifier opening the call that wraps the value , or the
    /// `|` of a closure .
    Call,
}

/// Redact for a Kronn AUDIT ARTIFACT (`docs/tech-debt/TD-*.md`,
/// `docs/inconsistencies-*.md`, index, reconciliation report). Applies the
/// vendor/keyword pass ([`redact_secrets`]) PLUS the secret-assignment pass,
/// so bare `APP_SECRET=…` / `apikey: …` literals — the shape that actually
/// exposed into TDs — are masked. Returns the redacted text and the number of
/// match replacements that changed bytes. The count is derived from the
/// replacements themselves, never from marker deltas, so a secret containing
/// `***REDACTED***` cannot suppress the write. The behavioral invariant is
/// `count > 0` iff the returned text differs from the input. Callers must NEVER
/// log the matched value itself. Re-running on already-redacted text is a no-op
/// with count 0.
///
/// Anchored on the secret NAME, so ordinary hex checksums/digests are left
/// intact — verified by the `audit_artifact_*` tests.
pub fn redact_for_audit_artifact(input: &str) -> (String, usize) {
    redact_documents(input, &audit_text, false, &|_, _, _| true)
}

/// The text pass of the audit: the patterns, then the command-line reader the
/// export uses.
fn audit_text(input: &str) -> (String, usize) {
    patterns_then_lines(input, &redact_for_audit_artifact_text, false)
}

/// `patterns` on `input`, and the command-line reader on the original lines
/// (r15): each value it finds that the patterns left whole is masked too. Read
/// after the patterns, a masked `TOKEN=$(curl` would hide the substitution,
/// and its `-u admin:pw`, from the reader.
fn patterns_then_lines(input: &str, patterns: TextRedactor<'_>, keep: bool) -> (String, usize) {
    let (out, count) = patterns(input);
    match mask_original_values(input, &out, keep) {
        Some((out, lines)) => (out, count.saturating_add(lines)),
        // Unaligned: the reader first, then the patterns (fail closed).
        None => {
            let (masked, lines) = mask_line_secrets(input, keep);
            let (out, count) = patterns(&masked);
            (out, count.saturating_add(lines))
        }
    }
}

/// `out` (the patterns' output for `input`) with the reader's values on the
/// lines of `input` masked where the patterns left them: whole when no change
/// touches one, else what remains of it (r16: `AKIA…:hunter2`, whose key a
/// pattern masked); `None` when `out` cannot be aligned on `input` exactly.
/// Values and changes are both walked once, in order.
fn mask_original_values(input: &str, out: &str, keep: bool) -> Option<(String, usize)> {
    use crate::core::baseline::export_secrets::{
        joined_line_values, quoted_bytes, tagged_line_secret_ranges,
    };
    let quoted = quoted_bytes(input);
    let mut values = Vec::new();
    let (mut at, mut joined, mut lines, mut groups) = (0, 0, 0, Vec::new());
    for line in input.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let found = tagged_line_secret_ranges(body);
        values.extend(
            found
                .into_iter()
                .map(|(value, word)| (at + value.start..at + value.end, word)),
        );
        at += line.len();
        lines += 1;
        // r17: a `\` or an open quote at its end joins a line to the next.
        if !(line.ends_with('\n') && quoted[at - 1]) || at == input.len() {
            if lines > 1 {
                groups.push(joined..at);
            }
            (joined, lines) = (at, 0);
        }
    }
    // r20: every value a joined group holds is masked, inside its carried
    // quote too (`curl -H 'X: a⏎b -su a:b' x`); prose over-masks fail closed.
    for group in groups {
        let found = joined_line_values(&input[group.clone()]);
        values.extend(
            found
                .into_iter()
                .map(|value| (group.start + value.start..group.start + value.end, true)),
        );
    }
    values.sort_by_key(|(value, _)| value.start);
    values.retain(|(value, _)| {
        let value = &input[value.clone()];
        !(value.is_empty() || value.contains(VALUE_MASK) || (keep && agent_keeps(value)))
    });
    if values.is_empty() {
        return Some((out.to_owned(), 0));
    }
    let changes = if out == input {
        Vec::new()
    } else {
        pattern_changes(input, out)?
    };
    let mut cuts = Vec::with_capacity(values.len());
    let mut next = 0;
    for (value, word) in values {
        while next < changes.len() && changes[next].end <= value.start {
            next += 1;
        }
        let mut from = value.start;
        for change in changes[next..]
            .iter()
            .take_while(|change| change.start < value.end)
        {
            cuts.extend(remainder(input, from..change.start.max(from)));
            from = from.max(change.end);
        }
        if from == value.start {
            cuts.push(value);
        } else if from < value.end {
            // r17: a word or option value is masked to its end (`AKIA…:'pw'`,
            // `:hun\'ter2`). A header or pair value whose change ended on a quote
            // was closed there (`Basic abc\" end"}`): read on up to a blank only.
            let tail = &input[from..value.end];
            let closed = !word
                && (tail.starts_with(['"', '\''])
                    || tail.starts_with("\\\"")
                    || tail.starts_with("\\'"));
            let end = match tail.find(char::is_whitespace).filter(|_| closed) {
                Some(blank) => from + blank,
                None => value.end,
            };
            cuts.extend(remainder(input, from..end));
        }
    }
    cuts.sort_by_key(|cut| cut.start);
    let (mut masked, mut copied, mut count) = (String::new(), 0usize, 0usize);
    let (mut next, mut shift) = (0usize, 0isize);
    let mut cuts = cuts.into_iter().peekable();
    while let Some(mut cut) = cuts.next() {
        // Overlapping values are masked as one.
        while let Some(more) = cuts.next_if(|more| more.start <= cut.end) {
            cut.end = cut.end.max(more.end);
        }
        // Each earlier change wrote the marker in place of its bytes.
        while next < changes.len() && changes[next].end <= cut.start {
            shift += VALUE_MASK.len() as isize - changes[next].len() as isize;
            next += 1;
        }
        let start = cut.start.checked_add_signed(shift)?;
        let end = cut.end.checked_add_signed(shift)?;
        if start < copied || out.get(start..end)? != &input[cut] {
            return None;
        }
        masked.push_str(&out[copied..start]);
        masked.push_str(VALUE_MASK);
        copied = end;
        count += 1;
    }
    masked.push_str(&out[copied..]);
    Some((masked, count))
}

/// What of a reader value a pattern change left, without the separators and
/// scheme around it (`:hunter2` gives `hunter2`; `Bearer ` gives nothing).
fn remainder(input: &str, part: Range<usize>) -> Option<Range<usize>> {
    let edge = |c: char| c.is_whitespace() || matches!(c, ':' | '=' | '"' | '\'' | ',');
    let text = &input[part.clone()];
    let trimmed = text.trim_start_matches(edge);
    let start = part.start + text.len() - trimmed.len();
    let trimmed = trimmed.trim_end_matches(edge);
    let kept = !trimmed.chars().any(char::is_alphanumeric)
        || crate::core::baseline::export_secrets::only_scheme(trimmed);
    (!kept).then(|| start..start + trimmed.len())
}

/// The byte ranges of `input` the patterns replaced by the marker to write
/// `out`: its literal segments matched in order, each change one character at
/// least. `None` when no alignment rebuilds `input`, or when two do (a segment
/// also found inside an earlier change): the caller then fails closed.
fn pattern_changes(input: &str, out: &str) -> Option<Vec<Range<usize>>> {
    let parts: Vec<&str> = out.split(VALUE_MASK).collect();
    let last = parts.len() - 1;
    if last == 0 || !input.starts_with(parts[0]) {
        return None;
    }
    let step = |at: usize| input[at..].chars().next().map(|c| at + c.len_utf8());
    // Each segment at its earliest place, then at its latest one.
    let mut earliest = vec![0; parts.len()];
    for index in 1..=last {
        let from = step(earliest[index - 1] + parts[index - 1].len())?;
        earliest[index] = if index == last {
            input
                .len()
                .checked_sub(parts[last].len())
                .filter(|end| *end >= from)?
        } else {
            from + input[from..].find(parts[index])?
        };
    }
    let mut latest = earliest.clone();
    for index in (1..last).rev() {
        let before = input[..latest[index + 1]].char_indices().last()?.0;
        latest[index] = input[..before].rfind(parts[index])?;
        if latest[index] + parts[index].len() > before {
            return None;
        }
    }
    if latest != earliest || input.get(earliest[last]..)? != parts[last] {
        return None;
    }
    let changes: Vec<Range<usize>> = (0..last)
        .map(|index| earliest[index] + parts[index].len()..earliest[index + 1])
        .collect();
    // The rebuilt output must be `out` itself.
    let mut rebuilt = String::with_capacity(out.len());
    let mut copied = 0;
    for change in &changes {
        rebuilt.push_str(&input[copied..change.start]);
        rebuilt.push_str(VALUE_MASK);
        copied = change.end;
    }
    rebuilt.push_str(&input[copied..]);
    (rebuilt == out).then_some(changes)
}

/// How a text is redacted outside its JSON documents.
type TextRedactor<'a> = &'a dyn Fn(&str) -> (String, usize);

/// Whether a string or number read under `name` is masked: `export` when the
/// name comes from the export's rules (a name/value pair, a secret key or
/// container), otherwise from the text patterns' names ([`is_credential_key`]).
type MasksValue<'a> = &'a dyn Fn(&str, &str, bool) -> bool;

/// `redact` on `text`, with every JSON object or array written in it read as
/// a document: the whole text, a line of NDJSON, a value after a log
/// prefix, a pretty-printed object in prose, a string holding one. The JSON is
/// found in one pass ([`json_spans`]). A private key split over several
/// documents (a container log of `cat key.pem`, one line per record) is masked
/// over every document from its BEGIN to its END ([`stream_keys`]). The text
/// around the documents is read by `redact` in runs; a document the JSON pass
/// leaves unchanged stays inside its run, so the text patterns read it in
/// context, unless it fills its line. The line rules read each line whole: a
/// run that starts after a document the JSON pass changed has its line's
/// values masked as the whole original line gives them (Y-C: `sshpass -f
/// '{…}' -p …`); `keep_placeholders` as in [`mask_line_secrets`].
fn redact_documents(
    text: &str,
    redact: TextRedactor<'_>,
    keep_placeholders: bool,
    masks_value: MasksValue<'_>,
) -> (String, usize) {
    let spans = if text.contains(['{', '[']) {
        json_spans(text)
    } else {
        Vec::new()
    };
    let documents: Vec<(Range<usize>, JsonText)> = spans
        .into_iter()
        .filter_map(|span| match read_json(&text[span.clone()]) {
            JsonText::NotJson => None,
            json => Some((span, json)),
        })
        .collect();
    if documents.is_empty() {
        return redact(text);
    }
    let part = |part: &str| redact_documents(part, redact, keep_placeholders, masks_value);
    // The documents and the text between them, in order.
    let mut items: Vec<Item> = Vec::with_capacity(documents.len() * 2 + 1);
    let mut at = 0usize;
    for (index, (span, _)) in documents.iter().enumerate() {
        items.push(Item::Text(at..span.start));
        items.push(Item::Document(index));
        at = span.end;
    }
    items.push(Item::Text(at..text.len()));
    let keys: Vec<KeyMasks> = documents
        .iter()
        .map(|(span, json)| match json {
            JsonText::Document(tree, _) => private_key_scalars(tree),
            _ => KeyMasks::deep(&text[span.clone()]),
        })
        .collect();
    let events: Vec<StreamKeys> = items
        .iter()
        .map(|item| match item {
            Item::Text(range) => StreamKeys::of_text(&text[range.clone()]),
            Item::Document(index) => StreamKeys::of_document(&keys[*index]),
        })
        .collect();
    let covered = stream_keys(&events);

    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let mut run = String::new();
    let mut lines = LineCursor::default();
    let mut context: Option<LineValues> = None;
    let flush = |run: &mut String, out: &mut String, count: &mut usize| {
        if !run.is_empty() {
            let (clean, changed) = redact(run);
            out.push_str(&clean);
            *count = count.saturating_add(changed);
            run.clear();
        }
    };
    for (item, cover) in items.iter().zip(&covered) {
        match item {
            Item::Text(range) => {
                let gap = &text[range.clone()];
                let cut = match cover {
                    Cover::None => 0,
                    Cover::All => gap.len(),
                    Cover::Upto(cut) => *cut,
                };
                let masked = mask_lines(&gap[..cut]);
                if masked != gap[..cut] {
                    count = count.saturating_add(1);
                }
                run.push_str(&masked);
                let (rest, changed) = mask_context(
                    text,
                    range.start + cut..range.end,
                    &mut context,
                    keep_placeholders,
                );
                run.push_str(&rest);
                count = count.saturating_add(changed);
            }
            Item::Document(index) => {
                let (span, json) = &documents[*index];
                let source = &text[span.clone()];
                let all = !matches!(cover, Cover::None);
                let (clean, changed) = match json {
                    JsonText::Document(tree, tokens) => render_document(
                        source,
                        tree,
                        tokens,
                        &keys[*index].masked,
                        all,
                        &part,
                        masks_value,
                    ),
                    _ => mask_every_string(source),
                };
                if changed > 0 || fills_its_line(text, span) {
                    flush(&mut run, &mut out, &mut count);
                    out.push_str(&clean);
                    count = count.saturating_add(changed);
                    if changed > 0 {
                        context = lines.after(text, span.end, context.take());
                    }
                } else {
                    let (source, changed) =
                        mask_context(text, span.clone(), &mut context, keep_placeholders);
                    run.push_str(&source);
                    count = count.saturating_add(changed);
                }
            }
        }
    }
    flush(&mut run, &mut out, &mut count);
    if out == text {
        (out, 0)
    } else {
        (out, count.max(1))
    }
}

/// The values the line rules find on one line of a text, read whole
/// ([`line_secret_values`]), for the part of it after a changed document.
struct LineValues {
    /// Where the line starts and ends (its break excluded).
    start: usize,
    end: usize,
    /// Values ending at or before this are the earlier run's.
    from: usize,
    values: Vec<Range<usize>>,
    /// The first value not yet behind the parts already read.
    next: usize,
}

/// Where the line of a position starts, found moving forward only, so that
/// every document of a long line costs no rescan.
#[derive(Default)]
struct LineCursor {
    scanned: usize,
    start: usize,
}

impl LineCursor {
    /// The values of the line holding `at`, for what follows `at` on it; the
    /// line is read once whatever number of documents it holds.
    fn after(&mut self, text: &str, at: usize, known: Option<LineValues>) -> Option<LineValues> {
        if let Some(newline) = text[self.scanned..at].rfind('\n') {
            self.start = self.scanned + newline + 1;
        }
        self.scanned = at;
        if let Some(mut known) = known.filter(|known| known.start == self.start) {
            known.from = at;
            return Some(known);
        }
        let end = text[at..]
            .find('\n')
            .map_or(text.len(), |newline| at + newline);
        if text[at..end].trim().is_empty() {
            return None;
        }
        let body = text[self.start..end].trim_end_matches('\r');
        let values = crate::core::baseline::export_secrets::line_secret_values(body)
            .into_iter()
            .map(|value| self.start + value.start..self.start + value.end)
            .collect();
        Some(LineValues {
            start: self.start,
            end,
            from: at,
            values,
            next: 0,
        })
    }
}

/// `text[segment]` with the values of `context` inside it masked: a value
/// already masked stays, so does an explicit placeholder when
/// `keep_placeholders`.
fn mask_context(
    text: &str,
    segment: Range<usize>,
    context: &mut Option<LineValues>,
    keep_placeholders: bool,
) -> (String, usize) {
    let Some(line) = context.as_mut().filter(|line| segment.start < line.end) else {
        *context = None;
        return (text[segment].to_owned(), 0);
    };
    let (mut out, mut copied, mut count) = (String::new(), segment.start, 0usize);
    while let Some(value) = line.values.get(line.next).cloned() {
        if value.end <= segment.start.max(line.from) {
            line.next += 1;
            continue;
        }
        if value.start >= segment.end {
            break;
        }
        let whole = &text[value.clone()];
        let keep = whole.is_empty()
            || whole.contains("***REDACTED***")
            || (keep_placeholders && agent_keeps(whole));
        let cut = value.start.max(segment.start).max(copied)..value.end.min(segment.end);
        if !keep && cut.start < cut.end {
            out.push_str(&text[copied..cut.start]);
            out.push_str("***REDACTED***");
            copied = cut.end;
            count += 1;
        }
        if value.end > segment.end {
            break;
        }
        line.next += 1;
    }
    out.push_str(&text[copied..segment.end]);
    (out, count)
}

/// A part of a text read by [`redact_documents`].
enum Item {
    Text(Range<usize>),
    Document(usize),
}

/// Whether the JSON at `span` is alone on its line(s), blanks aside.
fn fills_its_line(text: &str, span: &Range<usize>) -> bool {
    let before = text[..span.start]
        .bytes()
        .rev()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r'));
    let after = text[span.end..]
        .bytes()
        .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r'));
    before.is_none_or(|byte| byte == b'\n') && after.is_none_or(|byte| byte == b'\n')
}

/// Each line of `text` that holds anything but blanks, replaced by the marker
/// (its line break kept).
fn mask_lines(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let body = line.trim_end_matches(['\n', '\r']);
            if body.trim().is_empty() {
                line.to_owned()
            } else {
                format!("***REDACTED***{}", &line[body.len()..])
            }
        })
        .collect()
}

/// The values the export's command-line reader takes for a secret
/// ([`line_secret_values`]), masked line by line: `mysql -phunter2`, `docker
/// login -p …`, `curl -u user:pass`, `DB_PASS=…`, `Cookie: …`. A value
/// already masked is left; `keep_placeholders` leaves a placeholder
/// (`<password>`, `changeme`) as written.
fn mask_line_secrets(text: &str, keep_placeholders: bool) -> (String, usize) {
    let mut out = String::new();
    let (mut copied, mut count, mut at) = (0usize, 0usize, 0usize);
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        for range in crate::core::baseline::export_secrets::line_secret_values(body) {
            let value = &body[range.clone()];
            if value.is_empty()
                || value.contains("***REDACTED***")
                || (keep_placeholders && agent_keeps(value))
            {
                continue;
            }
            out.push_str(&text[copied..at + range.start]);
            out.push_str("***REDACTED***");
            copied = at + range.end;
            count += 1;
        }
        at += line.len();
    }
    if count == 0 {
        return (text.to_owned(), 0);
    }
    out.push_str(&text[copied..]);
    (out, count)
}

fn redact_for_audit_artifact_text(input: &str) -> (String, usize) {
    use crate::core::baseline::export_secrets::working_directory;
    let (out, vendor_count) = apply_patterns(input, PATTERNS.as_slice(), &VENDOR_PREFILTER);
    let (out, expression_count) =
        mask_value_expressions(&out, &|name, value| !working_directory(name, value));
    let (out, assignment_count) = apply_patterns_guarded(
        &out,
        ASSIGNMENT.as_slice(),
        &ASSIGNMENT_PREFILTER,
        Some(&assignment_not_working_directory),
    );
    let count = vendor_count
        .saturating_add(expression_count)
        .saturating_add(assignment_count);
    if out == input {
        (out, 0)
    } else {
        (out, count.max(1))
    }
}

// A backslash ends the URL: in JSON nested in a string it escapes the closing
// quote, and the URL parser would rewrite it into a `/`.
static URL_IN_TEXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bhttps?://[^\s"'<>`\\]+"#).expect("static URL regex"));

/// An endpoint for a `Debug` print , its userinfo, query and
/// fragment masked. Endpoints are stored as typed (no URL check at save), so
/// the text is read as written, not parsed. Only a leading `scheme://` is kept
/// as is; from the first `?` or `#` the rest is masked (`?api_key=…`,
/// `#access_token=…`), and everything before the last `@` ahead of it is
/// userinfo (`user:pass@host`, `https:/u:p@host`, `https:\\u:p@host`). An `@`
/// past that `?` / `#` leaves it ambiguous (`?user=a@b&key=…`, or a `?` in a
/// password), so nothing after the scheme is printed. A path holding an `@` is
/// masked with it: a debug print may say less, never more.
pub fn mask_endpoint_secrets(url: &str) -> std::borrow::Cow<'_, str> {
    const MASK: &str = "***";
    let scheme_end = url
        .find("://")
        .filter(|end| {
            url[..*end].starts_with(|c: char| c.is_ascii_alphabetic())
                && url[..*end]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        })
        .map_or(0, |end| end + 3);
    let query = url[scheme_end..].find(['?', '#']).map(|at| scheme_end + at);
    let userinfo_end = url.rfind('@');
    if userinfo_end.is_none() && query.is_none() {
        return std::borrow::Cow::Borrowed(url);
    }
    let mut masked = String::with_capacity(url.len());
    masked.push_str(&url[..scheme_end]);
    if userinfo_end
        .zip(query)
        .is_some_and(|(at, query)| at > query)
    {
        masked.push_str(MASK);
        return std::borrow::Cow::Owned(masked);
    }
    let host = match userinfo_end {
        Some(at) => {
            masked.push_str(MASK);
            masked.push('@');
            at + 1
        }
        None => scheme_end,
    };
    match query {
        Some(query) => {
            masked.push_str(&url[host..=query]);
            masked.push_str(MASK);
        }
        None => masked.push_str(&url[host..]),
    }
    std::borrow::Cow::Owned(masked)
}

/// Drops the query string and userinfo of every URL in `text`: both may
/// carry a credential, and a diagnostic only needs the endpoint.
pub(crate) fn strip_url_secrets(text: &str) -> String {
    URL_IN_TEXT
        .replace_all(text, |caps: &regex_lite::Captures<'_>| {
            let raw = &caps[0];
            match reqwest::Url::parse(raw) {
                // Nothing to drop: keep the bytes (`Url` would add a `/`), so
                // that a changed text means a secret was removed.
                Ok(url)
                    if url.query().is_none()
                        && url.username().is_empty()
                        && url.password().is_none() =>
                {
                    raw.to_string()
                }
                Ok(mut url) => {
                    url.set_query(None);
                    let _ = url.set_username("");
                    let _ = url.set_password(None);
                    url.to_string()
                }
                // Unparseable: keep only what precedes a query or userinfo.
                Err(_) => raw.split(['?', '@']).next().unwrap_or("").to_string(),
            }
        })
        .into_owned()
}

/// For stored text whose credentials are unknown (history, logs, run output
/// excerpts): URL queries and userinfo dropped, then the vendor and
/// secret-assignment heuristics. It cannot catch a bare secret by value.
pub fn redact_stored_text(text: &str) -> String {
    redact_json_aware(text, redact_stored_part).0
}

/// [`redact_stored_text`] on one text: the URL strip counts as a change, since
/// [`redact_json_aware`] keeps a string's rewrite only when it is reported.
fn redact_stored_part(text: &str) -> (String, usize) {
    let stripped = strip_url_secrets(text);
    let (out, count) = redact_for_audit_artifact_text(&stripped);
    if out == text {
        (out, 0)
    } else {
        (out, count.max(1))
    }
}

/// redaction of what an **agent wrote**, which is stored, kept in the
/// transcript and sent back to the model on every later turn.
///
/// The vendor shapes ([`redact_secrets`]) and the secret-named assignments and
/// JSON keys of [`redact_for_audit_artifact`], but a secret-named assignment is
/// only masked when its value is a credential ([`value_is_credential`]): an
/// agent's reply is full of code and prose that names a token without holding
/// one (`let token = lexer.next_token();`, `password: required`,
/// `"token": "<your-token>"`, `Authorization: Bearer $TOKEN`), which the audit
/// pass would rewrite irreversibly. A printed credential file keeps being
/// masked (`"GITHUB_PERSONAL_ACCESS_TOKEN": "t0ken…"`, `GEMINI_API_KEY=…`).
///
/// JSON is read wherever it sits, as in the audit ([`redact_documents`]); a
/// value named by the export's rules is masked unless a placeholder, a scheme
/// keyword aside (`"Authorization": "Bearer abc123def"`).
pub fn redact_agent_output(input: &str) -> String {
    redact_documents(input, &agent_text, true, &agent_masks_value).0
}

/// The text pass of stored agent output: its guarded patterns, then the
/// command-line reader, placeholders kept.
fn agent_text(input: &str) -> (String, usize) {
    patterns_then_lines(input, &redact_agent_output_text, true)
}

fn agent_masks_value(name: &str, value: &str, export: bool) -> bool {
    if !export {
        return value_is_credential(name, value, true);
    }
    let value = value.trim();
    let value = value
        .split_once(char::is_whitespace)
        .filter(|(scheme, _)| {
            matches!(
                scheme.to_ascii_lowercase().as_str(),
                "bearer" | "basic" | "token" | "digest"
            )
        })
        .map_or(value, |(_, rest)| rest.trim());
    // Y-G: under a secret's name only an explicit placeholder stays; prose,
    // letters or a word holding `todo` are values like any other.
    !agent_keeps(value)
}

/// What stored agent output keeps under a secret's name: an explicit
/// placeholder (the export's own rule), or a room invitation posted on
/// purpose ([`is_invite_token`]).
fn agent_keeps(value: &str) -> bool {
    crate::core::baseline::export_secrets::explicit_placeholder(value) || is_invite_token(value)
}

/// the credentials of a **known shape** only, for rewriting history
/// that was stored unmasked: a vendor-prefixed token, a JWT, an `Authorization`
/// or `Bearer` value, a connection-string password, a `"password": "…"` field,
/// each left as written when it is a placeholder. No secret-named assignment or
/// JSON key is read, and no JSON key masks its value, so a message that only
/// names a token is never touched.
pub fn redact_known_shapes(input: &str) -> String {
    redact_json_aware_with(
        input,
        |text| {
            apply_patterns_guarded(
                text,
                PATTERNS.as_slice(),
                &VENDOR_PREFILTER,
                Some(&vendor_match_is_credential),
            )
        },
        &|_, _, _| false,
    )
    .0
}

fn redact_agent_output_text(input: &str) -> (String, usize) {
    let (out, vendor_count) = apply_patterns_guarded(
        input,
        PATTERNS.as_slice(),
        &VENDOR_PREFILTER,
        Some(&vendor_match_is_credential),
    );
    let (out, expression_count) =
        mask_value_expressions(&out, &|name, value| value_is_credential(name, value, true));
    let (out, assignment_count) = apply_patterns_guarded(
        &out,
        ASSIGNMENT.as_slice(),
        &ASSIGNMENT_PREFILTER,
        Some(&assignment_is_credential),
    );
    let count = vendor_count
        .saturating_add(expression_count)
        .saturating_add(assignment_count);
    if out == input {
        (out, 0)
    } else {
        (out, count.max(1))
    }
}

/// A value that stands for a secret without being one: nothing, a value already
/// masked, a template or an environment reference (`$TOKEN`, `${{ secrets.X }}`,
/// `<your-token>`, `secret://NAME`), the name of an environment variable
/// (`VOTRE_API_KEY`), an ellipsis (`kr-join-...`, `…`), a filler (`xxxxxxxx`,
/// `0000000000`), a placeholder word (`your-api-key`, `changeme`, `string`), a
/// text with no letter or digit in it (the `//!` that opens the next comment
/// line), or prose in a script that has no spaces (Chinese, Japanese).
fn is_placeholder(value: &str) -> bool {
    const PLACEHOLDERS: &[&str] = &[
        "your-",
        "your_",
        "xxx",
        "0000000000",
        "placeholder",
        "changeme",
        "change-me",
        "example",
        "redacted",
        "dummy",
        "<",
        "todo",
        "...",
        "secret://",
    ];
    const WORDS: &[&str] = &[
        "string",
        "null",
        "none",
        "nil",
        "true",
        "false",
        "undefined",
        "secret",
        "token",
        "password",
        "apikey",
        "api_key",
        "api-key",
        "required",
        "optional",
        "pass",
        "passwd",
        "pwd",
        "pw",
    ];
    // The quote or escape a match opens with (`\"{TOKEN}`) is not the value.
    let value = value.trim().trim_start_matches(['\\', '"', '\'', '`']);
    let first = value.chars().next();
    let lowered = value.to_ascii_lowercase();
    let env_name = value.contains('_')
        && value
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && first.is_some_and(|c| c.is_ascii_uppercase());
    value.is_empty()
        || value.starts_with(['$', '<', '{', '%', '@'])
        || value.starts_with("--")
        || value.contains("${")
        || value.contains("{{")
        || value.contains('…')
        || !value.chars().any(|c| c.is_ascii_alphanumeric())
        || value.chars().any(|c| !c.is_ascii() && c.is_alphabetic())
        || env_name
        || value.chars().all(|c| Some(c) == first)
        || PLACEHOLDERS.iter().any(|needle| lowered.contains(needle))
        || WORDS.contains(&lowered.as_str())
        || is_invite_token(value)
}

/// A room invitation (`kr-join-<32 hex>`, `db::discussion_sessions::create_invite_token`):
/// an agent posts it on purpose so that a peer can `disc_join` with it, and it
/// lives `INVITE_TTL_SECS` (10 minutes) and is stored only as a hash. Masking it
/// at insert would break the invitation it carries, so the stored-agent-output
/// guards leave it as written. The audit pass ([`redact_for_audit_artifact`],
/// [`redact_stored_text`]) is not guarded and still masks it: it runs on history
/// long after the expiry, where a exposed `kr-join-` token is better gone.
///
/// The exemption is the WHOLE value, exactly as `create_invite_token` writes it
/// (`kr-join-` and 32 lowercase hex characters), optionally inside one quote or
/// backtick on each side. A prefix put in front of a real secret, an invitation
/// embedded in a longer value, an uppercase or non-hex suffix are not one.
fn is_invite_token(value: &str) -> bool {
    const PREFIX: &str = "kr-join-";
    let value = value.trim();
    let value = value
        .strip_prefix(['"', '\'', '`'])
        .unwrap_or(value)
        .trim_end_matches(['"', '\'', '`']);
    value.strip_prefix(PREFIX).is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Whether the value of a secret-named assignment (`password: …`,
/// `API_KEY=…`, `"token": "…"`; `name` is the secret-ish name) is a credential
/// rather than prose, code or a placeholder. Heuristic, and tuned to miss a
/// short bare value rather than to rewrite a sentence of code.
///
/// Never a credential: a placeholder ([`is_placeholder`]), a value with
/// Never a credential: a placeholder ([`is_placeholder`]), a value with
/// whitespace (prose), a dotted identifier (`disc.inviteTabToken`, an i18n key)
/// or a snake_case one (`test_does_not_fill_source_id`), a value under a `pin`
/// name that is not a number of 4 to 12 digits. A **quoted** value is
/// a credential from 8 characters, from 6 under a `password`-like name. A
/// **bare** one must look like a token (12 characters or more, letters and
/// digits, no trailing `-` / `_`) and not like code (a call, an access path, a
/// URL, a file path, an operator).
fn value_is_credential(name: &str, value: &str, quoted: bool) -> bool {
    let value = value.trim();
    let full_name = name.to_ascii_lowercase();
    // `SECRET_KEY` is a secret, `PIN_VALUE` a pin: the qualifier is not the word.
    let name = without_qualifier(full_name.as_bytes())
        .and_then(|stem| std::str::from_utf8(stem).ok())
        .map_or(full_name.clone(), str::to_owned);
    if is_placeholder(value)
        || value.chars().any(char::is_whitespace)
        || crate::core::baseline::export_secrets::working_directory(&full_name, value)
    {
        return false;
    }
    // No carve-out for a camelCase word, a path, the name repeated or a short
    // number: each is also what a real password, token or PIN can look like
    // (`"password": "CorrectHorseBatteryStaple"`, `admin_password =
    // "adminpassword"`, `PIN=4821`). Zero defect on secrets: an identifier masked
    // in a transcript is the accepted cost , round 5).
    let dotted_identifier = value.contains('.')
        && value.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphabetic() || c == '_')
        });
    let snake_identifier = value.contains('_')
        && value
            .split('_')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase()));
    if dotted_identifier || snake_identifier {
        return false;
    }
    // A PIN is a number; the word "pin" before anything else is prose or code.
    if name.ends_with("pin") {
        return (4..=12).contains(&value.len()) && value.chars().all(|c| c.is_ascii_digit());
    }
    if quoted {
        const PASSWORDS: &[&str] = &[
            "password",
            "passwd",
            "pwd",
            "passphrase",
            "passcode",
            "secret",
        ];
        let floor = if PASSWORDS.iter().any(|word| name.ends_with(word)) {
            6
        } else {
            8
        };
        return value.chars().count() >= floor;
    }
    value.chars().count() >= 12
        && value.chars().any(|c| c.is_ascii_digit())
        && value.chars().any(|c| c.is_ascii_alphabetic())
        && !value.ends_with(['-', '_'])
        && !value.contains([
            '(', ')', '[', ']', '{', '}', '<', '>', ';', ',', '|', '&', '*',
        ])
        && !value.contains("://")
        && !value.contains("::")
        && !value.contains("->")
        && !value.contains("=>")
        && !value.starts_with(['/', '~', '.'])
}

/// The name in the text that opens a match (`  "GEMINI_API_KEY": "`,
/// `export GITHUB_TOKEN=`, `password: `): the word before the separator.
fn name_before_value(prefix: &str) -> &str {
    let separators = |text: &str| -> usize {
        text.trim_end_matches(|c: char| {
            c.is_whitespace() || matches!(c, ':' | '=' | '"' | '\'' | '`' | '\\')
        })
        .len()
    };
    let mut prefix = &prefix[..separators(prefix)];
    // `api_key: Some(`, `token = Secret::new(`: the call that wraps the
    // value is not the name, nor are the calls around it
    // `api_key: Some(Token(`). the calls are read as the `call` of
    // [`ASSIGNMENT`] reads them, from the end (`strdup (`,
    // `Secret::<String>::new(`, `unwrap_or_else(|| `, `Some(\n    \"`).
    loop {
        let opened = before_call_space(prefix);
        let before = match opened.strip_suffix('(') {
            Some(open) => before_call_path(open.trim_end_matches([' ', '\t'])),
            None => match before_closure(opened) {
                Some(before) => before,
                None => break,
            },
        };
        prefix = &before[..separators(before)];
    }
    let start = prefix
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
        .map_or(0, |at| at + 1);
    &prefix[start..]
}

/// Guard of the secret-assignment patterns in an audit artifact: every value
/// is masked but the working directory `PWD` holds (`PWD=/app`, B3).
fn assignment_not_working_directory(captures: &regex_lite::Captures<'_>, _text: &str) -> bool {
    let (Some(name), Some(value)) = (captures.get(1), captures.get(2)) else {
        return true;
    };
    !crate::core::baseline::export_secrets::working_directory(
        name_before_value(name.as_str()),
        value.as_str(),
    )
}

/// Guard of the secret-assignment patterns: group 1 holds the name, group 2 is
/// the value, quoted when the character before it is a quote.
fn assignment_is_credential(captures: &regex_lite::Captures<'_>, text: &str) -> bool {
    let Some(value) = captures.get(2) else {
        return true;
    };
    let quoted = text[..value.start()]
        .chars()
        .next_back()
        .is_some_and(|before| matches!(before, '"' | '\'' | '`'));
    let name = captures
        .get(1)
        .map_or("", |prefix| name_before_value(prefix.as_str()));
    value_is_credential(name, value.as_str(), quoted)
}

/// Guard of [`PATTERNS`] for stored agent output. A vendor-prefixed token is
/// masked unless it is a placeholder (`xoxb-xxxxxxxxxxxx`); the shapes that read
/// a value next to a name (an `Authorization` header, a `"password": "…"` field,
/// the password of a connection string) leave a placeholder as written.
fn vendor_match_is_credential(captures: &regex_lite::Captures<'_>, _text: &str) -> bool {
    let matched = captures.get(0).map_or("", |m| m.as_str());
    let lowered = matched.to_ascii_lowercase();
    if lowered.starts_with("authorization") {
        let value = matched.rsplit(char::is_whitespace).next().unwrap_or("");
        !is_placeholder(value)
    } else if lowered.starts_with('"') {
        let prefix = captures.get(1).map_or("", |prefix| prefix.as_str());
        let value = matched
            .get(prefix.len()..matched.len().saturating_sub(1))
            .unwrap_or("");
        value_is_credential(name_before_value(prefix), value, true)
    } else if lowered.contains("://") {
        captures
            .get(3)
            .is_none_or(|password| !is_placeholder(password.as_str()))
    } else {
        // `Token <value>` / `Bearer <value>` in a log line: the exemption of an
        // invitation is the value word on its own, never a match that merely
        // contains one.
        let value = matched.rsplit(char::is_whitespace).next().unwrap_or("");
        !is_invite_token(value) && !is_placeholder(matched)
    }
}

/// Whether the value of this object key is a credential as the text patterns
/// read a name: one that ends in a secret-ish word of [`ASSIGNMENT_NAMES`]
/// (`GEMINI_API_KEY`, `GITHUB_PERSONAL_ACCESS_TOKEN`: the env block of a CLI's
/// `settings.json`, . The names the export reads come with
/// [`keyed_secrets`](crate::core::baseline::export_secrets::keyed_secrets).
fn is_credential_key(key: &str) -> bool {
    ASSIGNMENT_TAILS
        .as_ref()
        .is_some_and(|tails| ends_with_secret_word(key.as_bytes(), tails))
}

/// Runs `redact` on `input`, one JSON string at a time when `input` is a JSON
/// document (an object or an array), on the whole text otherwise.
///
/// The text patterns read a string's *encoded* form, where a value is followed
/// by a backslash and a quote: a value class that takes the backslash for a
/// secret character leaves the closing quote unescaped and the document no
/// longer parses . Here each string is decoded, redacted as the text
/// it holds, and written back encoded, so a pattern never reads the escapes
/// around a secret. A string `redact` leaves alone keeps its original bytes,
/// as does everything between the strings.
///
/// An object key keeps its exact bytes when no secret pattern matches anywhere
/// in it, so a key that merely looks like an assignment (`mode=fast`) is never
/// renamed. When a pattern does match (a map keyed by `Bearer <token>` or
/// `see token=abc here`), the key is redacted like a string value: decoded,
/// redacted, re-encoded, and the document stays valid. Text that is not a JSON
/// document as a whole (NDJSON, an excerpt cut mid-document) takes `redact`
/// as it is: its patterns keep the escapes around a value themselves.
fn redact_json_aware(input: &str, redact: impl Fn(&str) -> (String, usize)) -> (String, usize) {
    redact_json_aware_with(input, redact, &|_, _, _| true)
}

/// [`redact_json_aware`], where `masks_value(name, value, export)` decides
/// whether a value read under a credential's name is masked whatever it holds
/// (`true` for the callers that mask every such value; stored agent output
/// keeps a placeholder, and the known-shape pass never masks by key). The
/// names come from the text patterns ([`is_credential_key`], the value's own
/// key) and from the export's rules, every occurrence of a key included
/// ([`keyed_secrets`]). A document nested deeper than a parse reads
/// has every string masked.
fn redact_json_aware_with(
    input: &str,
    redact: impl Fn(&str) -> (String, usize),
    masks_value: MasksValue<'_>,
) -> (String, usize) {
    match read_json(input) {
        JsonText::NotJson => redact(input),
        JsonText::TooDeep => mask_every_string(input),
        JsonText::Document(tree, tokens) => {
            let keys = private_key_scalars(&tree);
            render_document(
                input,
                &tree,
                &tokens,
                &keys.masked,
                false,
                &redact,
                masks_value,
            )
        }
    }
}

/// `text` (a JSON document read into `tree` and `tokens`) with its secrets
/// masked: a string of a private key (`key_masked`, rule A), every string when
/// `all` (a key split over the documents of a stream), a value named as a
/// secret, and what `redact` finds in each string, decoded. A string left alone
/// keeps its bytes; a masked number becomes the marker string.
fn render_document(
    text: &str,
    tree: &JsonTree,
    tokens: &[(Range<usize>, JsonToken)],
    key_masked: &[bool],
    all: bool,
    redact: &dyn Fn(&str) -> (String, usize),
    masks_value: MasksValue<'_>,
) -> (String, usize) {
    const MASK: &str = "***REDACTED***";
    let keyed = crate::core::baseline::export_secrets::keyed_secrets(tree);
    let (mut out, mut count, mut copied) = (String::new(), 0usize, 0usize);
    let masked = |value: &str| (MASK.to_owned(), usize::from(value != MASK));
    let mut last_key: Option<&str> = None;
    for (range, token) in tokens {
        let (clean, changed) = match token {
            JsonToken::Key(key) => {
                last_key = Some(key.as_str());
                redact(key)
            }
            JsonToken::Scalar { index, keyed: own } => {
                // A key names the value right after it only (§7: read once).
                let own_key = last_key.take().filter(|_| *own);
                // The export's reading first: under its names only an explicit
                // placeholder stays (Y-G).
                let name = keyed[*index]
                    .as_deref()
                    .map(|key| (key.name(), true))
                    .or_else(|| {
                        own_key
                            .filter(|key| is_credential_key(key))
                            .map(|key| (key, false))
                    });
                match &tree.scalars[*index] {
                    JsonScalar::Str(value) => {
                        if all
                            || key_masked[*index]
                            || name.is_some_and(|(name, export)| {
                                !value.is_empty()
                                    && !crate::core::baseline::export_secrets::working_directory(
                                        name, value,
                                    )
                                    && masks_value(name, value, export)
                            })
                        {
                            masked(value)
                        } else {
                            redact(value)
                        }
                    }
                    // `{"password": 123456}`: masked by the export's names only.
                    JsonScalar::Number(number) => match keyed[*index].as_deref() {
                        Some(key) if masks_value(key.name(), number, true) => (MASK.to_owned(), 1),
                        _ => (String::new(), 0),
                    },
                    JsonScalar::Other => (String::new(), 0),
                }
            }
        };
        if changed > 0 {
            out.push_str(&text[copied..range.start]);
            out.push_str(&encode_json_string(&clean));
            copied = range.end;
            count = count.saturating_add(changed);
        }
    }
    if count == 0 {
        return (text.to_owned(), 0);
    }
    out.push_str(&text[copied..]);
    (out, count)
}

/// A JSON text nested deeper than a parse reads: none of its values
/// can be read by name, so every string of it is masked, keys included, and
/// every number (Y-D: `{"password": 123456}` under 129 levels). The text is
/// valid JSON: outside a string, a `-` or a digit opens a number.
fn mask_every_string(text: &str) -> (String, usize) {
    const MASK: &str = "\"***REDACTED***\"";
    let bytes = text.as_bytes();
    let (mut out, mut count, mut copied, mut index) =
        (String::with_capacity(text.len()), 0usize, 0usize, 0usize);
    while index < bytes.len() {
        if bytes[index] == b'-' || bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && matches!(bytes[index], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
            {
                index += 1;
            }
            out.push_str(&text[copied..start]);
            out.push_str(MASK);
            copied = index;
            count += 1;
            continue;
        }
        if bytes[index] != b'"' {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        while index < bytes.len() && bytes[index] != b'"' {
            index += if bytes[index] == b'\\' { 2 } else { 1 };
        }
        index = (index + 1).min(bytes.len());
        if text.get(start..index) != Some(MASK) {
            out.push_str(&text[copied..start]);
            out.push_str(MASK);
            copied = index;
            count += 1;
        }
    }
    if count == 0 {
        return (text.to_owned(), 0);
    }
    out.push_str(&text[copied..]);
    (out, count)
}

// ── JSON read as written (rule A) ────────────────────────────────────────

/// A scalar of a JSON value: a string (decoded), a number (as written), or
/// `true`, `false`, `null`.
pub(crate) enum JsonScalar {
    Str(String),
    Number(String),
    Other,
}

/// A JSON value as written: every member in order, a key written twice
/// included (a parse keeps the last one only, and the first may be the
/// secret). Scalars are numbered in document order; a container knows the
/// range of the scalars below it.
pub(crate) enum JsonNode {
    Scalar(usize),
    Array(Vec<JsonNode>, Range<usize>),
    Object(Vec<(String, JsonNode)>, Range<usize>),
}

impl JsonNode {
    fn scalars(&self) -> Range<usize> {
        match self {
            JsonNode::Scalar(index) => *index..*index + 1,
            JsonNode::Array(_, range) | JsonNode::Object(_, range) => range.clone(),
        }
    }

    fn children(&self) -> usize {
        match self {
            JsonNode::Scalar(_) => 0,
            JsonNode::Array(items, _) => items.len(),
            JsonNode::Object(members, _) => members.len(),
        }
    }

    fn child(&self, index: usize) -> Option<&JsonNode> {
        match self {
            JsonNode::Scalar(_) => None,
            JsonNode::Array(items, _) => items.get(index),
            JsonNode::Object(members, _) => members.get(index).map(|(_, node)| node),
        }
    }
}

/// A JSON value and its scalars, in document order.
pub(crate) struct JsonTree {
    pub(crate) root: JsonNode,
    pub(crate) scalars: Vec<JsonScalar>,
}

impl JsonTree {
    /// A parsed value, read in the order its maps iterate (sorted: a value
    /// read back from storage keeps no other order).
    pub(crate) fn from_value(value: &serde_json::Value) -> Self {
        let mut scalars = Vec::new();
        let root = node_of(value, &mut scalars);
        JsonTree { root, scalars }
    }
}

fn node_of(value: &serde_json::Value, scalars: &mut Vec<JsonScalar>) -> JsonNode {
    use serde_json::Value;
    let start = scalars.len();
    match value {
        Value::Array(items) => {
            let items = items.iter().map(|item| node_of(item, scalars)).collect();
            JsonNode::Array(items, start..scalars.len())
        }
        Value::Object(map) => {
            let members = map
                .iter()
                .map(|(key, item)| (key.clone(), node_of(item, scalars)))
                .collect();
            JsonNode::Object(members, start..scalars.len())
        }
        scalar => {
            scalars.push(match scalar {
                Value::String(text) => JsonScalar::Str(text.clone()),
                Value::Number(number) => JsonScalar::Number(number.to_string()),
                _ => JsonScalar::Other,
            });
            JsonNode::Scalar(start)
        }
    }
}

/// A string or a scalar of a JSON text, at the bytes of its token.
pub(crate) enum JsonToken {
    /// An object key, decoded.
    Key(String),
    /// Scalar `index`; `keyed` when it is the value of the key just before.
    Scalar { index: usize, keyed: bool },
}

/// What a text holds as JSON.
pub(crate) enum JsonText {
    /// An object or an array, read as written, with its tokens.
    Document(JsonTree, Vec<(Range<usize>, JsonToken)>),
    /// Valid, but nested deeper than a parse reads (128 levels).
    TooDeep,
    NotJson,
}

/// `text` as JSON, whitespace around it aside: an object or an array only.
pub(crate) fn read_json(text: &str) -> JsonText {
    if !text.trim_start().starts_with(['{', '[']) {
        return JsonText::NotJson;
    }
    match serde_json::from_str::<serde::de::IgnoredAny>(text) {
        // `IgnoredAny` skips without a depth bound; the reader below recurses.
        Ok(_) if nesting_depth(text) > JSON_MAX_DEPTH => JsonText::TooDeep,
        Ok(_) => {
            let mut reader = JsonReader {
                text,
                at: 0,
                scalars: Vec::new(),
                tokens: Vec::new(),
            };
            let root = reader.value(false);
            JsonText::Document(
                JsonTree {
                    root,
                    scalars: reader.scalars,
                },
                reader.tokens,
            )
        }
        Err(error) if error.to_string().contains("recursion limit exceeded") => JsonText::TooDeep,
        Err(_) => JsonText::NotJson,
    }
}

/// The nesting `serde_json` reads into a value (its recursion limit).
const JSON_MAX_DEPTH: usize = 128;

/// How deep the arrays and objects of a valid JSON text nest, in one pass.
fn nesting_depth(text: &str) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    let (mut string, mut escaped) = (false, false);
    for byte in text.bytes() {
        if string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Reads a JSON text already checked valid by `serde_json` and no deeper than
/// [`JSON_MAX_DEPTH`], keeping every member and the bytes of each token.
struct JsonReader<'a> {
    text: &'a str,
    at: usize,
    scalars: Vec<JsonScalar>,
    tokens: Vec<(Range<usize>, JsonToken)>,
}

impl JsonReader<'_> {
    /// The byte read next; `\0` past the end, which valid JSON never writes
    /// outside a string.
    fn byte(&self) -> u8 {
        self.text.as_bytes().get(self.at).copied().unwrap_or(b'\0')
    }

    fn space(&mut self) {
        while matches!(self.byte(), b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
    }

    fn string(&mut self) -> (Range<usize>, String) {
        let bytes = self.text.as_bytes();
        let start = self.at;
        self.at += 1;
        while self.at < bytes.len() && bytes[self.at] != b'"' {
            self.at += if bytes[self.at] == b'\\' { 2 } else { 1 };
        }
        self.at = (self.at + 1).min(bytes.len());
        let token = &self.text[start..self.at];
        // Y-H: a lone surrogate (`\ud800`) fails the strict decoding; the
        // value is still read, and judged by its name.
        let decoded =
            serde_json::from_str::<String>(token).unwrap_or_else(|_| decode_json_lossy(token));
        (start..self.at, decoded)
    }

    fn scalar(&mut self, range: Range<usize>, scalar: JsonScalar, keyed: bool) -> JsonNode {
        let index = self.scalars.len();
        self.scalars.push(scalar);
        self.tokens
            .push((range, JsonToken::Scalar { index, keyed }));
        JsonNode::Scalar(index)
    }

    fn value(&mut self, keyed: bool) -> JsonNode {
        self.space();
        let start = self.scalars.len();
        match self.byte() {
            b'{' => {
                self.at += 1;
                let mut members = Vec::new();
                loop {
                    self.space();
                    match self.byte() {
                        b'"' => {
                            let (range, key) = self.string();
                            self.tokens.push((range, JsonToken::Key(key.clone())));
                            self.space();
                            self.at += 1;
                            let node = self.value(true);
                            members.push((key, node));
                        }
                        b',' => self.at += 1,
                        _ => {
                            self.at += 1;
                            break;
                        }
                    }
                }
                JsonNode::Object(members, start..self.scalars.len())
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.space();
                    match self.byte() {
                        b']' | b'\0' => {
                            self.at += 1;
                            break;
                        }
                        b',' => self.at += 1,
                        _ => items.push(self.value(false)),
                    }
                }
                JsonNode::Array(items, start..self.scalars.len())
            }
            b'"' => {
                let (range, text) = self.string();
                self.scalar(range, JsonScalar::Str(text), keyed)
            }
            _ => {
                let begin = self.at;
                while !matches!(
                    self.byte(),
                    b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r' | b'\0'
                ) {
                    self.at += 1;
                }
                // Never stuck on a byte no branch reads.
                self.at = self.at.max(begin + 1).min(self.text.len());
                let word = self.text.get(begin..self.at).unwrap_or_default();
                let scalar = if word.starts_with(|c: char| c == '-' || c.is_ascii_digit()) {
                    JsonScalar::Number(word.to_owned())
                } else {
                    JsonScalar::Other
                };
                self.scalar(begin..self.at, scalar, keyed)
            }
        }
    }
}

/// A JSON string token decoded with each escape that names no character (a
/// lone surrogate) read as U+FFFD, in one pass.
fn decode_json_lossy(token: &str) -> String {
    let inner = token.strip_prefix('"').unwrap_or(token);
    let mut rest = inner.strip_suffix('"').unwrap_or(inner);
    let hex = |text: &str| {
        text.get(..4)
            .filter(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
    };
    let mut out = String::with_capacity(rest.len());
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let Some(escape) = rest.chars().next() else {
            break;
        };
        rest = &rest[escape.len_utf8()..];
        match escape {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'u' => {
                let Some(unit) = hex(rest) else {
                    out.push(char::REPLACEMENT_CHARACTER);
                    continue;
                };
                rest = &rest[4..];
                let low = rest.strip_prefix("\\u").and_then(hex).filter(|low| {
                    (0xD800..0xDC00).contains(&unit) && (0xDC00..0xE000).contains(low)
                });
                let code = match low {
                    Some(low) => {
                        rest = &rest[6..];
                        0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
                    }
                    None => unit,
                };
                out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            other => out.push(other),
        }
    }
    out.push_str(rest);
    out
}

/// The JSON objects and arrays written in `text`: each maximal one
/// that is valid JSON, by its bytes. One pass matches the brackets outside
/// strings and checks the grammar of each container as it goes, so a container
/// that is no JSON (`{0} items`, `if (a) { b }`, one cut short) gives way to
/// the valid ones inside it without a second reading. A string cannot cross a
/// line break: one that does is no JSON and ends there.
fn json_spans(text: &str) -> Vec<Range<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Expect {
        /// A key or `}` (object), a value or `]` (array).
        First,
        Key,
        Colon,
        Value,
        Comma,
    }
    struct Open {
        object: bool,
        start: usize,
        expect: Expect,
        valid: bool,
        /// The valid containers found inside, while this one may still be.
        inner: Vec<Range<usize>>,
    }
    let bytes = text.as_bytes();
    let mut spans: Vec<Range<usize>> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let (mut objects, mut arrays) = (0usize, 0usize);
    // A container closed: valid, it replaces what was found inside it; not,
    // what was found inside it is final, and so is its parent's invalidity.
    let mut finish = |open: Open, end: usize, valid: bool, stack: &mut Vec<Open>| {
        let parent = stack.last_mut();
        match (valid, parent) {
            (true, Some(parent)) => parent.inner.push(open.start..end),
            (true, None) => spans.push(open.start..end),
            (false, parent) => {
                spans.extend(open.inner);
                if let Some(parent) = parent {
                    parent.valid = false;
                }
            }
        }
    };
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        let Some(top) = stack.last_mut() else {
            if matches!(byte, b'{' | b'[') {
                let object = byte == b'{';
                *(if object { &mut objects } else { &mut arrays }) += 1;
                stack.push(Open {
                    object,
                    start: index,
                    expect: Expect::First,
                    valid: true,
                    inner: Vec::new(),
                });
            }
            index += 1;
            continue;
        };
        let value_here = matches!(
            (top.object, top.expect),
            (_, Expect::Value) | (false, Expect::First)
        );
        match byte {
            b' ' | b'\t' | b'\n' | b'\r' => index += 1,
            b'"' => {
                let (end, ok) = json_string_end(bytes, index);
                index = end;
                top.valid &= ok;
                match (top.object, top.expect) {
                    (true, Expect::First | Expect::Key) => top.expect = Expect::Colon,
                    _ if value_here => top.expect = Expect::Comma,
                    _ => top.valid = false,
                }
            }
            b'{' | b'[' => {
                top.valid &= value_here;
                top.expect = Expect::Comma;
                let object = byte == b'{';
                *(if object { &mut objects } else { &mut arrays }) += 1;
                stack.push(Open {
                    object,
                    start: index,
                    expect: Expect::First,
                    valid: true,
                    inner: Vec::new(),
                });
                index += 1;
            }
            b'}' | b']' => {
                let object = byte == b'}';
                index += 1;
                if (object && objects == 0) || (!object && arrays == 0) {
                    // A closer nothing opened: prose.
                    top.valid = false;
                    continue;
                }
                // Whatever opened since the matching opener was never closed.
                while let Some(open) = stack.pop() {
                    *(if open.object {
                        &mut objects
                    } else {
                        &mut arrays
                    }) -= 1;
                    if open.object == object {
                        let valid =
                            open.valid && matches!(open.expect, Expect::First | Expect::Comma);
                        finish(open, index, valid, &mut stack);
                        break;
                    }
                    finish(open, index, false, &mut stack);
                }
            }
            b':' => {
                if top.object && top.expect == Expect::Colon {
                    top.expect = Expect::Value;
                } else {
                    top.valid = false;
                }
                index += 1;
            }
            b',' => {
                if top.expect == Expect::Comma {
                    top.expect = if top.object {
                        Expect::Key
                    } else {
                        Expect::Value
                    };
                } else {
                    top.valid = false;
                }
                index += 1;
            }
            _ => {
                let start = index;
                while index < bytes.len()
                    && !matches!(
                        bytes[index],
                        b',' | b':'
                            | b'{'
                            | b'}'
                            | b'['
                            | b']'
                            | b'"'
                            | b' '
                            | b'\t'
                            | b'\n'
                            | b'\r'
                    )
                {
                    index += 1;
                }
                top.valid &= value_here && json_scalar_word(&bytes[start..index]);
                top.expect = Expect::Comma;
            }
        }
    }
    while let Some(open) = stack.pop() {
        finish(open, bytes.len(), false, &mut stack);
    }
    spans.sort_by_key(|span| span.start);
    spans
}

/// The end of the JSON string opening at `start`, and whether it is valid: a
/// known escape, no control character. A raw line break ends it, invalid.
fn json_string_end(bytes: &[u8], start: usize) -> (usize, bool) {
    let (mut index, mut ok) = (start + 1, true);
    while index < bytes.len() {
        match bytes[index] {
            b'"' => return (index + 1, ok),
            b'\n' => return (index, false),
            b'\\' => match bytes.get(index + 1) {
                Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => index += 2,
                Some(b'u') => {
                    ok &= bytes
                        .get(index + 2..index + 6)
                        .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit));
                    index += 2;
                }
                _ => {
                    ok = false;
                    index += 1;
                }
            },
            byte => {
                ok &= byte >= 0x20;
                index += 1;
            }
        }
    }
    (bytes.len(), false)
}

/// A JSON number or literal (`true`, `false`, `null`).
fn json_scalar_word(word: &[u8]) -> bool {
    if matches!(word, b"true" | b"false" | b"null") {
        return true;
    }
    let digits = |at: &mut usize| {
        let from = *at;
        while word.get(*at).is_some_and(u8::is_ascii_digit) {
            *at += 1;
        }
        *at > from
    };
    let mut at = usize::from(word.first() == Some(&b'-'));
    match word.get(at) {
        Some(b'0') => at += 1,
        Some(b'1'..=b'9') => {
            digits(&mut at);
        }
        _ => return false,
    }
    if word.get(at) == Some(&b'.') {
        at += 1;
        if !digits(&mut at) {
            return false;
        }
    }
    if matches!(word.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(word.get(at), Some(b'+' | b'-')) {
            at += 1;
        }
        if !digits(&mut at) {
            return false;
        }
    }
    at == word.len()
}

/// A BEGIN or END line of a private key, with its label.
static PRIVATE_KEY_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----(BEGIN|END) ((?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?)-----")
        .expect("a valid pattern")
});

/// Rule A over the strings of one JSON value, whatever order its
/// members are stored in: a private key's BEGIN and its END mask every string
/// of the smallest container holding both (the string itself when it holds
/// both). A BEGIN with no END in the value masks every string from it to the
/// next BEGIN, or to the end of the value. An END written before its BEGIN
/// (`"footer"` sorts before `"header"`) pairs with it all the same.
pub(crate) struct KeyMasks {
    /// The scalars masked, by index (strings only are masked).
    pub(crate) masked: Vec<bool>,
    /// The label of a BEGIN still open at the end of the value.
    opens: Option<String>,
    /// The label of an END no BEGIN of the value took.
    closes: Option<String>,
    has_begin: bool,
}

impl KeyMasks {
    /// A document too deep to read: every string is masked anyway, and a BEGIN
    /// in it ends a key opened before it.
    fn deep(text: &str) -> Self {
        KeyMasks {
            masked: Vec::new(),
            opens: None,
            closes: None,
            has_begin: text.contains("PRIVATE KEY")
                && PRIVATE_KEY_LINE
                    .captures_iter(text)
                    .any(|line| &line[1] == "BEGIN"),
        }
    }
}

pub(crate) fn private_key_scalars(tree: &JsonTree) -> KeyMasks {
    let count = tree.scalars.len();
    let mut events: Vec<(usize, bool, String)> = Vec::new();
    for (index, scalar) in tree.scalars.iter().enumerate() {
        if let JsonScalar::Str(text) = scalar {
            if text.contains("PRIVATE KEY") {
                for line in PRIVATE_KEY_LINE.captures_iter(text) {
                    events.push((index, &line[1] == "BEGIN", line[2].to_owned()));
                }
            }
        }
    }
    let mut delta = vec![0i64; count + 1];
    let mut mark = |range: Range<usize>| {
        if range.start < range.end {
            delta[range.start] += 1;
            delta[range.end] -= 1;
        }
    };
    let has_begin = events.iter().any(|(_, begin, _)| *begin);
    // In document order: a BEGIN pairs with the next END of its label unless
    // another BEGIN comes first.
    let mut open: Option<(String, usize)> = None;
    let mut unterminated: Vec<(String, usize, usize)> = Vec::new();
    let mut unmatched: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, begin, label) in events {
        if begin {
            if let Some((label, from)) = open.take() {
                unterminated.push((label, from, index));
            }
            open = Some((label, index));
        } else {
            match open.take() {
                Some((open_label, from)) if open_label == label => {
                    mark(smallest_container(&tree.root, from, index));
                }
                other => {
                    open = other;
                    unmatched.entry(label).or_default().push(index);
                }
            }
        }
    }
    let last = open.map(|(label, from)| (label, from, count));
    let last_from = last.as_ref().map(|(_, from, _)| *from);
    // Then whatever is left pairs by label, in any order.
    let mut opens = None;
    for (label, from, stop) in unterminated.into_iter().chain(last) {
        match unmatched.get_mut(&label).and_then(Vec::pop) {
            Some(end) => mark(smallest_container(&tree.root, from, end)),
            None => {
                mark(from..stop.max(from + 1));
                if Some(from) == last_from {
                    opens = Some(label);
                }
            }
        }
    }
    // An END that no BEGIN of this root opens (a BEGIN line split over two
    // strings, a BEGIN in an earlier record): every string up to it.
    if let Some(&end) = unmatched.values().flatten().max() {
        mark(0..end + 1);
    }
    let closes = unmatched
        .into_iter()
        .find(|(_, ends)| !ends.is_empty())
        .map(|(label, _)| label);
    let mut depth = 0i64;
    let masked = (0..count)
        .map(|index| {
            depth += delta[index];
            depth > 0 && matches!(tree.scalars[index], JsonScalar::Str(_))
        })
        .collect();
    KeyMasks {
        masked,
        opens,
        closes,
        has_begin,
    }
}

/// The scalars of the smallest container of `root` holding scalars `a` and `b`.
fn smallest_container(root: &JsonNode, a: usize, b: usize) -> Range<usize> {
    let (low, high) = (a.min(b), a.max(b));
    if low == high {
        return low..low + 1;
    }
    let mut node = root;
    loop {
        // The children's scalars are in order: the one holding `low` is found
        // by halves.
        let (mut left, mut right) = (0usize, node.children());
        while left < right {
            let middle = (left + right) / 2;
            match node.child(middle) {
                Some(child) if child.scalars().end <= low => left = middle + 1,
                _ => right = middle,
            }
        }
        match node.child(left) {
            Some(child)
                if child.scalars().start <= low
                    && high < child.scalars().end
                    && !matches!(child, JsonNode::Scalar(_)) =>
            {
                node = child;
            }
            _ => return node.scalars(),
        }
    }
}

/// How a part of a text takes part in a private key that runs across the
/// documents of a stream ([`stream_keys`]).
#[derive(Default)]
struct StreamKeys {
    /// The label of a BEGIN whose END this part does not hold.
    opens: Option<String>,
    /// The label of an END whose BEGIN this part does not hold, and where the
    /// END line ends (text).
    closes: Option<(String, usize)>,
    /// Where the first BEGIN of this part is (text), or `Some(0)` (document).
    first_begin: Option<usize>,
    document: bool,
}

impl StreamKeys {
    fn of_document(keys: &KeyMasks) -> Self {
        StreamKeys {
            opens: keys.opens.clone(),
            closes: keys.closes.clone().map(|label| (label, 0)),
            first_begin: keys.has_begin.then_some(0),
            document: true,
        }
    }

    /// As [`mask_private_keys`] reads a text: a BEGIN runs to its END.
    fn of_text(text: &str) -> Self {
        let mut keys = StreamKeys::default();
        if !text.contains("PRIVATE KEY") {
            return keys;
        }
        let mut open: Option<String> = None;
        for line in PRIVATE_KEY_LINE.captures_iter(text) {
            let (Some(all), label) = (line.get(0), line[2].to_owned()) else {
                continue;
            };
            if &line[1] == "BEGIN" {
                keys.first_begin.get_or_insert(all.start());
                open = Some(label);
            } else if open.as_ref() == Some(&label) {
                open = None;
            } else if open.is_none() && keys.first_begin.is_none() && keys.closes.is_none() {
                keys.closes = Some((label, all.end()));
            }
        }
        keys.opens = open;
        keys
    }
}

/// How much of a part a key running across parts masks.
#[derive(Clone, Copy, PartialEq)]
enum Cover {
    None,
    All,
    /// A text up to this byte.
    Upto(usize),
}

/// Rule A over a stream of documents and the text between them:
/// a BEGIN left open by one part and the END that closes it in a later part
/// mask every part from the one to the other, whole (the stream is the
/// container), the text after that END aside. A BEGIN never closed masks every
/// part after it up to the next BEGIN, or to the end. An END no BEGIN of the
/// stream opens (a log tail) masks every earlier record since the last key,
/// as in one document (Y-E), and a text up to that END.
fn stream_keys(parts: &[StreamKeys]) -> Vec<Cover> {
    let mut covered = vec![Cover::None; parts.len()];
    let mut open: Option<(&str, usize)> = None;
    // The first part after the last key of the stream.
    let mut since = 0usize;
    for (index, part) in parts.iter().enumerate() {
        if let (None, Some((_, at))) = (open, &part.closes) {
            for (cover, earlier) in covered[since..index].iter_mut().zip(&parts[since..index]) {
                if earlier.document {
                    *cover = Cover::All;
                }
            }
            if !part.document {
                covered[index] = Cover::Upto(*at);
            }
            since = index + 1;
        } else if let Some((label, from)) = open {
            let closes = part
                .closes
                .as_ref()
                .filter(|(end, _)| end == label)
                .map(|(_, at)| *at);
            if closes.is_some() || part.first_begin.is_some() {
                for cover in &mut covered[from + 1..index] {
                    *cover = Cover::All;
                }
                covered[index] = match (closes, part.first_begin) {
                    (Some(0), _) => Cover::All,
                    (Some(at), _) => Cover::Upto(at),
                    (None, Some(at)) if at > 0 => Cover::Upto(at),
                    _ => Cover::None,
                };
                // A document that opened the key is in the container; a text
                // is masked from its BEGIN by the text pass.
                if closes.is_some() && parts[from].document {
                    covered[from] = Cover::All;
                }
                open = None;
                since = index + 1;
            }
        }
        if part.first_begin.is_some() {
            since = index + 1;
        }
        if let Some(label) = &part.opens {
            open = Some((label, index));
        }
    }
    if let Some((_, from)) = open {
        for cover in &mut covered[from + 1..] {
            *cover = Cover::All;
        }
    }
    covered
}

/// Each private key of `text` masked from its BEGIN line through its own END
/// line, whatever lies between (quotes, `--`, lines). A block with no END
/// before the next `-----BEGIN` (or the end of the text) runs up to there. The
/// END is looked for only up to that next BEGIN, so each part of the text is
/// read once (R1: a `grep` listing thousands of BEGIN lines).
fn mask_private_keys(text: &str) -> (String, usize) {
    static HEADER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(PRIVATE_KEY_HEADER).expect("a valid pattern"));
    let (mut out, mut copied, mut count) = (String::with_capacity(text.len()), 0usize, 0usize);
    while let Some(header) = HEADER.captures_at(text, copied) {
        let (Some(all), Some(label)) = (header.get(0), header.get(1)) else {
            break;
        };
        let after = all.end();
        let next = text[after..]
            .find("-----BEGIN ")
            .map_or(text.len(), |at| after + at);
        let end_line = format!("-----END {}-----", label.as_str());
        let stop = text[after..next]
            .find(&end_line)
            .map_or(next, |at| after + at + end_line.len());
        out.push_str(&text[copied..all.start()]);
        out.push_str("***REDACTED***");
        copied = stop;
        count += 1;
    }
    if count == 0 {
        return (text.to_owned(), 0);
    }
    out.push_str(&text[copied..]);
    (out, count)
}

fn encode_json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"***REDACTED***\"".to_string())
}

/// a secret field as `Debug` prints it: `"***REDACTED***"` in place
/// of a value (an empty one stays `""`, so "cleared" still reads apart from
/// "set"), `None` and `Some(…)` kept, a map's keys kept and its values masked,
/// a list's length kept and each item masked.
/// Used by [`debug_without_secrets!`](crate::debug_without_secrets).
pub struct Masked<'a, T: ?Sized>(pub &'a T);

/// A value [`Masked`] knows how to print without its secret.
pub trait MaskedDebug {
    fn fmt_masked(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result;
}

impl MaskedDebug for String {
    fn fmt_masked(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.is_empty() {
            "\"\""
        } else {
            "\"***REDACTED***\""
        })
    }
}

impl<T: MaskedDebug> MaskedDebug for Option<T> {
    fn fmt_masked(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            None => f.write_str("None"),
            Some(value) => f.debug_tuple("Some").field(&Masked(value)).finish(),
        }
    }
}

impl<K: std::fmt::Debug, V: MaskedDebug, S> MaskedDebug for std::collections::HashMap<K, V, S> {
    fn fmt_masked(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.iter().map(|(key, value)| (key, Masked(value))))
            .finish()
    }
}

impl<K: std::fmt::Debug, V: MaskedDebug> MaskedDebug for std::collections::BTreeMap<K, V> {
    fn fmt_masked(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map()
            .entries(self.iter().map(|(key, value)| (key, Masked(value))))
            .finish()
    }
}

impl<T: MaskedDebug> MaskedDebug for Vec<T> {
    fn fmt_masked(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter().map(Masked)).finish()
    }
}

impl<T: ?Sized + MaskedDebug> std::fmt::Debug for Masked<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt_masked(f)
    }
}
/// What a TOML parse error says, fit for a log, a notice or an API response:
/// the kind of problem and its line and column, never the source excerpt that
/// `toml::de::Error`'s `Display` prints (the whole offending line, which may be
/// a key or a credential), nor a key name or a value (a serde message such as
/// `invalid type: string "sk-…"` carries one). `text` is the source the error
/// was raised on, used only to turn the byte span into a line and column.
pub fn toml_error_summary(text: &str, error: &toml::de::Error) -> String {
    let message = error.message();
    let kind = if message.starts_with("invalid type") || message.starts_with("invalid value") {
        "a value of the wrong type"
    } else if message.starts_with("missing field") {
        "a missing required setting"
    } else if message.starts_with("unknown field") || message.starts_with("unknown variant") {
        "an unknown setting or value"
    } else {
        "invalid TOML"
    };
    match error.span() {
        Some(span) => {
            let at = span.start.min(text.len());
            let before = &text.as_bytes()[..at];
            let line = before.iter().filter(|b| **b == b'\n').count() + 1;
            let column = before.iter().rev().take_while(|b| **b != b'\n').count() + 1;
            format!("{kind} at line {line}, column {column}")
        }
        None => kind.to_string(),
    }
}
