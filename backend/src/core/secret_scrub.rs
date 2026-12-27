//! Scrubbing by value: every credential a call resolved, in every wire form
//! it may come back in, is replaced before any text leaves the call (step
//! output, summaries, errors, logs).
//!
//! Name-based redaction (`core::redact`) cannot see a secret placed in a
//! harmless slot (`?q=${ENV.API_KEY}`) or echoed bare by a server; this can.
//! It cannot help with text stored before it existed: history only gets the
//! heuristics. Known limits: an endpoint that transforms what it echoes
//! (another encoding, a split, a cipher) defeats any finite list of forms,
//! and a secret under [`MIN_ANYWHERE_LEN`] glued inside another token is not
//! masked.

use base64::Engine as _;

/// Secrets shorter than this are replaced only as whole tokens, so a short
/// PIN does not mangle every number or word that contains it.
pub const MIN_ANYWHERE_LEN: usize = 8;

const MASK: &str = "***";

/// Every marker the stored-text reading writes in place of what it hides
/// (`crate::core::redact`), longest first: [`MASK`] last, as the others hold
/// it. A test reads `redact.rs` for any marker missing here.
const READING_MARKERS: [&str; 3] = ["***REDACTED-JWT***", "***REDACTED***", MASK];

/// The work one [`SecretSet::scrub_with`] may spend, in steps (see
/// [`Work`]). The reading is linear in the text and its known values, so
/// only a text far beyond any description a person writes reaches it; past
/// it, the text is not read at all: a reader who is not the person is not
/// shown it (KT-2343).
pub const SCRUB_WORK_BUDGET: usize = 1 << 25;

/// The longest text [`SecretSet::scrub_with`] reads: past it, the text is
/// not read at all, as past [`SCRUB_WORK_BUDGET`]. The reading itself costs
/// up to about 6 µs a byte (a text of assignments), so under a second here.
/// Every read of a description by an agent or a model is capped so, a plugin
/// with no values included; a person reads and saves it whole.
pub const SCRUB_MAX_BYTES: usize = 128 * 1024;

/// The steps one [`SecretSet::scrub_with`] spent: a byte read, indexed or
/// compared, a place looked at, a match, a byte of a form built.
struct Work {
    spent: usize,
    budget: usize,
}

/// The budget of a [`Work`] is spent.
#[derive(Debug)]
struct Exhausted;

impl Work {
    fn new(budget: usize) -> Self {
        Self { spent: 0, budget }
    }

    fn spend(&mut self, steps: usize) -> Result<(), Exhausted> {
        self.spent = self.spent.saturating_add(steps);
        if self.spent > self.budget {
            return Err(Exhausted);
        }
        Ok(())
    }
}

/// What a form costs to build, per byte of the value it is built from.
const FORM_WORK: usize = 64;

#[derive(Clone, Default)]
pub struct SecretSet {
    /// Every form to replace, longest first at scrub time.
    forms: Vec<String>,
    /// The same forms, to add each once in constant time.
    seen: std::collections::HashSet<String>,
}

/// Counts only: a set printed in a log or a panic shows no value.
impl std::fmt::Debug for SecretSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretSet")
            .field("forms", &self.forms.len())
            .finish()
    }
}

/// The token characters [`SecretSet::scrub_with`] masks with a value they
/// are glued to: what a text appends to a known value is part of it.
fn glued(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._~+=%-".contains(c)
}

/// The scheme a text starts with (`https` of `https://…`), when it has one.
fn scheme_of(value: &str) -> Option<&str> {
    let (scheme, _) = value.split_once("://")?;
    let mut chars = scheme.chars();
    (chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)))
    .then_some(scheme)
}

fn percent_encode(raw: &str, space_as_plus: bool, lower_hex: bool) -> String {
    let mut out = String::with_capacity(raw.len() * 3);
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            b' ' if space_as_plus => out.push('+'),
            _ if lower_hex => out.push_str(&format!("%{byte:02x}")),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What the URL serializer sends for `secret` written raw into a URL,
/// derived from `url` (through `reqwest::Url`) rather than from a list of
/// characters, so a `url` release that escapes another character is followed
/// without a code change:
///
/// - in a path (`https://h/bot{TOKEN}/x` parsed by `Url::parse`): only the
///   path percent-encode set is escaped (`^` -> `%5E` since url 2.5.9, `:`
///   kept). A `?` or `#` in the value ends the path there, the rest is
///   serialised with the query or fragment set: the form is the whole tail.
///   A `/` stays a separator (raw), a `\` becomes `/` (special schemes). The
///   value is probed alone (`http://h/{secret}`) and glued between two
///   letters (`http://h/a{secret}z`), because dot segments are resolved by
///   what surrounds them: `x/..` alone collapses to nothing, glued it is sent
///   as `x/..z`;
/// - in a raw query (`/x?key={KEY}`): the query percent-encode set (`'`
///   escaped, `^` kept), a `#` starting the fragment;
/// - as a query value added by `query_pairs_mut` (form encoding, space as
///   `+`, `*` kept raw);
/// - after a query round trip (`query_pairs()` read back and written again
///   with `query_pairs_mut()`, as `strip_query_keys` does on a cross-origin
///   redirect and link-header pagination does for the next page): written
///   raw, decoded as a form (`+` read as a space) and form-encoded again,
///   `AbC+dEf/ghIJ==` comes back `AbC+dEf%2FghIJ%3D%3D`. A `&` or `=` in
///   the value splits it into pairs: the form is the whole tail;
/// - in a fragment (`/x#{secret}`): the fragment set;
/// - in user info: as the password (`set_password`, `@` and `:` escaped), as
///   the user name (`set_username`), and as the whole user info
///   (`http://{secret}@h/`, its first `:` the separator);
/// - as a host label (`https://{TENANT}.example.com`): see
///   [`host_label_form`], the IDNA form of a non-ASCII value.
///
/// Percent-escaping is per character, so a form of the path, query, fragment
/// and user-info probes is a substring of the URL that holds the value in
/// that slot. It is not when the URL resolves the value's dot segments
/// differently from both probes (a value starting with `../` glued after a
/// segment that is itself a dot segment), nor for a host label: IDNA's
/// Punycode encodes the whole label, so a non-ASCII value glued inside one
/// (`https://api-{TENANT}.example.com`) is sent in a form the value alone
/// does not give; only a value that is a whole label is covered.
///
/// A tab or a newline inside the value is removed by the parser, so every
/// form above follows it; the one limit left is a form that falls under
/// [`MIN_ANYWHERE_LEN`] bytes once they are gone: it is then masked only as
/// a whole token, like any short secret. The floor is kept on purpose: it
/// keeps short generic text out of the masks applied anywhere in a word.
fn url_serialized_forms(secret: &str) -> Vec<String> {
    const BASE: &str = "http://h/";
    let mut forms = Vec::new();
    let between = |text: &str, prefix: &str, suffix: &str| {
        text.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(suffix))
            .map(str::to_string)
    };
    let parsed = |text: String| reqwest::Url::parse(&text).ok();
    let probes = [
        (format!("{BASE}{secret}"), BASE, ""),
        (format!("{BASE}a{secret}z"), "http://h/a", "z"),
        (format!("{BASE}?{secret}"), "http://h/?", ""),
        (format!("{BASE}#{secret}"), "http://h/#", ""),
        (format!("http://{secret}@h/"), "http://", "@h/"),
    ];
    for (text, prefix, suffix) in probes {
        if let Some(url) = parsed(text) {
            forms.extend(between(url.as_str(), prefix, suffix));
        }
    }
    if let Some(mut url) = parsed(BASE.to_string()) {
        url.query_pairs_mut().append_pair("k", secret);
        forms.extend(between(url.as_str(), "http://h/?k=", ""));
    }
    if let Some(mut url) = parsed(format!("{BASE}?k={secret}")) {
        let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        url.query_pairs_mut().clear().extend_pairs(pairs);
        forms.extend(between(url.as_str(), "http://h/?k=", ""));
    }
    if let Some(mut url) = parsed(BASE.to_string()) {
        if url.set_password(Some(secret)).is_ok() {
            forms.extend(url.password().map(str::to_string));
        }
    }
    if let Some(mut url) = parsed(BASE.to_string()) {
        if url.set_username(secret).is_ok() {
            forms.push(url.username().to_string());
        }
    }
    forms.extend(host_label_form(secret));
    forms
}

/// The form the `url` crate sends `secret` in as a host label
/// (`http://{secret}.h/`, the host without its `.h`): a non-ASCII value goes
/// out in its IDNA form (`xn--…`), which no other form matches. Only a value
/// that is a whole label: Punycode encodes the whole label, so a value glued
/// to other text inside one (`api-{TENANT}`) is sent in another form. `None` when
/// it is the ASCII-lowercased value itself (an ordinary ASCII value adds
/// nothing) or the value percent-decoded (`%7B%7D` is sent `{}` in a host:
/// [`SecretSet::add`] registers a decoded value from [`MIN_ANYWHERE_LEN`]
/// bytes, and a shorter one masked as a whole token would break JSON), and
/// when the value does not land whole in the host (a `/`, `?`, `#`, `@` or
/// `:` in it moves part of it to another component).
fn host_label_form(secret: &str) -> Option<String> {
    let url = reqwest::Url::parse(&format!("http://{secret}.h/")).ok()?;
    let whole = url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none();
    let label = url.host_str()?.strip_suffix(".h")?;
    let new = label != secret.to_ascii_lowercase()
        && label != percent_decode(secret).to_ascii_lowercase();
    (whole && !label.is_empty() && new).then(|| label.to_string())
}

/// `form` with the hex digits of its `%XX` escapes in lower case.
fn lower_hex_escapes(form: &str) -> String {
    let mut bytes = form.as_bytes().to_vec();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'%' && bytes[i + 1].is_ascii_hexdigit() && bytes[i + 2].is_ascii_hexdigit()
        {
            bytes[i + 1] = bytes[i + 1].to_ascii_lowercase();
            bytes[i + 2] = bytes[i + 2].to_ascii_lowercase();
            i += 3;
        } else {
            i += 1;
        }
    }
    // Only ASCII hex digits changed: still valid UTF-8.
    String::from_utf8(bytes).unwrap_or_else(|_| form.to_string())
}

/// `%XX` escapes decoded, anything else kept, invalid UTF-8 replaced: the
/// value behind a component `url` hands back serialised (`path_segments()`,
/// `password()`, `query()`), which a server may echo decoded.
pub fn percent_decode(serialized: &str) -> String {
    let bytes = serialized.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(high << 4 | low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Each pair's value as written in `url.query()` (split on `&`, then on the
/// first `=`; an empty value gives nothing): `query_pairs()` hands it back
/// form-decoded (`AbC+dEf` as `AbC dEf`), while a server echoes it as
/// written. A pair with no `=` (`?SecretTokenWithoutEquals`) is a value
/// whole: `query_pairs()` hands it back as a key with an empty value.
pub fn literal_query_values(url: &reqwest::Url) -> Vec<&str> {
    url.query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .map(|pair| pair.split_once('=').map_or(pair, |(_, value)| value))
        .filter(|value| !value.is_empty())
        .collect()
}

/// The bare tokens of `url`'s query (a pair with no `=`, `?AbC+dEf/ghIJkl`)
/// form-decoded, as `query_pairs()` hands them back as keys: a server that
/// reads the query as a form echoes `AbC dEf/ghIJkl` (the `+` read as a
/// space). [`literal_query_values`] gives the token as written and its
/// percent-decoding; this gives the third reading.
///
/// `query_pairs()` skips an empty pair (`&&`) exactly as the filter below
/// does, so the two sequences stay aligned.
pub fn bare_query_tokens(url: &reqwest::Url) -> Vec<String> {
    let literal_pairs = url
        .query()
        .into_iter()
        .flat_map(|query| query.split('&'))
        .filter(|pair| !pair.is_empty());
    literal_pairs
        .zip(url.query_pairs())
        .filter(|(literal, _)| !literal.contains('='))
        .map(|(_, (key, _))| key.into_owned())
        .filter(|key| !key.is_empty())
        .collect()
}

/// Adds the `;`-separated pieces of a query value or a path segment to
/// `set`, each raw and percent-decoded: neither the WHATWG parser nor
/// [`literal_query_values`] splits on `;`, so `token=AbC+dEf/ghIJ==;v=1`
/// (or a path token followed by matrix parameters, `AbCdEf123456;v=1`) gives
/// one value glued to `;v=1`, and a server echoing the token alone was not
/// masked. The first piece is added from `first_min_len` bytes (the rule the
/// caller applies to a value), every later one from [`MIN_ANYWHERE_LEN`]
/// (`v=1` would mask that text wherever it stands). A later piece that is
/// itself `key=value` (`v=1;token=AbCdEf123456`) also adds what follows its
/// first `=`, raw and percent-decoded, from [`MIN_ANYWHERE_LEN`] bytes. A
/// value with no `;` adds nothing.
pub fn add_semicolon_pieces(set: &mut SecretSet, value: &str, first_min_len: usize) {
    if !value.contains(';') {
        return;
    }
    let mut add = |piece: &str, min_len: usize| {
        for form in [piece.to_string(), percent_decode(piece)] {
            if !form.trim().is_empty() && form.trim().len() >= min_len {
                set.add(&form);
            }
        }
    };
    for (index, piece) in value.split(';').enumerate() {
        if index == 0 {
            add(piece, first_min_len);
            continue;
        }
        add(piece, MIN_ANYWHERE_LEN);
        if let Some((_, after)) = piece.split_once('=') {
            add(after, MIN_ANYWHERE_LEN);
        }
    }
}

/// Adds the credentials an `Authorization: Basic …` value carries (scheme
/// matched ASCII case-insensitively, any whitespace after it): the base64
/// token that follows it (up to a space, `,` or `;`: `Basic <b64>, realm=x`),
/// and, decoded, the password and `user:password` (see
/// [`SecretSet::add_basic`]), which a server answering 401 « invalid
/// password … » may echo. Any other value adds nothing. Shared by the API
/// call and the notify step.
pub fn add_basic_authorization(set: &mut SecretSet, value: &str) {
    let Some((scheme, rest)) = value.trim().split_once(char::is_whitespace) else {
        return;
    };
    if !scheme.eq_ignore_ascii_case("basic") {
        return;
    }
    let encoded = rest
        .trim_start()
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .next()
        .unwrap_or_default();
    if encoded.is_empty() {
        return;
    }
    set.add(encoded);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok());
    if let Some((user, password)) = decoded.as_deref().and_then(|d| d.split_once(':')) {
        set.add_basic(user, password);
    }
}

/// Adds a value that may be sent as a credential: the whole value, and what
/// [`add_credential_tokens`] finds in it, positions read.
pub fn add_credential_value(set: &mut SecretSet, value: &str) {
    set.add(value);
    add_credential_tokens(set, value, true);
}

/// Whether a token is shaped like a credential: not a URL, and 8 bytes with
/// a digit and a letter (not a path), or 20 bytes.
pub(crate) fn credential_shaped(token: &str) -> bool {
    let digit = token.chars().any(|c| c.is_ascii_digit());
    let letter = token.chars().any(char::is_alphabetic);
    !token.contains("://")
        && ((token.len() >= 8 && digit && letter && !token.starts_with('/')) || token.len() >= 20)
}

/// Whether a key names a secret (`password=`, `"private_key_id":`,
/// `session=`), or holds a part that does (`sid`, `sig`, `jwt`, `pat`
/// between `_`, `-` or `.`).
fn secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "pass",
        "pwd",
        "secret",
        "token",
        "key",
        "auth",
        "credential",
        "signature",
        "response",
        "nonce",
        "session",
    ]
    .iter()
    .any(|word| key.contains(word))
        || key
            .split(['_', '-', '.'])
            .any(|part| ["sid", "sig", "jwt", "pat"].contains(&part))
}

/// Whether a word names an authentication scheme, the credential following
/// it (`Bearer`, `Basic`, `SSWS`, `AWS4-HMAC-SHA256`), in any case. The
/// signing schemes are listed whole: `hmac-<anything>` is no scheme.
pub fn scheme_word(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    [
        "bearer",
        "basic",
        "token",
        "bot",
        "digest",
        "apikey",
        "api-key",
        "oauth",
        "oauth2",
        "ssws",
        "negotiate",
        "hmac-md5",
        "hmac-sha1",
        "hmac-sha224",
        "hmac-sha256",
        "hmac-sha384",
        "hmac-sha512",
        "aws4-hmac-sha256",
        "acs3-hmac-sha256",
        "tc3-hmac-sha256",
        "eg1-hmac-sha256",
        "sdk-hmac-sha256",
    ]
    .contains(&word.as_str())
}

/// A token read as base64 in any variant, padding stripped, when it is
/// printable text.
fn base64_text(token: &str) -> Option<String> {
    let token = token.trim_end_matches('=');
    [
        base64::engine::general_purpose::STANDARD_NO_PAD,
        base64::engine::general_purpose::URL_SAFE_NO_PAD,
    ]
    .iter()
    .filter_map(|engine| engine.decode(token).ok())
    .filter_map(|bytes| String::from_utf8(bytes).ok())
    .find(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

/// What a decoded credential carries: `user:password` (Basic), a user
/// alone (`key:`), or a token.
fn add_decoded(set: &mut SecretSet, decoded: &str) {
    match decoded.split_once(':') {
        Some((user, password)) if !password.is_empty() => set.add_basic(user, password),
        Some((user, _)) => set.add(user),
        None => set.add(decoded),
    }
}

/// The user info of every `//` authority in a value, read leniently (a
/// JDBC URL, several hosts): the authority runs to the first `/`, `?`, `#`,
/// whitespace or quote, its user info to its last `@`. A password adds
/// itself, decoded, and `user:password`, never the user alone, which is a
/// word (`postgres`); a user with no password is a token from 16 bytes
/// (`https://<token>@host`).
fn add_user_info(set: &mut SecretSet, value: &str) {
    let mut rest = value;
    while let Some(at) = rest.find("//") {
        let after = &rest[at + 2..];
        let end = after
            .find(|c: char| "/?#\"'".contains(c) || c.is_whitespace())
            .unwrap_or(after.len());
        if let Some(sign) = after[..end].rfind('@') {
            let info = &after[..sign];
            match info.split_once(':') {
                Some((user, password)) if !password.is_empty() => {
                    set.add(password);
                    set.add(&percent_decode(password));
                    set.add(&format!("{user}:{password}"));
                }
                _ => {
                    let user = info.split_once(':').map_or(info, |(user, _)| user);
                    if user.len() >= 16 {
                        set.add(user);
                        set.add(&percent_decode(user));
                    }
                }
            }
        }
        rest = after;
    }
}

/// The credentials a value carries, the value itself aside (the rule G4b
/// the round-14 review measured):
/// - `${…}` references and the JSON escapes `\n`, `\r`, `\t`, `\"`, `\'`
///   are separators, and the value is cut on whitespace and `, ; & " ' { }
///   [ ] ( ) < >`;
/// - with `positions`, a token is in a credential's position after a
///   [`scheme_word`] (never a token itself), under a key naming a secret
///   (`password=`, `"private_key_id":`), or after such a `key:` or `key=`
///   standing alone, when it holds 4 bytes and is not a URL; a lone `:`
///   ends a scheme; what follows such a key is never a key itself;
/// - a chunk ending in one `=` names such a key (`password=`, `Token
///   token=`) unless it reads as base64 `user:password`; before a quote
///   opening a value ([`quoted_spans`]) always, else only where no value is
///   expected and when it is no [`padded_token`]; with `positions`, before
///   an opening quote it is that key only, and a credential only if it may
///   be a padded token, and before an empty value it names nothing; before
///   a quote closing a value it is a value; else it may also be a padded
///   token, and any other chunk ending in `=` is one (`Basic <base64>==`);
/// - a token in that position, or shaped like a credential
///   ([`credential_shaped`]), is added, with its edge `-.:_~` trimmed when
///   that leaves 8 bytes;
/// - with `positions`, a token in that position or of 12 bytes, that reads
///   as printable base64 after a scheme or holding a `:`, adds what it
///   decodes to;
/// - a URL's user info adds its password ([`add_user_info`]).
///
/// Without `positions` (the words of a header that names no credential),
/// only the tokens shaped like one and a URL's user info are added.
pub(crate) fn add_credential_tokens(set: &mut SecretSet, value: &str, positions: bool) {
    let cleaned = ["\\n", "\\r", "\\t", "\\\"", "\\'"]
        .iter()
        .fold(without_references(value), |text, escape| {
            text.replace(escape, " ")
        });
    let chunks: Vec<&str> = cleaned
        .split(separator)
        .filter(|chunk| !chunk.is_empty())
        .collect();
    let quotes = quoted_spans(&cleaned);
    let mut after_scheme = false;
    let mut pending = false;
    for (index, chunk) in chunks.iter().enumerate() {
        if *chunk == ":" {
            after_scheme = false;
            continue;
        }
        let end = chunk.as_ptr() as usize - cleaned.as_ptr() as usize + chunk.len();
        let quote = quotes
            .binary_search_by_key(&end, |&(at, _)| at)
            .ok()
            .map(|found| quotes[found].1);
        let opens = matches!(quote, Some(Quote::Opens | Quote::Empty));
        // `key=value`; a chunk ending in `=` only is a token, base64
        // padded. One `=` after a key naming a secret also opens a value,
        // after a scheme too (`Token token=`), unless the chunk decodes to
        // `user:password` (`Basic <base64>=`): before a quote opening a value
        // always (`key="…"`), elsewhere where no value is expected and when
        // the chunk is no padded token.
        let padded = chunk
            .find('=')
            .filter(|&at| chunk[at..].chars().all(|c| c == '='));
        let names_key = padded.is_some_and(|at| {
            at + 1 == chunk.len()
                && secret_key(&chunk[..at])
                && !base64_text(chunk).is_some_and(|text| text.contains(':'))
                && (opens || (!pending && !padded_token(chunk)))
        });
        // Before a quote opening a value, it is that key only, whose name is
        // no credential (`oauth_consumer_key="…"`), unless it may be a padded
        // token too; an empty value opens nothing (`oauth_token=""`).
        if positions && names_key && opens {
            if padded_token(chunk) {
                set.add(chunk);
            }
            pending = quote == Some(Quote::Opens);
            after_scheme = false;
            continue;
        }
        let (key, token) = match chunk.find('=') {
            Some(at) if padded.is_none() => (Some(&chunk[..at]), &chunk[at + 1..]),
            _ => (None, *chunk),
        };
        let token = token.trim_start_matches('=');
        if token.is_empty() {
            pending = false;
            after_scheme = false;
            continue;
        }
        if chunks.get(index + 1) == Some(&":") || (token.ends_with(':') && !token.contains("//")) {
            pending = secret_key(token.trim_end_matches(':'));
            after_scheme = false;
            continue;
        }
        if key.is_none() && scheme_word(token) {
            after_scheme = positions;
            pending = false;
            continue;
        }
        let position = positions
            && (after_scheme || pending || key.is_some_and(secret_key))
            && token.len() >= 4
            && !token.contains("://");
        if position || credential_shaped(token) {
            set.add(token);
            let trimmed = token.trim_matches(|c| "-.:_~".contains(c));
            if trimmed != token && trimmed.len() >= 8 {
                set.add(trimmed);
            }
        }
        if position || (positions && token.len() >= 12) {
            if let Some(decoded) = base64_text(token) {
                if after_scheme || decoded.contains(':') {
                    add_decoded(set, &decoded);
                }
            }
        }
        after_scheme = false;
        // Before the quote closing its value, the chunk is that value.
        pending = names_key && quote != Some(Quote::Closes);
    }
    add_user_info(set, value);
}

/// Whether a chunk ending in one `=` is a padded base64 token, not a key
/// naming a secret: base64 of a whole length, shaped like a credential,
/// whose letters name no credential (`MkEyc2VjcmV0MTI=`, not `token=`,
/// `keyring=` or `oauth2token=`).
fn padded_token(chunk: &str) -> bool {
    let key = &chunk[..chunk.len() - 1];
    chunk.len().is_multiple_of(4)
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
        && credential_shaped(chunk)
        && !credential_part(&key.to_ascii_lowercase())
}

/// How a quote bounds a quoted value.
#[derive(Clone, Copy, PartialEq)]
enum Quote {
    Opens,
    Empty,
    Closes,
}

/// The quotes of `text` that bound a quoted value, by byte offset, in
/// order: a `"` or `'` not glued after a letter or digit (`it's`) opens a
/// value, and the same quote not glued before one closes it; the value is
/// empty when it holds separators only (a `${…}` reference, a space); a
/// quote never closed bounds nothing.
fn quoted_spans(text: &str) -> Vec<(usize, Quote)> {
    let mut quotes = Vec::new();
    let mut open: Option<(usize, char)> = None;
    let mut previous = ' ';
    for (at, c) in text.char_indices() {
        match open {
            Some((start, quote))
                if c == quote && !text[at + 1..].starts_with(char::is_alphanumeric) =>
            {
                let role = if text[start + 1..at].chars().all(separator) {
                    Quote::Empty
                } else {
                    Quote::Opens
                };
                quotes.push((start, role));
                quotes.push((at, Quote::Closes));
                open = None;
            }
            None if (c == '"' || c == '\'') && !previous.is_alphanumeric() => {
                open = Some((at, c));
            }
            _ => {}
        }
        previous = c;
    }
    quotes
}

/// Whether a character of a value separates its chunks.
fn separator(c: char) -> bool {
    c.is_whitespace() || ",;&\"'{}[]()<>".contains(c)
}

/// `value` with each `${…}` reference (to its end) replaced by a space.
fn without_references(value: &str) -> String {
    let mut literal = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find("${") {
        literal.push_str(&rest[..at]);
        literal.push(' ');
        rest = rest[at..].find('}').map_or("", |end| &rest[at + end + 1..]);
    }
    literal.push_str(rest);
    literal
}

/// Credential words a header name part may hold anywhere; `pwd` is in no
/// English word.
const LONG_CREDENTIAL_WORDS: [&str; 14] = [
    "password",
    "passwd",
    "passphrase",
    "passcode",
    "pwd",
    "secret",
    "token",
    "session",
    "signature",
    "credential",
    "cookie",
    "apikey",
    "authorization",
    "authentication",
];

/// Whether a header's name says it carries a credential, by its parts
/// between `-`, `_` or `.` (see [`credential_part`]). `X-Api-Version` says
/// nothing: its value may be `2`, which every text holds.
fn credential_header_name(name: &str) -> bool {
    name.to_ascii_lowercase()
        .split(['-', '_', '.'])
        .any(credential_part)
}

/// Whether a lowercase name part names a credential: it holds a long word
/// anywhere (`X-DbPassword`, `X-PasswordValue`, `X-CookieJar`), or ends in
/// `key`, `auth`, `jwt` or `pass`, plural or not, before a version or
/// digits and a value suffix (`X-Api-Keys`, `X-AccessKey2`, `X-KeyV2`,
/// `X-KeyValue`, `X-AuthHeader`, `X-DbPass`). `X-Keyboard-Layout`,
/// `X-Author` and `X-Cache-Bypass` say nothing.
fn credential_part(part: &str) -> bool {
    let digits = part.trim_end_matches(|c: char| c.is_ascii_digit());
    let stem = digits.strip_suffix('v').unwrap_or(digits);
    let head = [
        "value", "code", "id", "data", "string", "str", "val", "hash", "header",
    ]
    .iter()
    .find_map(|suffix| stem.strip_suffix(suffix))
    .unwrap_or(stem);
    LONG_CREDENTIAL_WORDS.iter().any(|word| part.contains(word))
        || [stem, head].iter().any(|text| {
            let singular = text.strip_suffix('s').unwrap_or(text);
            ["key", "auth", "jwt"]
                .iter()
                .any(|word| text.ends_with(word) || singular.ends_with(word))
                || (text.ends_with("pass")
                    && ![
                        "bypass",
                        "compass",
                        "surpass",
                        "trespass",
                        "overpass",
                        "underpass",
                    ]
                    .iter()
                    .any(|word| text.ends_with(word)))
        })
}

/// Whether each part of `name` naming a credential is a long credential
/// word qualified by a setting, glued (`X-TokenLimit`) or as the next part
/// (`X-Session-Affinity`).
fn setting_header_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let parts: Vec<&str> = name.split(['-', '_', '.']).collect();
    let setting = |text: &str| {
        [
            "version",
            "timeout",
            "mode",
            "policy",
            "affinity",
            "limit",
            "count",
            "ttl",
            "expiry",
            "expires",
            "length",
            "size",
            "type",
            "format",
            "algorithm",
            "alg",
            "method",
            "less",
        ]
        .contains(&text)
    };
    parts
        .iter()
        .enumerate()
        .filter(|(_, part)| credential_part(part))
        .all(|(at, part)| {
            LONG_CREDENTIAL_WORDS.iter().any(|word| {
                part.strip_prefix(word).is_some_and(setting)
                    || (part == word && parts.get(at + 1).is_some_and(|next| setting(next)))
            })
        })
}

/// Whether a setting's value is one no credential can be: a boolean, an
/// integer of at most 4 digits or a setting word, case aside.
fn setting_value(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    (value.len() <= 4 && value.bytes().all(|byte| byte.is_ascii_digit()))
        || [
            "true", "false", "on", "off", "yes", "no", "enabled", "disabled", "strict", "lax",
            "none", "auto", "sticky", "default", "required", "optional", "always", "never",
        ]
        .contains(&value.as_str())
}

/// The credentials a default header's value carries as written, its
/// references aside (the rule G4b of the round-14 review):
/// - under a name that says it carries one, the whole literal (when the
///   value has no reference) and [`add_credential_tokens`], positions read;
/// - under another name, with a reference or a [`scheme_word`], the tokens,
///   positions read;
/// - else, the whole value only when it is one token shaped like a
///   credential, and the tokens shaped like one (`X-Version: 2` and
///   `Accept-Encoding: gzip, deflate` add nothing).
///
/// A name of settings only ([`setting_header_name`]) with a value no
/// credential can be ([`setting_value`]) is another name: `X-Token-Limit:
/// 4096` would hide every `4096`.
pub fn add_header_literal(set: &mut SecretSet, name: &str, value: &str) {
    let literal = without_references(value);
    let references = value.contains("${");
    let setting = setting_header_name(name) && setting_value(value.trim());
    if credential_header_name(name) && !setting {
        if !references {
            set.add(&literal);
        }
        add_credential_tokens(set, value, true);
    } else if references
        || literal
            .split(|c: char| c.is_whitespace() || c == ',')
            .any(scheme_word)
    {
        add_credential_tokens(set, value, true);
    } else {
        let whole = value.trim();
        if credential_shaped(whole) && !whole.contains(|c: char| c.is_whitespace() || c == ',') {
            set.add(whole);
        }
        add_credential_tokens(set, value, false);
    }
}

impl SecretSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }

    /// Adds `secret` in its raw, fully URL-encoded (path, form, both hex
    /// cases), base64 (standard and URL-safe, padded or not) and
    /// JSON-escaped forms, plus the forms the `url` crate gives it when it is
    /// placed raw in a URL (see [`url_serialized_forms`]): in a path (alone
    /// and glued), in a raw query, as a form-encoded query value, after a
    /// query round trip, in a fragment, in user info and as a host label
    /// (IDNA). Those are computed by the crate itself, so a `url` release
    /// that escapes another character is followed without a code change.
    ///
    /// The JSON form is also added with its slashes escaped (`\/`), as some
    /// JSON writers do, so a value pasted from such a config is found.
    ///
    /// A form under [`MIN_ANYWHERE_LEN`] bytes is matched case-sensitively as
    /// a whole token: one that holds a percent escape is also added with
    /// lower-case hex digits.
    ///
    /// Each form is also added with its trailing slashes removed (when that
    /// leaves something): `build_url` trims them off a base URL, so a secret
    /// ending in `/` at the end of one is sent without them. A secret made
    /// almost only of slashes (`a///////`) gives a trimmed form of one byte
    /// (`a`), masked only as a whole token, like any short secret.
    ///
    /// A secret stored pre-encoded (`Abc%5Edef%3Aghi`) is echoed decoded by
    /// a server (`Abc^def:ghi`): its [`percent_decode`], when it differs and
    /// is [`MIN_ANYWHERE_LEN`] bytes or more, is added with its own forms
    /// (not decoded again). A `%` not followed by two hex digits decodes to
    /// itself, so it adds nothing.
    pub fn add(&mut self, secret: &str) {
        let secret = secret.trim();
        if secret.is_empty() {
            return;
        }
        self.add_forms(secret);
        let decoded = percent_decode(secret);
        let decoded = decoded.trim();
        if decoded != secret && decoded.len() >= MIN_ANYWHERE_LEN {
            self.add_forms(decoded);
        }
    }

    /// The forms of [`SecretSet::add`] for one value, `secret` trimmed and
    /// not empty.
    fn add_forms(&mut self, secret: &str) {
        let engines = [
            base64::engine::general_purpose::STANDARD.encode(secret),
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(secret),
            base64::engine::general_purpose::URL_SAFE.encode(secret),
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret),
        ];
        let json = serde_json::to_string(secret).unwrap_or_default();
        let json_inner = json
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or("")
            .to_string();
        let json_slashes = json_inner.replace('/', "\\/");
        let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
        let mut forms = vec![
            secret.to_string(),
            hex,
            percent_encode(secret, false, false),
            percent_encode(secret, false, true),
            percent_encode(secret, true, false),
            percent_encode(secret, true, true),
            json_inner,
            json_slashes,
        ];
        forms.extend(url_serialized_forms(secret));
        // A base64 form of a very short secret is itself short and generic.
        if secret.len() >= 4 {
            forms.extend(engines);
        }
        let trimmed: Vec<String> = forms
            .iter()
            .map(|form| form.trim_end_matches('/'))
            .filter(|form| !form.is_empty())
            .map(str::to_string)
            .collect();
        forms.extend(trimmed);
        // A short form is matched case-sensitively (whole token): its escapes
        // are added in lower case too (`a:b%5Ec` echoed `a:b%5ec`).
        let lower: Vec<String> = forms
            .iter()
            .filter(|form| form.len() < MIN_ANYWHERE_LEN && form.contains('%'))
            .map(|form| lower_hex_escapes(form))
            .collect();
        forms.extend(lower);
        for form in forms {
            self.push_form(form);
        }
    }

    fn push_form(&mut self, form: String) {
        if !form.is_empty() && self.seen.insert(form.clone()) {
            self.forms.push(form);
        }
    }

    /// HTTP Basic: the password, and the base64 `user:pass` the header holds.
    pub fn add_basic(&mut self, user: &str, password: &str) {
        self.add(password);
        self.add(&format!("{user}:{password}"));
    }

    pub fn extend(&mut self, other: &SecretSet) {
        for form in &other.forms {
            self.push_form(form.clone());
        }
    }

    /// KT-2343 — `text` read by `read`, a reading that rewrites stored text
    /// (it drops a URL query, masks a JSON password), with every value of the
    /// set, and every span the reading hides on its own, masked whole:
    /// - the spans `read(text)` hides are values too, for this call only, so
    ///   a known value that is also the reading's anchor (`password`,
    ///   `Bearer`) cannot reveal what the anchor hid, nor can a bare copy;
    /// - every occurrence of every form in `text` is found, in one pass, and
    ///   overlapping or touching ones are merged into one span, so no value
    ///   is cut by another, whatever their lengths;
    /// - each span becomes one sentinel that keeps its syntax: its scheme
    ///   (`scheme://<s>.k<n>`), the query (`?<s>`) and the fragment (`#<s>`)
    ///   it holds or starts, and a `:`, `/`, `@` or `=` it ends with, so what
    ///   the text appends stays in a query, a fragment or a password;
    /// - `read` then sees no value, and each sentinel it left, with the token
    ///   characters glued after it, becomes `***`; a `.`, `-` or `~` that
    ///   ends the word is given back (a sentence's last `.`).
    ///
    /// `read` is only given text: no value leaves the set. `None` when the
    /// text is longer than [`SCRUB_MAX_BYTES`], before `read` sees it, or
    /// needs more than [`SCRUB_WORK_BUDGET`] steps: a reader who is not the
    /// person is then not shown it.
    pub fn scrub_with(&self, text: &str, read: impl Fn(&str) -> String) -> Option<String> {
        if text.len() > SCRUB_MAX_BYTES {
            return None;
        }
        self.scrub_within(text, read, &mut Work::new(SCRUB_WORK_BUDGET))
            .ok()
    }

    /// [`SecretSet::scrub_with`], every step counted in `work`.
    fn scrub_within(
        &self,
        text: &str,
        read: impl Fn(&str) -> String,
        work: &mut Work,
    ) -> Result<String, Exhausted> {
        work.spend(text.len())?;
        let plain = read(text);
        let lower = text.to_ascii_lowercase();
        let hidden = hidden_spans(text, &plain, work)?;
        let mut set = self.clone();
        let mut values = std::collections::HashSet::new();
        for &(start, end) in &hidden {
            let value = &text[start..end];
            if values.insert(value) {
                work.spend(FORM_WORK * (value.len() + 1))?;
                set.add(value);
            }
        }
        let forms = FormMatcher::new(&set.forms, work)?;
        // Where the longest span starting at each byte ends.
        let mut reach = vec![0; text.len()];
        for &(start, end) in &hidden {
            reach[start] = end;
        }
        forms.each(text, work, |start, end| {
            reach[start] = reach[start].max(end);
        })?;
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (start, &end) in reach.iter().enumerate().filter(|(_, end)| **end > 0) {
            match spans.last_mut() {
                Some(last) if start <= last.1 => last.1 = last.1.max(end),
                _ => spans.push((start, end)),
            }
        }
        if spans.is_empty() {
            return Ok(plain);
        }
        // `<s>` and its host: in neither the text nor a form, so they are
        // only ever a sentinel.
        let mut sentinel = None;
        for n in 0..64 {
            let base = format!("kronnmaskedvalue{n}");
            let host = format!("{base}.k{n}");
            work.spend(lower.len())?;
            if !lower.contains(base.as_str()) && !forms.holds(&host, work)? {
                sentinel = Some((base, host));
                break;
            }
        }
        let Some((base, host)) = sentinel else {
            return Ok(MASK.to_string());
        };
        work.spend(text.len())?;
        let mut out = String::with_capacity(text.len());
        let mut cores: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut last = 0;
        for (start, end) in spans {
            out.push_str(&text[last..start]);
            let piece = &text[start..end];
            // A span that starts a query or a fragment is only that query
            // or fragment: the reading drops it as it drops the text's.
            let mut core = match scheme_of(piece) {
                Some(scheme) => format!("{scheme}://{host}"),
                None if piece.starts_with(['?', '#']) => String::new(),
                None => base.clone(),
            };
            match piece.find(['?', '#']) {
                Some(at) if piece[at..].starts_with('?') => {
                    core.push('?');
                    core.push_str(&base);
                    if piece[at..].contains('#') {
                        core.push('#');
                        core.push_str(&base);
                    }
                }
                Some(_) => {
                    core.push('#');
                    core.push_str(&base);
                }
                None => {}
            }
            out.push_str(&core);
            if let Some(delimiter) = piece.chars().next_back().filter(|c| ":/@=".contains(*c)) {
                out.push(delimiter);
            }
            if seen.insert(core.clone()) {
                cores.push(core);
            }
            last = end;
        }
        out.push_str(&text[last..]);
        work.spend(out.len())?;
        let mut read = read(&out);
        cores.sort_by_key(|core| std::cmp::Reverse(core.len()));
        for core in &cores {
            work.spend(read.len())?;
            read = read.replace(core.as_str(), &base);
        }
        work.spend(read.len())?;
        let read = read.replace(&host, &base);
        let mut masked = String::with_capacity(read.len());
        let mut rest = read.as_str();
        while let Some(at) = rest.find(base.as_str()) {
            masked.push_str(&rest[..at]);
            masked.push_str(MASK);
            let after = &rest[at + base.len()..];
            rest = after.trim_start_matches(glued);
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let eaten = &after[..after.len() - rest.len()];
                masked.push_str(&eaten[eaten.trim_end_matches(['.', '-', '~']).len()..]);
            }
        }
        masked.push_str(rest);
        Ok(masked)
    }

    /// Every form in `text` replaced by `***`, in one pass over the text
    /// ([`FormMatcher::replace`]): linear in the text and the forms' length,
    /// each occurrence a step of [`SCRUB_WORK_BUDGET`]. Two values that
    /// overlap in the text are masked as one, their union. Past the budget
    /// (forms that overlap themselves, repeated in a long text), nothing of
    /// the text is shown.
    pub fn scrub(&self, text: &str) -> String {
        if self.forms.is_empty() || text.is_empty() {
            return text.to_string();
        }
        match FormMatcher::new(&self.forms, &mut Work::new(usize::MAX))
            .and_then(|forms| forms.replace(text, MASK, &mut Work::new(SCRUB_WORK_BUDGET)))
        {
            Ok(out) => out,
            // Forms past what an automaton holds: nothing of the text is shown.
            Err(Exhausted) => MASK.to_string(),
        }
    }
}

/// Whether `c` glues to a word: a short form is only masked apart from them.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Every form of a set, found in one pass over a text, overlapping
/// occurrences included, as [`SecretSet::scrub`] replaces them: from
/// [`MIN_ANYWHERE_LEN`] bytes ASCII case folded anywhere, shorter as a whole
/// token.
struct FormMatcher {
    anywhere: Option<aho_corasick::AhoCorasick>,
    tokens: Option<aho_corasick::AhoCorasick>,
}

impl FormMatcher {
    /// Every occurrence, overlapping ones included.
    fn new(forms: &[String], work: &mut Work) -> Result<Self, Exhausted> {
        work.spend(forms.iter().map(String::len).sum())?;
        let (anywhere, tokens): (Vec<&String>, Vec<&String>) = forms
            .iter()
            .partition(|form| form.len() >= MIN_ANYWHERE_LEN);
        // Too many forms for the automaton are past any budget.
        let build = |forms: Vec<&String>, fold: bool| {
            if forms.is_empty() {
                return Ok(None);
            }
            // Never a DFA: its build grows with its states times the
            // alphabet, past the work counted here (a 20 KB value: 110 s).
            aho_corasick::AhoCorasick::builder()
                .kind(Some(aho_corasick::AhoCorasickKind::ContiguousNFA))
                .ascii_case_insensitive(fold)
                .build(forms)
                .map(Some)
                .map_err(|_| Exhausted)
        };
        Ok(Self {
            anywhere: build(anywhere, true)?,
            tokens: build(tokens, false)?,
        })
    }

    /// The spans [`SecretSet::scrub`] masks in `text`, in order: every
    /// occurrence of a form matched anywhere, and of a short form standing
    /// apart from a word (a byte a form matched anywhere covers stands apart,
    /// as its mask would). Occurrences that overlap are one span, their
    /// union (no piece of either value is left between them); occurrences
    /// that only touch stay apart. Only where the longest occurrence from
    /// each byte ends is kept, so the memory is the text's whatever the
    /// occurrences; each one costs a step of `work`.
    fn runs(&self, text: &str, work: &mut Work) -> Result<Vec<(usize, usize)>, Exhausted> {
        let mut reach = vec![0; text.len()];
        if let Some(anywhere) = &self.anywhere {
            for at in anywhere.find_overlapping_iter(text) {
                work.spend(1)?;
                reach[at.start()] = reach[at.start()].max(at.end());
            }
        }
        if let Some(tokens) = &self.tokens {
            let mut covered = vec![false; text.len()];
            let mut open = 0;
            for (at, byte) in covered.iter_mut().enumerate() {
                open = open.max(reach[at]);
                *byte = at < open;
            }
            let apart = |c: Option<char>, masked: bool| masked || !c.is_some_and(is_word);
            for at in tokens.find_overlapping_iter(text) {
                work.spend(1)?;
                let (start, end) = (at.start(), at.end());
                if apart(
                    text[..start].chars().next_back(),
                    start > 0 && covered[start - 1],
                ) && apart(text[end..].chars().next(), covered.get(end) == Some(&true))
                {
                    reach[start] = reach[start].max(end);
                }
            }
        }
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (start, &end) in reach.iter().enumerate().filter(|(_, end)| **end > 0) {
            match runs.last_mut() {
                Some(last) if start < last.1 => last.1 = last.1.max(end),
                _ => runs.push((start, end)),
            }
        }
        Ok(runs)
    }

    /// `text` with each of its [`FormMatcher::runs`] replaced by `mask`.
    fn replace(&self, text: &str, mask: &str, work: &mut Work) -> Result<String, Exhausted> {
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (start, end) in self.runs(text, work)? {
            out.push_str(&text[last..start]);
            out.push_str(mask);
            last = end;
        }
        out.push_str(&text[last..]);
        Ok(out)
    }

    /// Every occurrence in `text`, handed to `found` as `(start, end)`.
    fn each(
        &self,
        text: &str,
        work: &mut Work,
        mut found: impl FnMut(usize, usize),
    ) -> Result<(), Exhausted> {
        if let Some(anywhere) = &self.anywhere {
            work.spend(text.len())?;
            for at in anywhere.find_overlapping_iter(text) {
                work.spend(1)?;
                found(at.start(), at.end());
            }
        }
        if let Some(tokens) = &self.tokens {
            work.spend(text.len())?;
            for at in tokens.find_overlapping_iter(text) {
                work.spend(1)?;
                let bounded = !text[..at.start()].chars().next_back().is_some_and(is_word)
                    && !text[at.end()..].chars().next().is_some_and(is_word);
                if bounded {
                    found(at.start(), at.end());
                }
            }
        }
        Ok(())
    }

    /// Whether `text` holds any form.
    fn holds(&self, text: &str, work: &mut Work) -> Result<bool, Exhausted> {
        let mut any = false;
        self.each(text, work, |_, _| any = true)?;
        Ok(any)
    }
}

/// The characters a piece of the reading must share with the text to resume
/// there.
const ANCHOR: usize = 4;
/// The places a piece may resume at, the nearest first.
const CANDIDATES: usize = 32;
/// The characters compared at each place.
const PREFIX: usize = 64;

/// Where each run of [`ANCHOR`] characters of a text starts, by a hash of
/// the run, in order: a piece of the reading finds where it may resume
/// without scanning the text, so a reading that writes many characters the
/// text lacks costs one lookup for each.
struct Anchors<'a> {
    lower: &'a str,
    starts: Vec<(u64, usize)>,
}

impl<'a> Anchors<'a> {
    fn new(lower: &'a str, work: &mut Work) -> Result<Self, Exhausted> {
        work.spend(lower.len())?;
        let bounds: Vec<usize> = lower
            .char_indices()
            .map(|(at, _)| at)
            .chain([lower.len()])
            .collect();
        let mut starts: Vec<(u64, usize)> = bounds
            .windows(ANCHOR + 1)
            .map(|run| (run_hash(&lower[run[0]..run[ANCHOR]]), run[0]))
            .collect();
        starts.sort_unstable();
        Ok(Self { lower, starts })
    }

    /// Where `run` may start from `from` on, in order (a hash collision is
    /// told apart by the comparison that follows).
    fn from<'s>(&'s self, run: &str, from: usize) -> impl Iterator<Item = usize> + 's {
        let hash = run_hash(run);
        let first = self.starts.partition_point(|&start| start < (hash, from));
        self.starts[first..]
            .iter()
            .take_while(move |&&(other, _)| other == hash)
            .map(|&(_, at)| at)
    }
}

/// FNV-1a.
fn run_hash(run: &str) -> u64 {
    run.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The spans of `text` its reading `read` hides. The reading's literal
/// pieces (the text between its markers, [`READING_MARKERS`]) are aligned
/// in order on `text`, ASCII case aside (a URL's scheme and host are read
/// lower case): a run the alignment skips is hidden when it sits where the
/// reading wrote a marker, whatever its characters, or else when it holds a
/// letter or a digit; never when it is itself markers only, which the text
/// held already (`See ***important*** note`, `See ******word`).
fn hidden_spans(text: &str, read: &str, work: &mut Work) -> Result<Vec<(usize, usize)>, Exhausted> {
    // A reading that changed nothing hid nothing, whatever markers the text
    // held (`See ******word end`, round-14 review A8).
    if read == text {
        return Ok(Vec::new());
    }
    work.spend(text.len() + read.len())?;
    let lower = text.to_ascii_lowercase();
    let read = READING_MARKERS
        .iter()
        .fold(read.to_string(), |read, marker| read.replace(marker, "\0"))
        .to_ascii_lowercase();
    let anchors = Anchors::new(&lower, work)?;
    let pieces: Vec<&str> = read.split('\0').collect();
    let mut kept = vec![false; text.len()];
    // Where the text a marker hides starts.
    let mut markers = Vec::with_capacity(pieces.len());
    let mut at = 0;
    for (index, piece) in pieces.iter().enumerate() {
        if index > 0 {
            markers.push(at);
        }
        let last = index + 1 == pieces.len();
        let mut rest = *piece;
        while !rest.is_empty() {
            let common = common_prefix(&lower[at..], rest);
            work.spend(common + 1)?;
            kept[at..at + common].fill(true);
            at += common;
            rest = &rest[common..];
            if rest.is_empty() {
                break;
            }
            match resume(&anchors, at, rest, last, work)? {
                Some((skip, jump)) => {
                    rest = &rest[skip..];
                    at += jump;
                }
                // A character the reading writes and the text lacks (the
                // `/` a parsed URL ends its host with).
                None => rest = &rest[rest.chars().next().map_or(1, char::len_utf8)..],
            }
        }
    }
    let mut at_marker = vec![false; text.len()];
    let mut next = markers.iter().copied().peekable();
    // A skipped run slides back while the character before it also ends it:
    // `https://a|lice:pw@a|pi` reads `https://|alice:pw@|api`.
    for (start, end) in runs(&kept) {
        while next.next_if(|&marker| marker < start).is_some() {}
        let marked = next.peek().is_some_and(|&marker| marker < end);
        let (mut s, mut e) = (start, end);
        while let (Some(before), Some(last)) = (
            lower[..s].chars().next_back(),
            lower[..e].chars().next_back(),
        ) {
            if before != last || !kept[s - before.len_utf8()] {
                break;
            }
            work.spend(1)?;
            let len = before.len_utf8();
            kept[s - len..s].fill(false);
            kept[e - len..e].fill(true);
            s -= len;
            e -= len;
        }
        at_marker[s..e].fill(marked);
    }
    Ok(runs(&kept)
        .into_iter()
        .filter(|&(start, end)| {
            !markers_only(&text[start..end])
                && (at_marker[start..end].contains(&true)
                    || text[start..end].chars().any(char::is_alphanumeric))
        })
        .collect())
}

/// Whether `text` is reading markers only, one after the other (`******`):
/// the text held them already, whatever else the reading hid.
fn markers_only(mut text: &str) -> bool {
    while let Some(marker) = READING_MARKERS
        .iter()
        .find(|marker| text.starts_with(*marker))
    {
        text = &text[marker.len()..];
    }
    text.is_empty()
}

/// The maximal runs of `false` in `kept`.
fn runs(kept: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < kept.len() {
        if kept[start] {
            start += 1;
            continue;
        }
        let end = kept[start..]
            .iter()
            .position(|&kept| kept)
            .map_or(kept.len(), |len| start + len);
        out.push((start, end));
        start = end;
    }
    out
}

/// The bytes `a` and `b` start with in common.
fn common_prefix(a: &str, b: &str) -> usize {
    a.chars()
        .zip(b.chars())
        .take_while(|(x, y)| x == y)
        .map(|(x, _)| x.len_utf8())
        .sum()
}

/// Where the reading's `rest` resumes in the text after they differ at
/// `at`: the bytes of `rest` the reading wrote and the text lacks (a few
/// characters at most), and the text it skipped. The longest anchor wins
/// (see [`longest_from`]); shorter than [`ANCHOR`], only the whole of the
/// reading's last piece where the text ends with it. `None`: the first
/// character of `rest` is the reading's own.
fn resume(
    anchors: &Anchors,
    at: usize,
    rest: &str,
    last: bool,
    work: &mut Work,
) -> Result<Option<(usize, usize)>, Exhausted> {
    const WRITTEN: usize = 4;
    let text = &anchors.lower[at..];
    let mut best: Option<(usize, usize, usize)> = None;
    for (written, (skip, _)) in rest.char_indices().take(WRITTEN + 1).enumerate() {
        let tail = &rest[skip..];
        let run = tail
            .char_indices()
            .nth(ANCHOR)
            .map_or(tail.len(), |(end, _)| end);
        let (chars, jump) = if tail[..run].chars().count() == ANCHOR {
            match longest_from(anchors, at, &tail[..run], tail, work)? {
                Some(found) => found,
                None => continue,
            }
        } else if last && text.ends_with(tail) {
            (tail.chars().count(), text.len() - tail.len())
        } else {
            continue;
        };
        let score = chars.saturating_sub(written);
        if best.is_none_or(|(best, _, _)| score > best) {
            best = Some((score, skip, jump));
        }
    }
    Ok(best.map(|(_, skip, jump)| (skip, jump)))
}

/// The longest prefix of `tail` the text holds where `run` (its first
/// [`ANCHOR`] characters) starts, at the first [`CANDIDATES`] such places
/// from `at` on, compared over [`PREFIX`] characters at most: its
/// characters, and how far from `at` it starts (the nearest on a tie).
fn longest_from(
    anchors: &Anchors,
    at: usize,
    run: &str,
    tail: &str,
    work: &mut Work,
) -> Result<Option<(usize, usize)>, Exhausted> {
    let mut best: Option<(usize, usize)> = None;
    for place in anchors.from(run, at).take(CANDIDATES) {
        let (mut chars, mut bytes) = (0, 0);
        for (x, y) in anchors.lower[place..]
            .chars()
            .zip(tail.chars())
            .take(PREFIX)
        {
            if x != y {
                break;
            }
            chars += 1;
            bytes += y.len_utf8();
        }
        work.spend(chars + 1)?;
        if chars >= ANCHOR && best.is_none_or(|(most, _)| chars > most) {
            best = Some((chars, place - at));
            if chars == PREFIX || bytes == tail.len() {
                break;
            }
        }
    }
    Ok(best)
}

/// Mask `scheme://userinfo@host` credentials in a string so a PAT embedded in a
/// clone URL never leaks into an error message or a log line. Conservative:
/// collapses the characters between `://` and the next `@` (when there's no `/`
/// in between, i.e. it's really userinfo) to `***`.
pub fn redact_url_credentials(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find("://") {
        out.push_str(&rest[..pos + 3]);
        let after = &rest[pos + 3..];
        // The userinfo terminator `@` must come before any `/` (path start).
        let at = after.find('@');
        let slash = after.find('/');
        match (at, slash) {
            (Some(a), maybe_slash) if maybe_slash.map(|sl| a < sl).unwrap_or(true) => {
                out.push_str("***");
                rest = &after[a..]; // keep `@host...`
            }
            _ => {
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn every_wire_form_of_a_secret_is_masked() {
        let mut set = SecretSet::new();
        set.add("s3cr3t/value+key=");
        let text = format!(
            "raw s3cr3t/value+key= url {} form {} b64 {} json {}",
            "s3cr3t%2Fvalue%2Bkey%3D",
            "s3cr3t%2fvalue%2bkey%3d",
            base64::engine::general_purpose::STANDARD.encode("s3cr3t/value+key="),
            serde_json::to_string("s3cr3t/value+key=").unwrap(),
        );
        let out = set.scrub(&text);
        assert!(!out.contains("s3cr3t"), "{out}");
        assert!(!out.contains("czNjcjN0"), "{out}");
    }

    #[test]
    fn basic_auth_header_value_and_password_are_masked() {
        let mut set = SecretSet::new();
        set.add_basic("user@example.com", "ATATT-pass");
        let header =
            base64::engine::general_purpose::STANDARD.encode("user@example.com:ATATT-pass");
        let out = set.scrub(&format!("Basic {header} / ATATT-pass"));
        assert!(!out.contains(&header), "{out}");
        assert!(!out.contains("ATATT-pass"), "{out}");
    }

    #[test]
    fn hex_mixed_case_escapes_and_another_case_are_masked() {
        let mut set = SecretSet::new();
        set.add("Abc/Def+Secret9");
        let hex_upper: String = "Abc/Def+Secret9"
            .bytes()
            .map(|b| format!("{b:02X}"))
            .collect();
        let out = set.scrub(&format!(
            "{hex_upper} | Abc%2fDef%2BSecret9 | ABC/DEF+SECRET9 | {}",
            hex_upper.to_ascii_lowercase()
        ));
        assert!(!out.contains("Def"), "{out}");
        assert!(!out.contains("DEF"), "{out}");
        assert!(!out.contains(&hex_upper), "{out}");
    }

    /// Whether a half of `Abcdefgh{c}:ijklmnop` survives in `out`.
    fn holds_a_half(out: &str) -> bool {
        let folded = out.to_ascii_lowercase();
        folded.contains("abcdefgh") || folded.contains("ijklmnop")
    }

    /// Every printable ASCII character `c` in `Abcdefgh{c}:ijklmnop`, the
    /// secret written raw into `template` and parsed by `Url::parse`: no half
    /// of it may survive the scrub of the URL as the serializer writes it.
    /// Returns the leaks and the characters for which the value did not land
    /// in the URL on `api.example.com` at all (it does not parse, or it moved
    /// the host): the caller says which those may be.
    fn leaks_in_serialized_url(template: &str) -> (Vec<String>, String) {
        leaks_in_transformed_url(template, "Abcdefgh{c}:ijklmnop", |url| url)
    }

    /// [`leaks_in_serialized_url`] for the secret `shape` (`{c}` replaced by
    /// each character, its halves `Abcdefgh` and `ijklmnop`), the parsed URL
    /// first taken through `transform` (what the request does to it before
    /// it is sent).
    fn leaks_in_transformed_url(
        template: &str,
        shape: &str,
        transform: fn(reqwest::Url) -> reqwest::Url,
    ) -> (Vec<String>, String) {
        let mut leaks = Vec::new();
        let mut not_in_slot = String::new();
        for c in (0x20u8..=0x7e).map(char::from) {
            let secret = shape.replace("{c}", &c.to_string());
            let mut set = SecretSet::new();
            set.add(&secret);
            let url = match reqwest::Url::parse(&template.replace("{SECRET}", &secret)) {
                Ok(url) if url.host_str() == Some("api.example.com") => transform(url),
                _ => {
                    not_in_slot.push(c);
                    continue;
                }
            };
            let out = set.scrub(url.as_str());
            if holds_a_half(&out) {
                leaks.push(format!("{c:?}: sent {} scrubbed {out}", url.as_str()));
            }
        }
        (leaks, not_in_slot)
    }

    /// No character is skipped in a path, a query or a fragment: a `/`, `?`
    /// or `#` cuts the path or the query, and the value is then serialised
    /// partly with the next component's set, which the registered whole-tail
    /// form follows.
    fn assert_masked_everywhere(template: &str) {
        let (leaks, not_in_slot) = leaks_in_serialized_url(template);
        assert!(leaks.is_empty(), "{}", leaks.join("\n"));
        assert_eq!(not_in_slot, "", "{template}");
    }

    #[test]
    fn a_secret_written_raw_in_a_url_path_is_masked_as_url_sends_it() {
        assert_masked_everywhere("https://api.example.com/v1/bot{SECRET}/send");
        assert_masked_everywhere("https://api.example.com/v1/{SECRET}");
    }

    /// Glued on both sides, the value's dot segments are not resolved as
    /// they are when it stands alone: the glued probe covers it.
    #[test]
    fn a_secret_glued_inside_a_path_segment_is_masked_as_url_sends_it() {
        assert_masked_everywhere("https://api.example.com/v1/bot{SECRET}x/send");
        for secret in ["Abc^def12/..", "Abc^def12/.", "Abc^def12/%2e%2E"] {
            let mut set = SecretSet::new();
            set.add(secret);
            let url = reqwest::Url::parse(&format!("https://api.example.com/v1/bot{secret}x/send"))
                .unwrap();
            let out = set.scrub(url.as_str());
            assert!(
                !out.contains("def12"),
                "{secret}: sent {url} scrubbed {out}"
            );
        }
    }

    #[test]
    fn a_secret_written_raw_in_a_url_query_is_masked_as_url_sends_it() {
        assert_masked_everywhere("https://api.example.com/v1/x?key={SECRET}&z=1");
    }

    /// One character at a time, another registered form happens to match;
    /// a `{` (kept in a fragment, escaped in a path) with a backtick (escaped
    /// in a fragment, kept in a query) is matched by the fragment form only.
    #[test]
    fn a_secret_written_raw_in_a_url_fragment_is_masked_as_url_sends_it() {
        assert_masked_everywhere("https://api.example.com/v1/x#{SECRET}");
        let secret = "Abcd{efgh`ijkl";
        let mut set = SecretSet::new();
        set.add(secret);
        let url = reqwest::Url::parse(&format!("https://api.example.com/v1/x#{secret}")).unwrap();
        assert_eq!(url.fragment(), Some("Abcd{efgh%60ijkl"));
        assert_eq!(set.scrub(url.as_str()), "https://api.example.com/v1/x#***");
    }

    /// In user info, a `/`, `?`, `#` or `\` ends the authority: the value is
    /// then a host or a path, not user info (a host label has its own form,
    /// see [`host_label_form`]). As the whole user info, the secret's
    /// own `:` is the separator, so its first half is the user name.
    #[test]
    fn a_secret_written_raw_in_url_user_info_is_masked_as_url_sends_it() {
        for template in [
            "https://user:{SECRET}@api.example.com/v1",
            "https://{SECRET}@api.example.com/v1",
        ] {
            let (leaks, not_in_slot) = leaks_in_serialized_url(template);
            assert!(leaks.is_empty(), "{template}\n{}", leaks.join("\n"));
            assert_eq!(not_in_slot, "#/?\\", "{template}");
        }
        for secret in ["P@ss!word1", "p+ss:w0rd99"] {
            let mut set = SecretSet::new();
            set.add(secret);
            let url = reqwest::Url::parse(&format!("https://user:{secret}@h.example/v1")).unwrap();
            assert_eq!(set.scrub(url.as_str()), "https://user:***@h.example/v1");
        }
    }

    /// The same characters set through the crate's setters, which escape
    /// what `Url::parse` would read as structure.
    #[test]
    fn a_secret_set_as_a_url_user_name_or_password_is_masked() {
        let mut leaks = Vec::new();
        for c in (0x20u8..=0x7e).map(char::from) {
            let secret = format!("Abcdefgh{c}:ijklmnop");
            let mut set = SecretSet::new();
            set.add(&secret);
            let mut url = reqwest::Url::parse("https://api.example.com/v1").unwrap();
            url.set_username(&secret).unwrap();
            url.set_password(Some(&secret)).unwrap();
            let out = set.scrub(url.as_str());
            if holds_a_half(&out) {
                leaks.push(format!("{c:?}: sent {url} scrubbed {out}"));
            }
        }
        assert!(leaks.is_empty(), "{}", leaks.join("\n"));
    }

    #[test]
    fn percent_decode_decodes_valid_escapes_and_keeps_the_rest() {
        let cases = [
            ("", ""),
            ("%", "%"),
            ("%2", "%2"),
            ("a%2", "a%2"),
            ("%zz", "%zz"),
            ("%%41", "%A"),
            ("%C3%A9", "é"),
            ("%FF", "\u{FFFD}"),
            ("abc%5E", "abc^"),
            ("%5E", "^"),
            ("%5e%3a%3A", "^::"),
            ("a+b", "a+b"),
        ];
        for (serialized, decoded) in cases {
            assert_eq!(percent_decode(serialized), decoded, "{serialized:?}");
        }
    }

    /// KT-2007 — a pair with no `=` was skipped, so a bare query token
    /// (`?SecretTokenWithoutEquals`) was registered nowhere; an empty value
    /// (`k=`) still gives nothing.
    #[test]
    fn literal_query_values_count_a_pair_with_no_equals_as_a_value() {
        let url = reqwest::Url::parse("https://h.example/x?a=1&bare&=v&k=").unwrap();
        assert_eq!(literal_query_values(&url), vec!["1", "bare", "v"]);
        let url = reqwest::Url::parse("https://h.example/x?a=1&&b%5Ec#f").unwrap();
        assert_eq!(literal_query_values(&url), vec!["1", "b%5Ec"]);
        let url = reqwest::Url::parse("https://h.example/x").unwrap();
        assert!(literal_query_values(&url).is_empty());
    }

    /// KT-2007 — `;` is no separator for the parser: the first piece follows
    /// the caller's rule, a later piece is added from 8 bytes, each raw and
    /// decoded; a value with no `;` adds nothing.
    #[test]
    fn add_semicolon_pieces_adds_the_first_piece_and_long_later_ones() {
        let mut set = SecretSet::new();
        add_semicolon_pieces(
            &mut set,
            "AbC+dEf%5EghIJ==;v=1;Later%5Epiece9",
            MIN_ANYWHERE_LEN,
        );
        assert_eq!(
            set.scrub("t AbC+dEf%5EghIJ== / AbC+dEf^ghIJ== v=1 Later^piece9 Later%5Epiece9"),
            "t *** / *** v=1 *** ***"
        );
        let mut short = SecretSet::new();
        add_semicolon_pieces(&mut short, "ab;v=1", 0);
        assert_eq!(short.scrub("ab v=1 abc"), "*** v=1 abc");
        let mut long_rule = SecretSet::new();
        add_semicolon_pieces(&mut long_rule, "ab;v=1", MIN_ANYWHERE_LEN);
        assert!(long_rule.is_empty());
        let mut none = SecretSet::new();
        add_semicolon_pieces(&mut none, "NoSemicolonHere99", 0);
        assert!(none.is_empty());
    }

    /// KT-2007 — a later piece that is itself `key=value`
    /// (`v=1;token=AbC%5EdEf12345`) was registered whole: the token echoed
    /// alone, raw or decoded, was not masked. What follows its `=` is added
    /// from 8 bytes, so `w=2` and its `2` are not.
    #[test]
    fn add_semicolon_pieces_adds_the_value_of_a_later_key_value_piece() {
        let mut set = SecretSet::new();
        add_semicolon_pieces(&mut set, "1;token=AbC%5EdEf12345;w=2", MIN_ANYWHERE_LEN);
        assert_eq!(
            set.scrub(r#"invalid token AbC%5EdEf12345 (AbC^dEf12345) {"v":1,"w=2":2}"#),
            r#"invalid token *** (***) {"v":1,"w=2":2}"#
        );
    }

    /// KT-2007 — a bare query token is handed back by `query_pairs()` as a
    /// key, form-decoded (`+` read as a space); a pair with `=`, an empty
    /// pair and an empty key give nothing.
    #[test]
    fn bare_query_tokens_are_the_form_decoded_keys_of_pairs_with_no_equals() {
        let url =
            reqwest::Url::parse("https://h.example/x?a=1&AbC+dEf/ghIJkl&&b%5Ec&=v&k=#f").unwrap();
        assert_eq!(bare_query_tokens(&url), vec!["AbC dEf/ghIJkl", "b^c"]);
        let url = reqwest::Url::parse("https://h.example/x").unwrap();
        assert!(bare_query_tokens(&url).is_empty());
    }

    /// KT-2007 — `Authorization: Basic` decodes to the password and
    /// `user:password`, the scheme matched in any ASCII case; another scheme
    /// adds nothing.
    #[test]
    fn add_basic_authorization_adds_the_decoded_credentials_in_any_case() {
        let encoded = base64::engine::general_purpose::STANDARD.encode("hookuser:Pa^ssword7");
        for scheme in ["Basic", "basic", "bAsIc"] {
            let mut set = SecretSet::new();
            add_basic_authorization(&mut set, &format!("{scheme} {encoded}"));
            assert_eq!(
                set.scrub(&format!("bad Pa^ssword7 / hookuser:Pa^ssword7 / {encoded}")),
                "bad *** / *** / ***",
                "{scheme}"
            );
        }
        let mut other = SecretSet::new();
        add_basic_authorization(&mut other, &format!("Bearer {encoded}"));
        assert!(other.is_empty());
    }

    /// KT-2007 — `strip_query_keys` (cross-origin redirect) and link-header
    /// pagination read the pairs back with `query_pairs()` and write them
    /// again with `query_pairs_mut()`: the value is then sent decoded as a
    /// form and form-encoded again, a form no other probe gives. Every
    /// character lands in the URL on the host; a `&` or `=` splits the value
    /// into pairs and a `#` moves its tail (and `&z=1`) into the fragment,
    /// which the whole-tail form still matches.
    ///
    /// For most values another form happens to be the same string (the
    /// form-encoded value when it holds no `+` or `%`, the password form for
    /// `AbC+dEf/ghIJ==`): the second shape, a `+` (form-encoded `%2B`) next
    /// to a `!` (kept in user info, `%21` in a form), is matched by the
    /// round-trip form only.
    #[test]
    fn a_secret_in_a_query_read_back_and_written_again_is_masked() {
        fn round_trip(mut url: reqwest::Url) -> reqwest::Url {
            let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
            url.query_pairs_mut().clear().extend_pairs(pairs);
            url
        }
        for shape in ["Abcdefgh{c}:ijklmnop", "Abcdefgh+{c}!ijklmnop"] {
            let (leaks, not_in_slot) = leaks_in_transformed_url(
                "https://api.example.com/v1/x?q={SECRET}&z=1",
                shape,
                round_trip,
            );
            assert!(leaks.is_empty(), "{shape}\n{}", leaks.join("\n"));
            assert_eq!(not_in_slot, "", "{shape}");
        }
        for (secret, sent) in [
            ("AbC+dEf/ghIJ==", "AbC+dEf%2FghIJ%3D%3D"),
            ("Abc%20def:ghi", "Abc+def%3Aghi"),
            ("AbC+dEf!ghIJ==", "AbC+dEf%21ghIJ%3D%3D"),
        ] {
            let mut set = SecretSet::new();
            set.add(secret);
            let url = round_trip(
                reqwest::Url::parse(&format!("https://h.example/x?q={secret}&z=1")).unwrap(),
            );
            assert_eq!(url.query(), Some(format!("q={sent}&z=1").as_str()));
            assert_eq!(set.scrub(url.as_str()), "https://h.example/x?q=***&z=1");
        }
    }

    /// KT-2007 — `build_url` trims the trailing slashes of a base URL: a
    /// secret ending in `/` at its end is sent without them.
    #[test]
    fn a_secret_ending_in_slashes_is_masked_without_them() {
        let mut set = SecretSet::new();
        set.add("Kq7xBase^Url:Secret42//");
        assert_eq!(
            set.scrub("GET https://h.example/v1/Kq7xBase%5EUrl:Secret42/items"),
            "GET https://h.example/v1/***/items"
        );
    }

    /// KT-2007 — a secret stored pre-encoded is echoed decoded by a server.
    #[test]
    fn a_pre_encoded_secret_is_masked_decoded() {
        let mut set = SecretSet::new();
        set.add("Abc%5Edef%3Aghi");
        assert_eq!(
            set.scrub("echo Abc^def:ghi and Abc%5Edef%3Aghi"),
            "echo *** and ***"
        );
    }

    /// A `%` not followed by two hex digits decodes to itself: such a
    /// secret registers exactly its own forms, nothing decoded.
    #[test]
    fn a_secret_with_a_bare_percent_registers_nothing_decoded() {
        for secret in ["Abc%zzdef%4", "100%Secret-key", "Abcdefg%"] {
            let mut set = SecretSet::new();
            set.add(secret);
            let mut own = SecretSet::new();
            own.add_forms(secret);
            assert_eq!(set.forms, own.forms, "{secret}");
        }
    }

    #[test]
    fn a_telegram_style_token_with_a_caret_is_masked_in_its_sent_path_form() {
        let mut set = SecretSet::new();
        set.add("bot123456:AbC^dEfSecret");
        let sent = "https://api.telegram.org/bot123456:AbC%5EdEfSecret/sendMessage";
        assert_eq!(set.scrub(sent), "https://api.telegram.org/***/sendMessage");
    }

    /// KT-2007 — a form under 8 bytes is matched case-sensitively: the path
    /// form `a:b%5Ec` of a 5-byte secret, echoed with lower-case hex, was
    /// not masked.
    #[test]
    fn a_short_form_is_masked_with_its_escapes_in_lower_case() {
        let mut set = SecretSet::new();
        set.add("a:b^c");
        assert_eq!(
            set.scrub("sent a:b%5Ec echoed a:b%5ec glued xa:b%5ecx"),
            "sent *** echoed *** glued xa:b%5ecx"
        );
        assert_eq!(lower_hex_escapes("A%5EB%3a%zz%4"), "A%5eB%3a%zz%4");
    }

    /// KT-2007 — a non-ASCII value interpolated in the host is sent in its
    /// IDNA form, which no other form matches.
    #[test]
    fn a_non_ascii_secret_used_as_a_host_label_is_masked_in_its_idna_form() {
        let secret = "Tenänt-Gëheim7";
        let mut set = SecretSet::new();
        set.add(secret);
        let url = reqwest::Url::parse(&format!("https://{secret}.example.com/v1")).unwrap();
        let label = url
            .host_str()
            .unwrap()
            .strip_suffix(".example.com")
            .unwrap();
        assert!(label.starts_with("xn--"), "{url}");
        assert_eq!(set.scrub(url.as_str()), "https://***.example.com/v1");
    }

    /// An ordinary ASCII value is its own host label (lower-cased): nothing
    /// new is registered; a value that does not land whole in the host gives
    /// no form either.
    #[test]
    fn an_ascii_secret_adds_no_host_label_form() {
        for secret in ["AbcTenant42", "tenant-acme", "x9.y8.z7"] {
            assert_eq!(host_label_form(secret), None, "{secret}");
        }
        for secret in [
            "user@tenant",
            "a/b",
            "a?b",
            "a#b",
            "a:1",
            "%7B%7D",
            "Abc%41",
        ] {
            assert_eq!(host_label_form(secret), None, "{secret}");
        }
        let idna = host_label_form("Tenänt").expect("IDNA form");
        assert!(idna.starts_with("xn--") && idna.is_ascii(), "{idna}");
    }

    #[test]
    fn a_short_secret_is_masked_only_as_a_whole_token() {
        let mut set = SecretSet::new();
        set.add("4821");
        assert_eq!(set.scrub("pin=4821, id 148210"), "pin=***, id 148210");
    }

    /// KT-2343 — a reading that drops a query, as the stored-text reading does.
    fn drop_query(text: &str) -> String {
        text.split(' ')
            .map(|word| word.split('?').next().unwrap_or(word))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// KT-2343 — a value the reading only shortens is masked whole, a text
    /// without it is read unchanged, and the text's own `***` stays.
    #[test]
    fn a_value_is_masked_whole_before_the_reading_rewrites_it() {
        let mut set = SecretSet::new();
        set.add("https://hooks.example.com/t/hookpath0123456789?mode=live");
        set.add("https://api.example.com/v1?key=basekey0123456");
        let held = "Value: https://hooks.example.com/t/hookpath0123456789?mode=live end";
        assert!(set.scrub(&drop_query(held)).contains("hookpath0123456789"));
        assert_eq!(
            set.scrub_with(held, drop_query).unwrap(),
            "Value: https://*** end"
        );
        let unrelated = "Base https://api.example.com/v1/users and https://api.example.com/v1 end";
        assert_eq!(set.scrub_with(unrelated, drop_query).unwrap(), unrelated);
        let starred = "Kept *** and https://api.example.com/v1?key=basekey0123456";
        assert_eq!(
            set.scrub_with(starred, drop_query).unwrap(),
            "Kept *** and https://***"
        );
        let mut copy = SecretSet::new();
        copy.extend(&set);
        assert_eq!(
            copy.scrub_with(held, drop_query).unwrap(),
            "Value: https://*** end"
        );
        assert_eq!(
            SecretSet::new().scrub_with(held, drop_query).unwrap(),
            drop_query(held)
        );
    }

    /// KT-2343 — what a text appends to a known value stays inside it: a
    /// query parameter after its query and a fragment after its fragment,
    /// which the reading drops, and token characters glued to it.
    #[test]
    fn what_a_text_appends_to_a_value_is_masked_with_it() {
        let mut set = SecretSet::new();
        set.add("https://api.example.com/v1?key=knownk0123456");
        set.add("https://hooks.example.com/t/fragk0123?mode=live#v1");
        set.add("token=knowntok0123456");
        let text = "Call https://api.example.com/v1?key=knownk0123456&sig=unknownsig0123 \
                    see https://hooks.example.com/t/fragk0123?mode=live#v1&x=unknownfrag0123 \
                    use token=knowntok0123456gluedtail99 end";
        let out = set.scrub_with(text, drop_query).unwrap();
        for piece in [
            "knownk0123456",
            "unknownsig0123",
            "fragk0123",
            "unknownfrag0123",
            "knowntok0123456",
            "gluedtail99",
        ] {
            assert!(!out.contains(piece), "{piece} in {out}");
        }
        assert_eq!(out, "Call https://*** see https://*** use *** end");
    }

    /// KT-2343 — a value that ends on a delimiter keeps it after its mask, so
    /// the reading parses what the text appends to it as the text has it.
    #[test]
    fn a_value_ending_on_a_delimiter_keeps_it_after_its_mask() {
        let mut set = SecretSet::new();
        set.add("postgres://alice:");
        set.add("mysql://bob:pw0123@");
        set.add("https://hooks.example.com/t/");
        let text = "DB postgres://alice:5432/app, mysql://bob:pw0123@db.example.com/app \
                    and https://hooks.example.com/t/status end";
        assert_eq!(
            set.scrub_with(text, drop_query).unwrap(),
            "DB ***:5432/app, ***@db.example.com/app and ***/status end"
        );
    }

    /// KT-2343 — a value pasted from a JSON config with its slashes escaped.
    #[test]
    fn a_value_with_json_escaped_slashes_is_masked() {
        let mut set = SecretSet::new();
        set.add("https://hooks.example.com/t/jsonpath0123456?mode=live");
        let text = r"Hook https:\/\/hooks.example.com\/t\/jsonpath0123456?mode=live end";
        assert_eq!(set.scrub(text), "Hook *** end");
    }

    /// KT-2343 — a set printed shows how many values it holds, not one of them.
    #[test]
    fn a_printed_set_shows_no_value() {
        let mut set = SecretSet::new();
        set.add("debugsecret0123456");
        let printed = format!("{set:?}");
        assert!(!printed.contains("debugsecret"), "{printed}");
        assert!(printed.contains("forms: "), "{printed}");
    }

    /// xorshift: the reviewed texts, the same on every run.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn drawn(state: &mut u64, len: usize, alphabet: &str) -> String {
        let all: Vec<char> = alphabet.chars().collect();
        (0..len)
            .map(|_| all[(next(state) % all.len() as u64) as usize])
            .collect()
    }

    const JWT: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    /// The inputs KT-2343's reviewers timed (round 12), `n` times over: a
    /// reading that appends to each URL or encodes it without a marker, and
    /// the long descriptions with 50 known values, read by the stored-text
    /// reading.
    fn reviewed_input(kind: &str, n: usize) -> (SecretSet, String) {
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut set = SecretSet::new();
        for i in 0..50 {
            set.add(&format!(
                "Kv{i:02}{}",
                drawn(&mut state, 12, "abcdefghijkmnpqrstuvwxyz0123456789")
            ));
        }
        let size = 5_000 * n;
        let mut text = String::new();
        let mut words = 0usize;
        match kind {
            "url-query" => text = "https://a.io?k=1 ".repeat(500 * n),
            "url-encoded" => text = format!("https://a.io/{}?k=1", "é".repeat(1_000 * n)),
            "aaaa" => {
                set.add("aaaaaaaa");
                text = "a".repeat(size);
            }
            "rot" => {
                for at in 0..8 {
                    set.add(&"abcdefghabcdefgh"[at..at + 8]);
                }
                text = "abcdefgh".repeat(size / 8);
            }
            _ => {}
        }
        while text.len() < size {
            match kind {
                "prose" => {
                    let all = [
                        "the", "service", "returns", "a", "page", "of", "items", "docs", "end",
                        "café", "密码",
                    ];
                    text.push_str(all[(next(&mut state) % all.len() as u64) as usize]);
                    text.push(' ');
                    if words.is_multiple_of(40) {
                        text.push_str(&format!(
                            "Kv{:02}{} ",
                            words / 40 % 50,
                            drawn(&mut state, 12, "abcdefghijkmnpqrstuvwxyz0123456789")
                        ));
                    }
                    if words.is_multiple_of(200) {
                        text.push_str(&format!(
                            "token=Zr{} ",
                            drawn(&mut state, 12, "abcdefghjkmnpqrstuvwxyz23456789")
                        ));
                    }
                }
                "jwt" => text.push_str(&format!("{JWT} was expected by the docs; ")),
                "ghp" => text.push_str("ghp_R12aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456 "),
                _ => text.push_str(&format!(
                    "password=Zr{} end ",
                    drawn(&mut state, 10, "abcdefghjkmnpqrstuvwxyz23456789")
                )),
            }
            words += 1;
        }
        (set, text)
    }

    fn steps(set: &SecretSet, text: &str) -> usize {
        let mut work = Work::new(usize::MAX);
        set.scrub_within(text, crate::core::redact::redact_stored_text, &mut work)
            .expect("no budget");
        work.spent
    }

    /// KT-2343 — the reading's work, counted in steps (not time, so it cannot
    /// flake), grows with the text, not with its square: a reading that
    /// writes what the text lacks (a URL's `/`, its encoded characters) looks
    /// up where each piece resumes, at a bounded number of places.
    #[test]
    fn the_readings_work_grows_linearly_with_the_text() {
        for kind in [
            "url-query",
            "url-encoded",
            "prose",
            "jwt",
            "aaaa",
            "ghp",
            "rot",
            "assign",
        ] {
            let counted: Vec<usize> = [1, 2, 4]
                .into_iter()
                .map(|n| {
                    let (set, text) = reviewed_input(kind, n);
                    steps(&set, &text)
                })
                .collect();
            assert!(
                counted[1] * 2 <= counted[0] * 5 && counted[2] * 2 <= counted[1] * 5,
                "{kind}: {counted:?}"
            );
        }
    }

    /// KT-2343 — a text whose reading takes more work than the budget is not
    /// read at all: `scrub_with` answers `None`, so a reader who is not the
    /// person is not shown it. One step less than it takes is too little.
    #[test]
    fn a_text_past_the_work_budget_is_not_read() {
        let (set, text) = reviewed_input("url-query", 1);
        let needed = steps(&set, &text);
        let redact = crate::core::redact::redact_stored_text;
        assert!(set
            .scrub_within(&text, redact, &mut Work::new(needed - 1))
            .is_err());
        assert!(set
            .scrub_within(&text, redact, &mut Work::new(needed))
            .is_ok());
        assert!(set.scrub_with(&text, redact).is_some());
        let (heavy, text) = past_the_budget();
        assert!(heavy.scrub_with(&text, redact).is_none());
    }

    /// Values every run of `a` holds (`a` × 8 to 607) and a text of `a`:
    /// each byte ends hundreds of matches, past [`SCRUB_WORK_BUDGET`].
    fn past_the_budget() -> (SecretSet, String) {
        let mut set = SecretSet::new();
        for len in 8..608 {
            set.add(&"a".repeat(len));
        }
        (set, "a".repeat(60_000))
    }

    /// KT-2343 — the forms are matched by an NFA, whose build is linear in
    /// their bytes: a DFA, which the builder picks for a few forms, grows with
    /// its states times the alphabet (a 20 KB hidden URL of `é`: 110 s).
    #[test]
    fn the_forms_are_matched_by_an_nfa() {
        let mut set = SecretSet::new();
        set.add("r13value0123");
        set.add("pin1");
        let forms = FormMatcher::new(&set.forms, &mut Work::new(usize::MAX)).unwrap();
        for matcher in [forms.anywhere, forms.tokens].into_iter().flatten() {
            assert_eq!(matcher.kind(), aho_corasick::AhoCorasickKind::ContiguousNFA);
        }
    }

    /// KT-2343 — a run the reading hid where it wrote a marker stays hidden
    /// whatever its characters: a punctuation-only password next to a known
    /// value that is also the reading's anchor (`password`, `token`,
    /// `Bearer`), and without one.
    #[test]
    fn a_punctuation_only_secret_the_reading_hid_stays_hidden() {
        let redact = crate::core::redact::redact_stored_text;
        for (value, text, kept) in [
            ("password", r#"password="!@#$%^&*()""#, "password"),
            ("password", r#"Login password: "!@#$%^&*()" end"#, "end"),
            ("token", "token=!@#$%^&*() end", "end"),
            (
                "Bearer",
                "Authorization: Bearer !@#$%^&*()",
                "Authorization",
            ),
            (
                "r12known0123456",
                r#"r12known0123456 password="!@#$%^&*()""#,
                "password",
            ),
            ("password", r#"password="!@#$%^&*()x""#, "password"),
        ] {
            assert!(
                !redact(text).contains("!@#$%^&*()"),
                "the reading hides it: {text}"
            );
            let mut set = SecretSet::new();
            set.add(value);
            let out = set.scrub_with(text, redact).unwrap();
            assert!(
                !out.contains("!@#$%^&*()") && !out.contains("^&*"),
                "{text}: {out}"
            );
            assert!(out.contains(kept) || kept == value, "{text}: {out}");
        }
    }

    /// KT-2343 — the user info of a URL in any case is hidden whole, the
    /// host kept: the slide back of a hidden run compares the text as the
    /// alignment read it, case folded.
    #[test]
    fn userinfo_in_any_case_is_hidden_whole_and_its_host_kept() {
        let redact = crate::core::redact::redact_stored_text;
        let mut known = SecretSet::new();
        known.add("r12known0123456");
        for text in [
            "https://Alice:MySecretPass99@api.example.com/v1 end",
            "See https://ALICE:r13Pass0123@API.Example.COM/v1 end",
            "See https://aLiCe:r13Pass0124@Api.example.com/v1 end",
        ] {
            for set in [SecretSet::new(), known.clone()] {
                let out = set.scrub_with(text, redact).unwrap();
                for piece in ["lice", "LICE", "LiCe", "MySecretPass99", "r13Pass012"] {
                    assert!(!out.contains(piece), "{text}: {out}");
                }
                assert!(
                    out.to_ascii_lowercase().contains("api.example.com/v1 end"),
                    "{text}: {out}"
                );
            }
        }
    }

    /// KT-2343 — every marker the stored-text reading writes is one the
    /// alignment splits on: `redact.rs` read for `***NAME***`.
    #[test]
    fn every_marker_the_reading_writes_is_listed() {
        for source in [
            include_str!("redact.rs"),
            include_str!("baseline/redact.rs"),
        ] {
            let mut rest = source;
            while let Some(at) = rest.find(MASK) {
                let after = &rest[at + MASK.len()..];
                let name: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_uppercase() || *c == '-')
                    .collect();
                if !name.is_empty() && after[name.len()..].starts_with(MASK) {
                    let marker = format!("{MASK}{name}{MASK}");
                    assert!(READING_MARKERS.contains(&marker.as_str()), "{marker}");
                }
                rest = after;
            }
        }
    }

    /// KT-2343 — each listed marker hides its span, and the words after it
    /// are kept, a word of the marker's own name (`redacted`) included.
    #[test]
    fn a_span_under_any_reading_marker_is_hidden_and_the_words_kept() {
        let secret = "r13markedsecret0123";
        let mut set = SecretSet::new();
        set.add("r12known0123456");
        for marker in READING_MARKERS {
            let text = format!("r12known0123456 Use {secret} (note: redacted in logs) end");
            let out = set
                .scrub_with(&text, |text: &str| text.replace(secret, marker))
                .unwrap();
            assert_eq!(out, "*** Use *** (note: redacted in logs) end", "{marker}");
        }
        // The reviewed shapes: a JWT the reading masks as `***REDACTED-JWT***`.
        let redact = crate::core::redact::redact_stored_text;
        for (text, kept) in [
            (
                format!("Token {JWT} (note: redacted in logs)"),
                "(note: redacted in logs)",
            ),
            (
                format!("Use {JWT} (note: redacted in logs)"),
                "(note: redacted in logs)",
            ),
            (
                format!("Use {JWT} was expected by the docs end"),
                "was expected by the docs end",
            ),
        ] {
            for set in [SecretSet::new(), set.clone()] {
                let out = set.scrub_with(&text, redact).unwrap();
                assert!(out.ends_with(kept), "{text}: {out}");
                assert!(
                    !out.contains("SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"),
                    "{out}"
                );
            }
        }
    }

    /// KT-2343 — a credential value gives what it carries in any case and
    /// spacing: the token after `bearer` or `token`, a `Basic` value's
    /// password after a tab, a URL's user and decoded password.
    #[test]
    fn a_credential_value_gives_what_it_carries_in_any_case() {
        let basic = |pair: &str| base64::engine::general_purpose::STANDARD.encode(pair);
        for (value, secret) in [
            ("BEARER r13tokUpper0123".to_string(), "r13tokUpper0123"),
            ("  Bearer r13tokSpaces0123".into(), "r13tokSpaces0123"),
            ("Bearer  r13tokTwoSpaces0123".into(), "r13tokTwoSpaces0123"),
            ("bearer r13tokLower0123".into(), "r13tokLower0123"),
            ("token r13tokToken0123".into(), "r13tokToken0123"),
            ("Token\tr13tokTab0123".into(), "r13tokTab0123"),
            (
                format!("Basic\t{}", basic("alice:r13passTab0123")),
                "r13passTab0123",
            ),
            (
                format!("basic {}, realm=prod", basic("alice:r13passRealm0123")),
                "r13passRealm0123",
            ),
            (
                "postgres://alice:r13pass%2Fdsn0123@db.example.com/app".into(),
                "r13pass/dsn0123",
            ),
            (
                "postgres://alice:r13pass%2Fdsn0123@db.example.com/app".into(),
                "r13pass%2Fdsn0123",
            ),
        ] {
            let mut set = SecretSet::new();
            add_credential_value(&mut set, &value);
            assert_eq!(
                set.scrub(&format!("use {secret} end")),
                "use *** end",
                "{value}"
            );
        }
        // A DSN's user is a word: never masked alone (round-13 review, N7).
        let mut set = SecretSet::new();
        add_credential_value(&mut set, "postgres://alice:r13pw0123@db.example.com/app");
        assert_eq!(
            set.scrub("as alice with r13pw0123 or alice:r13pw0123 end"),
            "as alice with *** or *** end"
        );
    }

    /// KT-2343 — a `.`, `-` or `~` that ends a word after a value is given
    /// back (a sentence's last `.`); glued inside a word it stays masked.
    #[test]
    fn a_sentences_last_dot_after_a_value_is_given_back() {
        let mut set = SecretSet::new();
        set.add("secretvalue123");
        for (text, read) in [
            (
                "Key is secretvalue123. Next sentence.",
                "Key is ***. Next sentence.",
            ),
            ("Key is secretvalue123.", "Key is ***."),
            (
                "Key secretvalue123~ and secretvalue123-\nend",
                "Key ***~ and ***-\nend",
            ),
            ("Key secretvalue123.tail99 end", "Key *** end"),
            ("Key secretvalue123tail.x end", "Key *** end"),
        ] {
            assert_eq!(set.scrub_with(text, drop_query).unwrap(), read, "{text}");
        }
    }

    /// Round 14 (R14-1a) — a text past [`SCRUB_MAX_BYTES`] is held back
    /// before the reading sees a byte of it.
    #[test]
    fn a_text_past_the_byte_cap_is_never_read() {
        let mut set = SecretSet::new();
        set.add("r14known0123456");
        let seen = std::cell::Cell::new(0usize);
        let read = |text: &str| {
            seen.set(seen.get() + text.len());
            text.to_string()
        };
        assert_eq!(set.scrub_with(&"a".repeat(SCRUB_MAX_BYTES + 1), read), None);
        assert_eq!(seen.get(), 0);
        assert!(set.scrub_with(&"a".repeat(SCRUB_MAX_BYTES), read).is_some());
        assert!(seen.get() > 0);
    }

    /// Round 14 (R14-5) — a marker the text already holds hides nothing: it
    /// reads as typed, whatever the set; so does a text the reading leaves
    /// as it is, whatever markers it holds (round-14 review, A8).
    #[test]
    fn a_marker_the_text_already_holds_reads_as_typed() {
        let mut known = SecretSet::new();
        known.add("r13known0123456");
        for text in [
            "See ***important*** note",
            "Rate it 5*** stars",
            "a *** b",
            "Use ***REDACTED*** here",
            "**bold** and ***both*** end",
            "Use `***` as the mask",
            "See ******word end",
            "a ****** b",
            "x ***REDACTED****** y",
            "***=*** end",
        ] {
            for set in [&SecretSet::new(), &known] {
                assert_eq!(
                    set.scrub_with(text, crate::core::redact::redact_stored_text)
                        .as_deref(),
                    Some(text)
                );
            }
        }
    }

    /// The values and header values a plugin may hold, with the secrets each
    /// carries (round-13 review, `r13_credential_cases`).
    fn credential_cases() -> Vec<(&'static str, String, Vec<&'static str>)> {
        use base64::engine::general_purpose::{
            STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD,
        };
        vec![
            ("plain token", "r13plaintok0123456".into(), vec!["r13plaintok0123456"]),
            ("Bearer", "Bearer r13bearer0123456".into(), vec!["r13bearer0123456"]),
            ("BEARER upper", "BEARER r13bearerUp0123".into(), vec!["r13bearerUp0123"]),
            (
                "Bearer params",
                "Bearer r13bearerparam01, realm=prod".into(),
                vec!["r13bearerparam01"],
            ),
            (
                "Bearer quoted",
                "Bearer \"r13bearerquote01\"".into(),
                vec!["r13bearerquote01"],
            ),
            ("ApiKey scheme", "ApiKey r13apikeytok0123".into(), vec!["r13apikeytok0123"]),
            ("Bot scheme", "Bot r13bottoken0123456".into(), vec!["r13bottoken0123456"]),
            ("SSWS scheme", "SSWS r13sswstoken0123456".into(), vec!["r13sswstoken0123456"]),
            ("SSWS short", "SSWS r13ssws".into(), vec!["r13ssws"]),
            (
                "Digest",
                "Digest username=\"alice\", realm=\"api@example.com\", nonce=\"r13nonce0123456789\", uri=\"/v1/items\", response=\"r13resp0123456789abcdef\", opaque=\"r13opaque012345\"".into(),
                vec!["r13nonce0123456789", "r13resp0123456789abcdef"],
            ),
            (
                "Basic padded",
                format!("Basic {}", STANDARD.encode("alice:r13padded01")),
                vec!["r13padded01"],
            ),
            (
                "Basic unpadded",
                format!("Basic {}", STANDARD_NO_PAD.encode("alice:r13nopad0")),
                vec!["r13nopad0"],
            ),
            (
                "Basic URL-safe",
                format!("Basic {}", URL_SAFE.encode("alice:r13p?_w>~01")),
                vec!["r13p?_w>~01"],
            ),
            (
                "Basic URL-safe unpadded",
                format!("Basic {}", URL_SAFE_NO_PAD.encode("alice:r13p?_w>~0")),
                vec!["r13p?_w>~0"],
            ),
            (
                "Basic quoted",
                format!("Basic \"{}\"", STANDARD.encode("alice:r13quotedb01")),
                vec!["r13quotedb01"],
            ),
            (
                "Basic user only, colon",
                format!("Basic {}", STANDARD.encode("r13userkey0123456:")),
                vec!["r13userkey0123456"],
            ),
            (
                "Basic user only, no colon",
                format!("Basic {}", STANDARD.encode("r13userkeynocolon01")),
                vec!["r13userkeynocolon01"],
            ),
            (
                "Basic tab",
                format!("Basic\t{}", STANDARD.encode("alice:r13tabpw01")),
                vec!["r13tabpw01"],
            ),
            (
                "DSN",
                "postgres://postgres:r13pgpass0123@db.example.com:5432/app".into(),
                vec!["r13pgpass0123"],
            ),
            (
                "DSN short password",
                "postgres://alice:r13pw@db.example.com/app".into(),
                vec!["r13pw"],
            ),
            (
                "JDBC userinfo",
                "jdbc:mysql://alice:r13jdbcui01@db.example.com:3306/app".into(),
                vec!["r13jdbcui01"],
            ),
            (
                "JDBC query",
                "jdbc:postgresql://db.example.com:5432/app?user=alice&password=r13jdbcpw01&ssl=true".into(),
                vec!["r13jdbcpw01"],
            ),
            (
                "JDBC query, short",
                "jdbc:postgresql://db.example.com:5432/app?user=alice&password=r13jq&ssl=true".into(),
                vec!["r13jq"],
            ),
            (
                "multi-host DSN",
                "postgres://alice:r13multipw01@h1.example.com:5432,h2.example.com:5432/app".into(),
                vec!["r13multipw01"],
            ),
            (
                "MongoDB SRV",
                "mongodb+srv://alice:r13mongopw01@cluster0.abcde.mongodb.net/app?retryWrites=true&w=majority".into(),
                vec!["r13mongopw01"],
            ),
            (
                "Azure storage",
                "DefaultEndpointsProtocol=https;AccountName=r13account;AccountKey=r13AccKey0123456789abcdefABCDEF==;EndpointSuffix=core.windows.net".into(),
                vec!["r13AccKey0123456789abcdefABCDEF=="],
            ),
            (
                "GCP service account",
                "{\"type\": \"service_account\", \"project_id\": \"r13-project\", \"private_key_id\": \"r13pkid0123456789abcdef\", \"private_key\": \"-----BEGIN PRIVATE KEY-----\\nr13PrivKeyBody0123456789\\n-----END PRIVATE KEY-----\\n\", \"client_email\": \"sa@r13-project.iam.gserviceaccount.com\", \"token_uri\": \"https://oauth2.googleapis.com/token\"}".into(),
                vec!["r13pkid0123456789abcdef", "r13PrivKeyBody0123456789"],
            ),
            (
                "header literal + missing env",
                "r13litmissing0123-${ENV.MISSING}".into(),
                vec!["r13litmissing0123"],
            ),
        ]
    }

    /// The 45 shapes of the round-14 review (`r14_cases`): the 28 values of
    /// [`credential_cases`], 11 more values and 6 literal default headers,
    /// as (label, header name or empty for a value, value, secrets).
    fn shape_cases() -> Vec<(String, &'static str, String, Vec<String>)> {
        let mut cases: Vec<(String, &'static str, String, Vec<String>)> = credential_cases()
            .into_iter()
            .map(|(label, value, secrets)| {
                (
                    label.to_string(),
                    "",
                    value.replace("${ENV.MISSING}", " "),
                    secrets.into_iter().map(str::to_string).collect(),
                )
            })
            .collect();
        for (label, name, value, secret) in [
            ("password=\"…\" quoted", "", "password=\"correcthorsebattery\"", "correcthorsebattery"),
            ("password='…' quoted", "", "password='correcthorsebatterx'", "correcthorsebatterx"),
            ("JSON password", "", "{\"password\": \"correcthorsebattxy\"}", "correcthorsebattxy"),
            ("OAuth2 scheme, letters", "", "OAuth2 correcthorseoauth", "correcthorseoauth"),
            ("Api-Key scheme, letters", "", "Api-Key correcthorseapik", "correcthorseapik"),
            ("Bearer, letters", "", "Bearer correcthorsebearer", "correcthorsebearer"),
            (
                "AWS SigV4",
                "",
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/iam/aws4_request, SignedHeaders=content-type;host, Signature=5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7",
                "5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7",
            ),
            ("cookie session", "", "session=correcthorsesess; theme=dark", "correcthorsesess"),
            ("sid=", "", "sid=correcthorsesidx", "correcthorsesidx"),
            ("jwt=", "", "jwt=correcthorsejwtx", "correcthorsejwtx"),
            ("pat=", "", "pat=correcthorsepatx", "correcthorsepatx"),
            ("hdr X-Api-Key literal short", "X-Api-Key", "hunter2", "hunter2"),
            ("hdr Authorization literal", "Authorization", "mysecretpass", "mysecretpass"),
            ("hdr X-Token letters", "X-Token", "hunterhunterpw", "hunterhunterpw"),
            ("hdr Cookie session", "Cookie", "session=correcthorsecook; theme=dark", "correcthorsecook"),
            ("hdr X-Pin digits", "X-Pin", "4821337712", "4821337712"),
            (
                "hdr Authorization OAuth2 letters",
                "Authorization",
                "OAuth2 correcthorseoauthh",
                "correcthorseoauthh",
            ),
        ] {
            cases.push((label.to_string(), name, value.to_string(), vec![secret.to_string()]));
        }
        cases
    }

    /// A shape of [`shape_cases`] added as a call adds it: a value with what
    /// it carries, a literal header by its name.
    fn add_shape(set: &mut SecretSet, name: &str, value: &str) {
        if name.is_empty() {
            add_credential_value(set, value);
        } else {
            add_header_literal(set, name, value);
        }
    }

    /// Round 15 (R15-4) — every secret of the 45 shapes the round-14 review
    /// listed is masked, each shape alone in the set, through the reading an
    /// agent is shown, but one: a header named as no credential holding
    /// digits only (`X-Pin: 4821337712`), the residual the review accepted.
    #[test]
    fn every_secret_a_credential_value_carries_is_masked() {
        let cases = shape_cases();
        assert_eq!(cases.len(), 45);
        let mut shown = Vec::new();
        for (label, name, value, secrets) in cases {
            let mut set = SecretSet::new();
            add_shape(&mut set, name, &value);
            for secret in secrets {
                let out = set
                    .scrub_with(
                        &format!("Sign in with {secret} end"),
                        crate::core::redact::redact_stored_text,
                    )
                    .expect("read");
                if out.contains(secret.as_str()) {
                    shown.push(label.clone());
                }
            }
        }
        assert_eq!(shown, ["hdr X-Pin digits"]);
    }

    /// The realistic descriptions of the round-13 review (`r13_realistic`).
    fn realistic(kind: &str, size: usize) -> String {
        const ALNUM: &str = "abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let chars = |state: &mut u64, len: usize, alphabet: &str| -> String {
            let all: Vec<char> = alphabet.chars().collect();
            (0..len)
                .map(|_| all[(next(state) % all.len() as u64) as usize])
                .collect()
        };
        let grow = |seed: u64, block: &dyn Fn(usize, &mut u64) -> String| {
            let mut state = seed;
            let mut text = String::new();
            let mut i = 0;
            while text.len() < size {
                text.push_str(&block(i, &mut state));
                i += 1;
            }
            text
        };
        match kind {
            "api-doc" => grow(0x1111_2222_3333_4445, &|i, s| {
                format!(
                    "## Endpoint {i}: list items\n\n`GET https://api.example.com/v1/items?limit={i}&cursor=c{i}abc&api_key=sk_test_{}`\n\n```\ncurl -H \"Authorization: Bearer sk_live_{}\" -H \"Accept: application/json\" \"https://api.example.com/v1/items/{i}?expand=owner&token={}\"\n```\n\nResponse:\n```json\n{{\"id\": {i}, \"name\": \"Item {i}\", \"password\": \"{}\", \"api_key\": \"{}\", \"url\": \"https://cdn.example.com/files/{i}.png?sig={}&exp=1700000000\"}}\n```\n\n| param | type | description |\n|---|---|---|\n| limit | int | page size, default 20 |\n| cursor | string | the next page |\n\nTokens look like ghp_{} and the JWT example is {JWT}. The plugin token r13plugtok0123456789 is the one to use.\n\n",
                    chars(s, 20, ALNUM),
                    chars(s, 24, ALNUM),
                    chars(s, 16, ALNUM),
                    chars(s, 12, ALNUM),
                    chars(s, 20, ALNUM),
                    chars(s, 32, ALNUM),
                    chars(s, 36, ALNUM),
                )
            }),
            "french" => grow(0x2222_3333_4444_5557, &|i, s| {
                let key = chars(s, 8, ALNUM);
                format!(
                    "### Accès aux données {i}\nL'URL https://docs.exemple.fr/accès/données/{i}?clé={key}&région=île-de-france est envoyée comme https://docs.exemple.fr/acc%C3%A8s/donn%C3%A9es/{i}?cl%C3%A9={key}. Le mot de passe « {} » expire en été. Voir aussi https://exemple.fr/été/{i} et https://exemple.fr/hôtel/{i}?périmètre=complet.\n\n",
                    chars(s, 10, ALNUM)
                )
            }),
            "log" => grow(0x3333_4444_5555_6667, &|i, s| {
                let mut line = format!(
                    "2026-12-14T10:{:02}:{:02}Z INFO GET https://api.example.com/v1/users/{i}?access_token={} 200 {}ms ua=\"curl/8.4\" ip=10.0.{}.{}\n",
                    i % 60,
                    (i * 7) % 60,
                    chars(s, 32, ALNUM),
                    i % 900,
                    i % 255,
                    i % 7
                );
                if i % 10 == 0 {
                    line.push_str(&format!(
                        "2026-12-14T10:00:00Z DEBUG Authorization: Bearer {JWT}\n"
                    ));
                }
                if i % 15 == 0 {
                    line.push_str(&format!(
                        "2026-12-14T10:00:00Z WARN login failed password={} user=u{i}\n",
                        chars(s, 12, ALNUM)
                    ));
                }
                line
            }),
            "dotenv" => grow(0x4444_5555_6666_7779, &|i, s| {
                format!(
                    "KEY_{i}=value{}\nDB_PASSWORD_{i}={}\nDATABASE_URL_{i}=postgres://user{i}:{}@db{i}.internal:5432/app\nAPI_TOKEN_{i}={}\n",
                    chars(s, 16, ALNUM),
                    chars(s, 14, ALNUM),
                    chars(s, 12, ALNUM),
                    chars(s, 24, ALNUM)
                )
            }),
            "cjk" => grow(0x5555_6666_7777_8889, &|i, s| {
                format!(
                    "接口 {i}：https://api.example.cn/数据/{i}?令牌={} 返回 JSON。密码：{}。参见 https://文档.example.cn/指南/{i}\n",
                    chars(s, 16, ALNUM),
                    chars(s, 10, ALNUM)
                )
            }),
            "webhooks" => grow(0x6666_7777_8888_9991, &|i, s| {
                format!(
                    "Channel {i}: https://hooks.slack.com/services/T{}/B{}/{} (alerts)\n",
                    chars(s, 8, "ABCDEFGHJKLMNPQRSTUVWXYZ0123456789"),
                    chars(s, 8, "ABCDEFGHJKLMNPQRSTUVWXYZ0123456789"),
                    chars(s, 24, ALNUM)
                )
            }),
            "url-list" => grow(0x7777_8888_9999_aaa3, &|i, s| {
                format!(
                    "- https://api.example.com/v1/search?q=item{i}&page={}&sort=asc\n",
                    chars(s, 3, "0123456789")
                )
            }),
            _ => grow(0x8888_9999_aaaa_bbb5, &|i, _| {
                format!("The service returns page {i} of the items; see the endpoint docs and the café menu. ")
            }),
        }
    }

    /// Round 15 (R15-4) — with the 45 shapes and eight ordinary headers in
    /// one set, a provider's setup guide naming every scheme and key word, a
    /// line repeating the headers and eight realistic 20 KB descriptions
    /// lose no word to the masking against the values masked whole, and show
    /// no secret (round-14 review, G4b).
    #[test]
    fn credential_values_mask_no_ordinary_word() {
        let read = crate::core::redact::redact_stored_text;
        let headers = [
            ("X-Version", "2"),
            ("Accept", "application/json"),
            ("User-Agent", "kronn-cli"),
            ("Accept-Encoding", "gzip, deflate, br"),
            ("Accept-Language", "en, fr, de"),
            ("Cache-Control", "public, max-age=3600"),
            ("X-Flags", "a b"),
            ("X-Tenant", "r14tenantlit0123"),
        ];
        let header_text = "Use version 2 with application/json from kronn-cli; send gzip, deflate, br; languages en, fr, de; cache public, max-age=3600; flags a b; tenant r14tenantlit0123 end";
        let provider = "Setup guide. Paste the service_account JSON: type, project_id, private_key, client_email and token_uri (https://oauth2.googleapis.com/token). \
            Connect to PostgreSQL with DATABASE_URL; the default username is postgres and the database app on db.example.com port 5432. \
            For Azure use DefaultEndpointsProtocol=https and EndpointSuffix core.windows.net with your AccountName. \
            MongoDB Atlas: cluster0.abcde.mongodb.net with retryWrites=true. Digest auth sends username, realm, nonce, uri and response; the realm is api@example.com. \
            Okta uses the SSWS scheme, Discord the Bot scheme, others ApiKey, OAuth2, Api-Key or Bearer with realm=prod; AWS signs with AWS4-HMAC-SHA256, a Credential and a Signature. \
            The JDBC URL takes user, password and ssl=true; the cookie holds a session, a sid, a jwt or a pat. Send gzip, deflate, br; en, fr, de; public, max-age=3600. End.";
        let mut texts = vec![provider.to_string(), header_text.to_string()];
        for kind in [
            "api-doc", "french", "log", "dotenv", "cjk", "webhooks", "url-list", "prose",
        ] {
            texts.push(realistic(kind, 20_000));
        }
        let words = |text: &str| -> std::collections::BTreeMap<String, i64> {
            let mut map = std::collections::BTreeMap::new();
            for word in text
                .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
                .filter(|word| !word.is_empty())
            {
                *map.entry(word.to_string()).or_insert(0) += 1;
            }
            map
        };
        let secrets: Vec<String> = shape_cases()
            .into_iter()
            .flat_map(|(_, _, _, secrets)| secrets)
            .collect();
        let mut whole = SecretSet::new();
        let mut set = SecretSet::new();
        for (_, name, value, _) in shape_cases() {
            if name.is_empty() {
                whole.add(&value);
            }
            add_shape(&mut set, name, &value);
        }
        for (name, value) in headers {
            add_header_literal(&mut set, name, value);
        }
        let mut lost: std::collections::BTreeMap<String, i64> = Default::default();
        for text in &texts {
            let base = words(&whole.scrub_with(text, read).expect("read"));
            let out = set.scrub_with(text, read).expect("read");
            let mine = words(&out);
            for (word, count) in &base {
                let gone = count - mine.get(word).copied().unwrap_or(0);
                if gone > 0
                    && word != "r14tenantlit0123"
                    && !secrets.iter().any(|secret| secret.contains(word.as_str()))
                {
                    *lost.entry(word.clone()).or_default() += gone;
                }
            }
            for secret in &secrets {
                assert!(!out.contains(secret.as_str()), "{secret} shown");
            }
        }
        assert_eq!(lost, Default::default());
        assert_eq!(
            set.scrub_with(header_text, read).as_deref(),
            Some("Use version 2 with application/json from kronn-cli; send gzip, deflate, br; languages en, fr, de; cache public, max-age=3600; flags a b; tenant *** end")
        );
    }

    /// Round 14 (R14-6) — a literal header value read by its name masks the
    /// credentials it carries and none of the ordinary words (round-13
    /// review, O1); round 15 (R15-4): a word after another is no credential
    /// under a header that names none (`gzip, deflate`).
    #[test]
    fn literal_header_values_give_only_their_credentials() {
        let mut set = SecretSet::new();
        for (name, value) in [
            ("Accept", "application/json"),
            ("X-Version", "2"),
            ("User-Agent", "kronn-cli"),
            ("X-Date", "2024-10-01"),
            ("Accept-Encoding", "gzip, deflate"),
            ("Accept-Language", "en-US"),
            ("Cache-Control", "no-cache"),
            ("X-Tenant", "r13tenantlit0123"),
            ("Authorization", "Basic YWxpY2U6cjEzbGl0cHcwMQ=="),
        ] {
            add_header_literal(&mut set, name, value);
        }
        let text = "Use version 2 (2024-10-01) with application/json, gzip, deflate and en-US from kronn-cli, no-cache; tenant r13tenantlit0123, pass r13litpw01 end";
        assert_eq!(
            set.scrub_with(text, crate::core::redact::redact_stored_text)
                .as_deref(),
            Some("Use version 2 (2024-10-01) with application/json, gzip, deflate and en-US from kronn-cli, no-cache; tenant ***, pass *** end")
        );
    }

    /// Round 15 (R15-4) — the round-14 review's rules one by one: a scheme
    /// word is never a credential itself; `password=` before a quoted value
    /// is a key, not base64 padding; a key part `sid`, `jwt`, `pat` names a
    /// secret, a word holding them does not; a URL is never a credential by
    /// its position.
    #[test]
    fn credential_positions_follow_the_explicit_lists() {
        let masked = |value: &str, text: &str| {
            let mut set = SecretSet::new();
            add_credential_value(&mut set, value);
            set.scrub(text)
        };
        assert_eq!(
            masked(
                "OAuth2 correcthorseoauth",
                "use OAuth2 with correcthorseoauth end"
            ),
            "use OAuth2 with *** end"
        );
        assert_eq!(
            masked(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/2015",
                "sign AWS4-HMAC-SHA256 end"
            ),
            "sign AWS4-HMAC-SHA256 end"
        );
        assert_eq!(
            masked(
                "password=\"correcthorsebattery\"",
                "use correcthorsebattery end"
            ),
            "use *** end"
        );
        assert_eq!(masked("x_sid=hunterhunt", "a hunterhunt end"), "a *** end");
        assert_eq!(masked("pat=hunterhunt", "a hunterhunt end"), "a *** end");
        assert_eq!(
            masked("path=hunterhunt", "a hunterhunt end"),
            "a hunterhunt end"
        );
        assert_eq!(masked("Bearer abc", "a abc end"), "a abc end");
        assert_eq!(
            masked("gzip deflate", "send gzip, deflate end"),
            "send gzip, deflate end"
        );
        assert_eq!(
            masked(
                "token https://example.com/cb",
                "see https://example.com/cb end"
            ),
            "see https://example.com/cb end"
        );
    }

    /// Round 16 (round-15 review, F1) — what follows a scheme or a key
    /// naming a secret is a value, never a key: a base64 token whose letters
    /// hold `key` (`MkEy`) is masked with its password, padded once or twice,
    /// after `Basic`, `"token":` or `password=`, and standing alone; the
    /// `realm=prod` after it is no credential, whether the token decodes to
    /// `user:password` with one `=` or to a word with two (round-16 review,
    /// N3).
    #[test]
    fn a_padded_base64_token_holding_a_key_word_is_masked() {
        let padded = "YWxpY2U6MkEyc2VjcmV0IQ==";
        let once = "YWxpY2U6MkEyc2VjcmV0IXg=";
        let word = "cjE2MkEyYmVhcmVyMA==";
        for (value, token, password) in [
            (format!("Basic {padded}"), padded, "2A2secret!"),
            (format!("Basic {once}"), once, "2A2secret!x"),
            (format!("{{\"token\": \"{padded}\"}}"), padded, "2A2secret!"),
            (format!("password=\"{padded}\""), padded, "2A2secret!"),
            (format!("Basic {padded}, realm=prod"), padded, "2A2secret!"),
            (format!("Basic {once}, realm=prod"), once, "2A2secret!x"),
            (format!("Bearer {word}, realm=prod"), word, "r162A2bearer0"),
            (once.to_string(), once, "2A2secret!x"),
        ] {
            for name in ["", "Authorization"] {
                let mut set = SecretSet::new();
                add_shape(&mut set, name, &value);
                assert_eq!(
                    set.scrub(&format!("Echo {token} pw {password} realm prod end")),
                    "Echo *** pw *** realm prod end",
                    "{name}: {value}"
                );
            }
        }
    }

    /// Round 16 (round-16 review, S1, N1, N2) — `<key>=` before a quoted
    /// value opens it after a scheme word too (`Token token="…"`, `OAuth
    /// oauth_token="…"`, `Digest response="…"`), under a header naming a
    /// credential, one naming nothing and as a value; the key's name is no
    /// credential, so it stays a word. A quote closing a token leaves it a
    /// token, and a token that decodes to `user:password` opens no value:
    /// the word after it stays.
    #[test]
    fn a_key_before_a_quoted_value_opens_it_after_a_scheme_too() {
        for (value, secret) in [
            ("Token token=\"opensesame\"", "opensesame"),
            (
                "OAuth oauth_token=\"opensesamex\", oauth_version=\"1.0\"",
                "opensesamex",
            ),
            (
                "OAuth oauth_consumer_key=\"ck0123456789\", oauth_nonce=\"opensesamey\"",
                "ck0123456789",
            ),
            (
                "Digest response=\"opensesamez\", username=\"alice\"",
                "opensesamez",
            ),
        ] {
            for name in ["", "Authorization", "X-Trace"] {
                let mut set = SecretSet::new();
                add_shape(&mut set, name, value);
                assert_eq!(
                    set.scrub(&format!(
                        "Keys token= oauth_token= oauth_consumer_key= response= stay; echo {secret} end"
                    )),
                    "Keys token= oauth_token= oauth_consumer_key= response= stay; echo *** end",
                    "{name}: {value}"
                );
            }
        }
        let mut set = SecretSet::new();
        add_header_literal(&mut set, "X-Trace", "\"r16Keyring0123abc=\"");
        add_credential_value(&mut set, "YWxpY2U6MkEyc2VjcmV0IXg= backup");
        assert_eq!(
            set.scrub("Echo r16Keyring0123abc= and 2A2secret!x, backup end"),
            "Echo *** and ***, backup end"
        );
    }

    /// The rows of a table `names | value | secrets | words` read wrong: each
    /// name (`.` for a value alone) adds the value, after which its secrets
    /// read `***` and its words stay.
    fn wrong_rows(table: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        for row in table.lines().filter(|row| !row.trim().is_empty()) {
            let fields: Vec<&str> = row.split('|').map(str::trim).collect();
            let secrets: Vec<&str> = fields[2].split_whitespace().collect();
            let text = format!("Echo {} | {} end", secrets.join(" "), fields[3]);
            let stars = vec!["***"; secrets.len()].join(" ");
            for name in fields[0].split_whitespace() {
                let mut set = SecretSet::new();
                add_shape(&mut set, name.trim_matches('.'), fields[1]);
                let read = set.scrub(&text);
                if read != format!("Echo {stars} | {} end", fields[3]) {
                    wrong.push(format!("{name}: {} -> {read}", fields[1]));
                }
            }
        }
        wrong
    }

    /// Round 20 (Argon's round-20 review, findings 1 to 3) — a quote opens a
    /// value only where the value's quoted spans say so: a token before the
    /// quote closing its span is masked (`auth="Bearer <base64>="`), with or
    /// without positions; an empty `key=""` names nothing, so the next key's
    /// value is masked and its name kept; a padded token after a scheme names
    /// no key, so the word after it stays, while `Token token= <value>` and
    /// any key name read as one still mask the value.
    #[test]
    fn a_quote_opens_a_value_only_where_the_quoted_spans_say_so() {
        let wrong = wrong_rows(
            r#"
. Authorization X-Trace | auth="Bearer MkEyc2VjcmV0MTI=" | MkEyc2VjcmV0MTI= | Bearer
X-Auth | "Bearer MkEyc2VjcmV0MTI=" | MkEyc2VjcmV0MTI= 2A2secret12 | Bearer
X-Trace | "prefix MkEyc2VjcmV0MTI=" | MkEyc2VjcmV0MTI= | prefix
. Authorization X-Trace | OAuth oauth_token="", oauth_consumer_key="opensesame" | opensesame | oauth_token= oauth_consumer_key=
. Authorization | password="" token="opensesamq" | opensesamq | password= token=
. Authorization X-Trace | Bearer MkEyc2VjcmV0MTI= realm=prod | MkEyc2VjcmV0MTI= 2A2secret12 | realm prod
. Authorization X-Trace | Bearer MkEyc2VjcmV0MTI= backup | MkEyc2VjcmV0MTI= 2A2secret12 | backup
. Authorization X-Trace | Token token= opensesame | opensesame | Token
. Authorization | "Bearer abcdKEYefgh=" backup | abcdKEYefgh= | backup
X-Trace | pre r20_KEY-secret01='tail' | r20_KEY-secret01= | pre tail
. Authorization | Token it's token='opensesame' | opensesame | Token
. Authorization | Token keyring2= opensesame | opensesame | Token
. Authorization | Token r20_keyring= opensesame | opensesame | Token
. Authorization | Token keyring= opensesame | opensesame | Token
. Authorization | Token oauth2token= opensesame | opensesame | Token
. Authorization | Digest response= opensesame | opensesame | Digest
"#,
        );
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Round 21 (Argon's round-21 review, findings 1 to 3, Claude's r21-a) —
    /// a quoted value of references, spaces or separators only is empty, so
    /// a word after it stays; before a quote opening a value, `key=` is that
    /// key whatever its letters and whatever came before; an escaped quote
    /// bounds nothing, nor does a quote glued before a letter or digit
    /// (`realm="abc, password="`); a padded token glued to an opening quote
    /// is masked too.
    #[test]
    fn a_quoted_value_is_read_through_escapes_references_and_key_letters() {
        let wrong = wrong_rows(
            r#"
. Authorization X-Trace | OAuth oauth_token="${ENV.OAUTH_TOKEN}", oauth_consumer_key="opensesame" | opensesame | OAuth oauth_consumer_key=
. Authorization X-Trace | Digest nonce="${ENV.NONCE}", response="opensesame" | opensesame | Digest
. Authorization X-Trace | OAuth oauth_token=" ", oauth_consumer_key="opensesame" | opensesame | OAuth
. Authorization | password="\n" token="opensesamq" | opensesamq | password= token=
. Authorization | password="," token="opensesamq" | opensesamq | password= token=
. Authorization X-Trace | token="${ENV.T}" realm=prod | | realm prod
. Authorization | token="," realm=prod | | realm prod
. Authorization X-Trace | OAuth oauth_token=${ENV.OAUTH_TOKEN}, oauth_consumer_key="opensesame" | opensesame | OAuth
. Authorization | Authorization: token="opensesame" | opensesame | Authorization
. Authorization X-Trace | Digest nonce123456="opensesame" | opensesame | Digest
. Authorization X-Trace | Digest responseresponsexyz="opensesame" | opensesame | Digest
. Authorization X-Trace | OAuth oauthNonce1="opensesame" | opensesame | OAuth
. Authorization X-Trace | OAuth clientAuthAssertion="opensesame" | opensesame | OAuth
. Authorization X-Auth | keyring2abc="opensesame" | opensesame |
. Authorization X-Trace | Digest realm="Acme \"", response="opensesame" | opensesame | Digest Acme
. Authorization X-Trace | Digest realm="5\"!", response="opensesame" | opensesame | Digest
. Authorization X-Trace | Digest username="bob\"", password="opensesame" | opensesame | Digest bob
. Authorization | realm="a\"", token="abcdKEYefg1h=", x="y" | abcdKEYefg1h= | realm=
. Authorization X-Trace | Digest realm="abc, password="opensesame" | opensesame | Digest
. Authorization | {\"password\":\"opensesame\"} | opensesame | password
. Authorization X-Trace | Bearer MkEyc2VjcmV0MTI="opensesame" | MkEyc2VjcmV0MTI= opensesame | Bearer
. Authorization X-Trace | Digest realm="C:\\", response="opensesame" | opensesame | Digest
"#,
        );
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Round 16 (round-15 review, F2) — a signing scheme is a word of an
    /// exact list: `hmac-<secret>` names no scheme, so it is masked as the
    /// token it is, after `Bearer` or alone under a header naming nothing;
    /// `HMAC-MD5` and `HMAC-SHA224` are on it, so a header naming them stays
    /// a word (round-16 review, N4).
    #[test]
    fn a_signing_scheme_is_a_word_of_an_exact_list() {
        for word in [
            "HMAC-MD5",
            "HMAC-SHA1",
            "hmac-sha224",
            "hmac-sha256",
            "HMAC-SHA384",
            "hmac-sha512",
            "AWS4-HMAC-SHA256",
            "ACS3-HMAC-SHA256",
            "TC3-HMAC-SHA256",
            "EG1-HMAC-SHA256",
            "SDK-HMAC-SHA256",
        ] {
            assert!(scheme_word(word), "{word}");
        }
        for word in [
            "hmac-sk_live_r16secret0123",
            "aws4-hmac-r16secretkey0123",
            "hmac-9f8e7d6c5b4a3210",
            "hmac-",
            "aws4-hmac-sha256x",
        ] {
            assert!(!scheme_word(word), "{word}");
        }
        let mut set = SecretSet::new();
        add_credential_value(&mut set, "Bearer hmac-9f8e7d6c5b4a3210");
        add_header_literal(&mut set, "X-Trace", "hmac-sk_live_r16secret0123");
        add_header_literal(&mut set, "X-Sig-Alg", "HMAC-MD5");
        add_header_literal(&mut set, "X-Sig-Alg", "HMAC-SHA224");
        assert_eq!(
            set.scrub("Echo hmac-9f8e7d6c5b4a3210 and hmac-sk_live_r16secret0123, signed HMAC-MD5 or HMAC-SHA224 end"),
            "Echo *** and ***, signed HMAC-MD5 or HMAC-SHA224 end"
        );
    }

    /// Round 16 (round-15 review, F3) — a header name says it carries a
    /// credential by its parts, measured on 101 names that carry one and 68
    /// that do not (the substring rule with `api` named 16 of the first 65):
    /// one credential name missed, two plain ones named. A literal
    /// `X-Api-Version: 2` leaves every `2` of an answer; a part ending in a
    /// credential word (`X-DbPassword`, round-16 review, S2), holding a long
    /// one (`X-PasswordValue`, verification review, n3) or ending in a short
    /// one before digits or a value suffix (`X-KeyValue`, `X-DbPass`,
    /// r18-a; `X-KeyV2`, `X-AuthHeader`, r19-b) names one, so its bare value
    /// is masked.
    #[test]
    fn a_header_name_names_a_credential_by_its_parts() {
        let carrying: Vec<&str> =
            "Authorization Proxy-Authorization Cookie X-Api-Key Api-Key ApiKey apikey \
            X-ApiKey X-Api-Token X-Auth-Token X-Access-Token Access-Token X-Auth-Key \
            X-Auth X-Secret X-Client-Secret X-Api-Secret X-Session-Id X-Session-Token \
            X-Signature X-Hub-Signature X-Hub-Signature-256 Stripe-Signature \
            X-Slack-Signature X-Twilio-Signature X-Signature-Ed25519 X-Password X-Pass \
            X-User-Password X-Passphrase X-Passcode Ocp-Apim-Subscription-Key \
            X-Goog-Api-Key X-Amz-Security-Token X-Csrf-Token X-Xsrf-Token X-Vault-Token \
            X-Consul-Token Private-Token Job-Token X-Gitlab-Token X-Figma-Token \
            X-Shopify-Access-Token X-Algolia-API-Key X-RapidAPI-Key X-Riot-Token \
            X-Postmark-Server-Token X-Api-Auth X-Access-Key X-Secret-Key X-App-Key \
            X-AppKey X-MBX-APIKEY X-CMC_PRO_API_KEY DD-API-KEY DD-APPLICATION-KEY \
            Circle-Token X-Plex-Token X-Sentry-Auth X-TrackerToken X-AuthToken Token \
            X-Token X-Key Key X-Webhook-Secret X-Authorization Authentication \
            X-JWT-Assertion X-Upload-Token X-SessionId X-Cisco-Meraki-API-Key \
            X-TBA-Auth-Key X-Functions-Key X-DbPassword X-UserPassword X-SmtpPasswd \
            X-AdminPwd X-UserSession X-BasicAuth X-OAuth X-Api-Keys X-PasswordValue \
            X-SessionValue X-TokenValue X-SecretRef X-CookieJar X-Key2 X-AccessKey2 \
            X-KeyValue X-AuthCode X-PwdValue X-Pwd2 X-DbPass X-SmtpPass2 X-KeyV2 X-AuthV2 \
            X-JwtV2 X-KeyHash X-AuthHeader X-Honeycomb-Team"
                .split_whitespace()
                .collect();
        let plain: Vec<&str> =
            "Accept Accept-Encoding Accept-Language Content-Type User-Agent Cache-Control \
            X-Api-Version Api-Version X-GitHub-Api-Version X-Api-Format X-Api-Client \
            X-Api-User X-Request-Id X-Correlation-Id X-Tenant X-Tenant-Id X-Region \
            X-Version If-None-Match X-Requested-With Origin Referer X-Forwarded-For \
            X-Client-Version X-Client-Id X-Trace X-Trace-Id X-Cloud-Trace-Context X-Date \
            X-Amz-Date X-Amz-Content-Sha256 X-Flags X-Pin X-Keyboard-Layout \
            X-Passthrough X-Author X-Cache-Bypass X-Passenger-Id X-Goog-User-Project \
            X-Goog-Api-Client Notion-Version OpenAI-Organization OpenAI-Beta \
            Anthropic-Version Anthropic-Beta LinkedIn-Version X-Restli-Protocol-Version \
            Dropbox-API-Select-User Dropbox-API-Path-Root X-Ms-Version X-Ms-Date \
            Idempotency-Key X-Idempotency-Key Prefer X-Http-Method-Override \
            X-Forwarded-Proto DNT X-B3-TraceId Traceparent X-Request-Timeout \
            X-Workspace-Id X-Organization-Id X-Project-Id X-Account-Id X-Customer-Id \
            X-Authority X-Keystone X-Compass-Heading"
                .split_whitespace()
                .collect();
        assert_eq!((carrying.len(), plain.len()), (101, 68));
        let missed: Vec<&str> = carrying
            .iter()
            .copied()
            .filter(|name| !credential_header_name(name))
            .collect();
        let named: Vec<&str> = plain
            .iter()
            .copied()
            .filter(|name| credential_header_name(name))
            .collect();
        assert_eq!(missed, ["X-Honeycomb-Team"]);
        assert_eq!(named, ["Idempotency-Key", "X-Idempotency-Key"]);
        let mut set = SecretSet::new();
        for (name, value) in [
            ("X-Api-Version", "2"),
            ("X-Api-Format", "json"),
            ("X-GitHub-Api-Version", "2022-11-28"),
        ] {
            add_header_literal(&mut set, name, value);
        }
        let answer =
            r#"{"page": 2, "items": [{"id": 2}], "format": "json", "since": "2022-11-28"}"#;
        assert_eq!(set.scrub(answer), answer);
        add_header_literal(&mut set, "X-DbPassword", "correcthorsebattery");
        add_header_literal(&mut set, "X-PasswordValue", "correcthorsestaple");
        add_header_literal(&mut set, "X-SessionValue", "correcthorsesession");
        add_header_literal(&mut set, "X-KeyValue", "correcthorsekeyring");
        add_header_literal(&mut set, "X-DbPass", "correcthorsepass");
        assert_eq!(
            set.scrub("login failed for correcthorsebattery, correcthorsestaple and correcthorsesession end"),
            "login failed for ***, *** and *** end"
        );
        assert_eq!(
            set.scrub("denied: correcthorsekeyring, correcthorsepass end"),
            "denied: ***, *** end"
        );
    }

    /// Round 18 (verification review, r18-b, tightened by r19-a) — a long
    /// credential word qualified by a setting (`X-Session-Affinity`,
    /// `X-TokenLimit`) names a setting: a boolean, an integer of at most 4
    /// digits or a setting word, case aside, stays a word of the answer. Any
    /// other value (`hunter2`, `482133`, `abc12`), or a name with another
    /// credential part, the setting before the word or the word inside a
    /// longer part, is still masked.
    #[test]
    fn a_credential_word_qualified_by_a_setting_keeps_a_short_value() {
        let mut set = SecretSet::new();
        for (name, value) in [
            ("X-SessionAffinity", "true"),
            ("X-Session-Affinity", "sticky"),
            ("X-TokenLimit", "4096"),
            ("X-Signature-Version", "2"),
            ("X-CookiePolicy", "Strict"),
            ("X-Passwordless", "on"),
        ] {
            add_header_literal(&mut set, name, value);
        }
        let answer =
            r#"{"sticky": true, "limit": 4096, "version": 2, "policy": "Strict", "on": 1}"#;
        assert_eq!(set.scrub(answer), answer);
        for (name, value) in [
            ("X-Session-Mode", "r18mode0123abc"),
            ("X-Session-Mode", "correcthorse"),
            ("X-Session-Mode", "a:secr3"),
            ("X-Password-Type", "hunter2"),
            ("X-Passcode-Length", "482133"),
            ("X-Session-Mode", "abc12"),
            ("X-Session-Mode", "x9k2"),
            ("X-Token-Limit-Secret", "hunt2x"),
            ("X-Version-Token", "tok123"),
            ("X-DbPassword-Mode", "hunt3r"),
            ("X-DbPasswordMode", "hunt4r"),
        ] {
            let mut set = SecretSet::new();
            add_header_literal(&mut set, name, value);
            assert_eq!(
                set.scrub(&format!("Echo {value} end")),
                "Echo *** end",
                "{name}: {value}"
            );
        }
    }

    /// Round 16 (round-15 review, F4) — a run of markers the text holds is
    /// never hidden, whatever else the reading hides: beside a query or a
    /// password the reading drops, the text reads as the reading alone,
    /// the word after `******` kept.
    #[test]
    fn a_marker_run_reads_as_typed_beside_what_the_reading_hides() {
        let read = crate::core::redact::redact_stored_text;
        for text in [
            "See ******word and https://api.example.com/items?k=1 end",
            "See ******word and password=hunter2hunter end",
            "x ***REDACTED******word and password=hunter2hunter end",
        ] {
            assert_ne!(read(text), text);
            assert!(read(text).contains("******word and "), "{text}");
            assert_eq!(
                SecretSet::new().scrub_with(text, read),
                Some(read(text)),
                "{text}"
            );
        }
    }

    /// Round 16 (round-15 review, F5) — a URL's user info gives its password
    /// whatever the name of the literal header holding it; a URL with none
    /// gives nothing.
    #[test]
    fn a_url_password_in_any_literal_header_is_masked() {
        let mut set = SecretSet::new();
        add_header_literal(
            &mut set,
            "X-Target",
            "https://alice:r16urlpass0123@api.example.com/v1",
        );
        add_header_literal(&mut set, "X-Callback", "https://hooks.example.com/r16/cb");
        assert_eq!(
            set.scrub("pw r16urlpass0123 for alice at https://hooks.example.com/r16/cb end"),
            "pw *** for alice at https://hooks.example.com/r16/cb end"
        );
    }

    /// Round 15 (R15-2) — `scrub` keeps only where the longest occurrence
    /// from each byte ends: forms that overlap themselves (a^20 to a^300)
    /// over 200 000 `a` give 56 million occurrences, which stop at
    /// [`SCRUB_WORK_BUDGET`] and show nothing, not even the words after them;
    /// below it, the union is masked.
    #[test]
    fn self_overlapping_forms_stop_at_the_work_budget() {
        let mut set = SecretSet::new();
        let value: Vec<String> = (20..=300).map(|n| "a".repeat(n)).collect();
        add_credential_tokens(&mut set, &value.join(" "), false);
        assert_eq!(
            set.scrub(&format!("{} visible end", "a".repeat(200_000))),
            "***"
        );
        assert_eq!(
            set.scrub(&format!("x {} end", "a".repeat(1000))),
            "x *** end"
        );
    }

    /// Round 14 (D1) — two values that overlap in the text are masked as
    /// one, their union, whichever comes first; values that only touch keep
    /// a mask each, as one replaced after the other.
    #[test]
    fn overlapping_values_are_masked_together() {
        for (values, text, read) in [
            (
                ["abcdefgh12", "cdefgh1234567890"],
                "K abcdefgh1234567890 end",
                "K *** end",
            ),
            (
                ["abcdefgh1234", "1234wxyz5678"],
                "K abcdefgh1234wxyz5678 end",
                "K *** end",
            ),
            (
                ["abcdefgh1234", "abcdefgh1234wxyz"],
                "K abcdefgh1234wxyz end",
                "K *** end",
            ),
            (
                ["abcdefgh12", "wxyz5678ab"],
                "K abcdefgh12wxyz5678ab end",
                "K ****** end",
            ),
        ] {
            let mut set = SecretSet::new();
            for value in values {
                set.add(value);
            }
            assert_eq!(set.scrub(text), read, "{values:?}");
        }
    }

    /// Round 14 (R14-1b) — `scrub` reads the text once whatever the number
    /// of forms: 8000 values (32000 forms) on 1 MB. Replaced one form after
    /// the other, the forms times the text took 2.8 s in release.
    #[test]
    fn scrub_reads_a_text_once_for_all_the_forms() {
        let mut state: u64 = 0xABCD_1234_5678_9ABC;
        let mut set = SecretSet::new();
        let values: Vec<String> = (0..8000)
            .map(|_| {
                format!(
                    "Zv{}",
                    drawn(&mut state, 12, "abcdefghjkmnpqrstuvwxyz23456789")
                )
            })
            .collect();
        for value in &values {
            set.add(value);
        }
        let mut text = realistic("prose", 1_000_000);
        for value in values.iter().take(50) {
            text.push_str(value);
            text.push(' ');
        }
        let started = std::time::Instant::now();
        let out = set.scrub(&text);
        let took = started.elapsed();
        assert!(values
            .iter()
            .take(50)
            .all(|value| !out.contains(value.as_str())));
        assert!(out.starts_with("The service returns page 0 of the items"));
        assert!(took < std::time::Duration::from_secs(20), "{took:?}");
    }
}
