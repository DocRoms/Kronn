//! Tolerant reading of `config.toml` (KT-1513).
//!
//! A value this build does not know (a variant a newer build or an unmerged
//! branch wrote, a key it never had) must cost that one value, never the whole
//! configuration. [`read`] drops what fails to deserialize one value at a time,
//! reports it, and remembers the original so the next save writes it back.
//! [`salvage_sections`] does the same for a file whose TOML is broken: every
//! table that still parses is kept.

use super::crypto;
use crate::models::AppConfig;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use toml::Value;

/// Top-level keys of `AppConfig` that carry settings. A file holding none of
/// them is not a Kronn configuration, whatever else it holds.
const SECTIONS: &[&str] = &[
    "server",
    "tokens",
    "scan",
    "agents",
    "comfyui",
    "language",
    "ui_language",
    "stt_model",
    "tts_voices",
    "disabled_agents",
    "secret_themes",
    "unlocked_profiles",
    "disabled_auto_skills",
    "embed_allowed_origins",
    "audit_reverify_cron",
    "audit_briefing_docs",
];

/// Fields `AppConfig` reads but never writes back: removing one changes the
/// config in memory but not what is serialized, so they are not "unknown".
const READ_ONLY: &[&[&str]] = &[
    &["encryption_secret"],
    &["tokens", "anthropic"],
    &["tokens", "openai"],
    &["tokens", "google"],
];

/// What a save writes back unchanged because this build could not hold it.
#[derive(Debug, Clone, PartialEq)]
pub enum Preserved {
    /// A value at a place: the key path and what was there.
    Value(Vec<String>, Value),
    /// A list element, whole and verbatim: the key path of the list and the
    /// element, appended back to the list.
    Element(Vec<String>, Value),
}

impl Preserved {
    fn path(&self) -> &[String] {
        match self {
            Preserved::Value(path, _) | Preserved::Element(path, _) => path,
        }
    }
}

/// Everything a save must write back, with the config as it was loaded: the
/// reference that tells "the user changed this place" from "nobody touched it".
#[derive(Debug, Clone, Default)]
pub struct Kept {
    /// Read from `config.toml` at the load: written back there on a save.
    pub entries: Vec<Preserved>,
    /// Read from the encrypted shelter at the boot: they live nowhere else, and
    /// are never written to `config.toml`.
    pub sheltered: Vec<Preserved>,
    pub baseline: toml::Table,
}

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.sheltered.is_empty()
    }
}

#[derive(Debug)]
pub struct Reading {
    pub config: AppConfig,
    /// Values dropped because this build cannot read them: `path (why)`.
    pub ignored: Vec<String>,
    /// Keys this build has no field for: `path`.
    pub unknown: Vec<String>,
    /// What a save must write back when the config no longer holds it.
    pub kept: Kept,
    /// `encryption_secret` was present but unreadable. The caller must treat
    /// the file as damaged: the key is what everything else depends on. The
    /// value itself is never kept: it is not a setting, and the damaged file
    /// is set aside once.
    pub key_unreadable: bool,
    /// Something ignored or unknown sits on a credential path.
    credential_left: bool,
}

impl Reading {
    /// One sentence for the user, `None` when the file was read as is.
    pub fn notice(&self) -> Option<String> {
        if self.ignored.is_empty() && self.unknown.is_empty() {
            return None;
        }
        let mut parts = Vec::new();
        if !self.ignored.is_empty() {
            parts.push(format!(
                "could not understand {} (ignored, the value stays in the file)",
                self.ignored.join("; ")
            ));
        }
        if !self.unknown.is_empty() {
            parts.push(format!(
                "does not know {} (kept in the file)",
                self.unknown.join(", ")
            ));
        }
        let credentials = if self.credential_left {
            " A credential among them stays in config.toml until the encrypted store holds the \
             credentials; from then on it is kept encrypted with this instance's key in \
             config.toml.preserved.enc and no longer written to config.toml."
        } else {
            ""
        };
        Some(format!(
            "This Kronn {}. Every other setting was loaded.{credentials}",
            parts.join(" and ")
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Seg {
    Key(String),
    Idx(usize),
}

/// The longest key name that is looked at: past it a name is masked without any
/// pattern running on it (a setting's name is a few words; a name this long is a
/// token, a blob or an attack on the matcher). Every other rule of
/// [`secret_name`] therefore runs on at most this many characters, so the whole
/// matcher is bounded (linear in the input past the cap).
const NAME_MAX_CHARS: usize = 256;

/// A key name that is itself a secret: it is printed as a placeholder and treated
/// as a credential on save, like a credential's value. ONE rule, on a name of
/// [`NAME_MAX_CHARS`] at most, every clause judging the WHOLE name except where
/// said:
/// (a) a name longer than that is a secret;
/// (c) a vendor token shape anywhere in it, unanchored
///     ([`super::redact::name_embeds_vendor_token`]): `old_sk-…`, `myAKIA…`,
///     `AKIA…_old`, `sk-<uuid>`;
/// (d) `bearer` / `basic` (any case) followed by white space, `:` or `=` and a run
///     of 12 token characters or more, anywhere (`hdr: bearer\tmy-secret-token`,
///     `hdrbearer my-secret-token`, `bearer -<uuid>`); `bearer token` and
///     `basic auth` are words;
/// (e) an instance key ([`super::crypto::canonical_secret`]) as the whole name or
///     as any piece of it, a run of 24 hex digits or more, or a run of 32 base64
///     characters or more with at least 4 digits, 4 capitals and 4 lower-case
///     letters (a setting name in camelCase or with `OAuth2` in it has too few
///     digits);
/// (b) with every non-alphanumeric character removed, the lengths of the maximal
///     hex runs that hold at least one DECIMAL digit add up to 32 or more (an
///     instance key written whole, in groups, `0x`-prefixed or behind a label,
///     `<uuid>_<uuid>`; plain words made of `a`-`f` such as `default`, `face` or
///     `added` never count; a dashless UUID and a SHA-1 are hidden too, the safe
///     side), EXCEPT a name that is exactly one canonical dashed UUID (8-4-4-4-12,
///     any case), alone or after a `<label>_` / `<label>-` whose own such runs add
///     up to fewer than 8 (an identifier, `proj_<uuid>`). The exemption waives (b),
///     and when the label is too short to hold a key (no run of key characters of
///     [`LABEL_KEY_RUN`] or more) (e) judges the label only, so `PROJ_<uuid>` and
///     `MCP_SERVER_<uuid>` are shown; a longer label is judged with its UUID, the
///     safe side (`<key>_<uuid>`). (a), (c) and (d) judge the whole name.
/// (c) retries every start (a rejected `sk-` inside a word never hides a later
/// match), so it is quadratic in the worst case, bounded by [`NAME_MAX_CHARS`].
/// A text a pattern of the free-text redactor catches (a connection string, a
/// JSON credential field) is a secret too.
fn secret_name(name: &str) -> bool {
    // (a) `nth` stops at the 257th character: no pass over a huge name.
    if name.chars().nth(NAME_MAX_CHARS).is_some() {
        return true;
    }
    match identifier_label(name) {
        // A short label holds no key and the UUID is never one: (e) on the label
        // (`PROJ_<uuid>` would otherwise make one base64 run with 4 capitals).
        Some(label) if longest_key_run(label) < LABEL_KEY_RUN => {
            token_shaped(name) || embeds_instance_key(label)
        }
        Some(_) => token_shaped(name) || embeds_instance_key(name),
        None => token_shaped(name) || embeds_instance_key(name) || hex_digit_total(name) >= 32,
    }
}

/// The shortest run of key characters a label must hold for its UUID to be
/// judged with it by (e): below it no instance key, 24-hex run or 32-character
/// base64 run fits.
const LABEL_KEY_RUN: usize = 20;

/// The longest run of the characters (e) reads as one key piece.
fn longest_key_run(text: &str) -> usize {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_')))
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// (c) and (d) of [`secret_name`] on `text`, a name of at most [`NAME_MAX_CHARS`].
fn token_shaped(text: &str) -> bool {
    super::redact::name_embeds_vendor_token(text)
        || super::redact::looks_like_secret(text)
        || embeds_authorization(text)
}

/// (b) of [`secret_name`]: with every non-alphanumeric character removed, the sum
/// of the lengths of the maximal `[0-9A-Fa-f]` runs that contain at least one
/// decimal digit.
fn hex_digit_total(text: &str) -> usize {
    let squeezed: Vec<u8> = text.bytes().filter(u8::is_ascii_alphanumeric).collect();
    squeezed
        .split(|b| !b.is_ascii_hexdigit())
        .filter(|run| run.iter().any(u8::is_ascii_digit))
        .map(<[u8]>::len)
        .sum()
}

/// When `name` is one canonical dashed UUID, or `<label>_<uuid>` / `<label>-<uuid>`
/// with a label whose [`hex_digit_total`] is under 8 (an identifier, not a
/// secret: (b) is waived and (e) judges the label only), that label: empty for a
/// bare UUID. `<uuid>_<uuid>`, `<16 hex>_<uuid>` and `0123_4567_89ab_cdef_<uuid>`
/// are not identifiers: their label alone reaches 8.
fn identifier_label(name: &str) -> Option<&str> {
    const UUID_LEN: usize = 36;
    let is_uuid = |s: &str| {
        s.len() == UUID_LEN
            && s.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    };
    if is_uuid(name) {
        return Some("");
    }
    let cut = name.len().checked_sub(UUID_LEN + 1)?;
    let (head, tail) = (name.get(..cut)?, name.get(cut + 1..)?);
    (is_uuid(tail) && matches!(name.as_bytes()[cut], b'_' | b'-') && hex_digit_total(head) < 8)
        .then_some(head)
}

/// (d): `bearer` or `basic` (any ASCII case) anywhere in `text`, then one or more
/// of white space (any Unicode White_Space), `:` or `=`, then 12 token characters
/// (`[A-Za-z0-9._~+/=-]`) or more.
fn embeds_authorization(text: &str) -> bool {
    let token =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '+' | '/' | '=' | '-');
    let bytes = text.as_bytes();
    ["bearer", "basic"].iter().any(|word| {
        (0..bytes.len().saturating_sub(word.len() - 1)).any(|at| {
            if !bytes[at..at + word.len()].eq_ignore_ascii_case(word.as_bytes()) {
                return false;
            }
            // `at + word.len()` follows ASCII bytes: a character boundary.
            let after = &text[at + word.len()..];
            let rest =
                after.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '='));
            rest.len() < after.len() && rest.chars().take_while(|c| token(*c)).count() >= 12
        })
    })
}

/// (e): an instance key as the whole name or a piece of it, a hex run of 24 or
/// more, a base64 run of 32 or more with at least 4 digits, 4 capitals and 4
/// lower-case letters, or a run of 40 or more with 4 capitals and 4 lower-case
/// letters whatever its digits (a 32-byte key in base64, 43-44 characters, can
/// hold three digits or none).
fn embeds_instance_key(text: &str) -> bool {
    if super::crypto::canonical_secret(text).is_ok() {
        return true;
    }
    let key_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_');
    text.split(|c: char| !key_char(c)).any(|run| {
        if run.len() < 24 {
            return false;
        }
        let count = |class: fn(&u8) -> bool| run.bytes().filter(class).count();
        let hex_run = run
            .as_bytes()
            .split(|b| !b.is_ascii_hexdigit())
            .any(|h| h.len() >= 24);
        hex_run
            || super::crypto::canonical_secret(run).is_ok()
            || (run.len() >= 32
                && count(u8::is_ascii_digit) >= 4
                && count(u8::is_ascii_uppercase) >= 4
                && count(u8::is_ascii_lowercase) >= 4)
            || (run.len() >= 40
                && count(u8::is_ascii_uppercase) >= 4
                && count(u8::is_ascii_lowercase) >= 4)
    }) || text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|piece| piece.len() >= 24 && super::crypto::canonical_secret(piece).is_ok())
}

/// A key name as notices and logs may print it: itself, unless it looks like a
/// secret (a token pasted as a key name), then a placeholder for its position.
fn shown_key(name: &str, position: usize) -> String {
    if secret_name(name) {
        format!("<key #{}>", position + 1)
    } else {
        name.to_string()
    }
}

fn show(path: &[Seg]) -> String {
    let mut out = String::new();
    for (at, seg) in path.iter().enumerate() {
        match seg {
            Seg::Key(k) if out.is_empty() => out.push_str(&shown_key(k, at)),
            Seg::Key(k) => {
                out.push('.');
                out.push_str(&shown_key(k, at));
            }
            Seg::Idx(i) => out.push_str(&format!("[{i}]")),
        }
    }
    out
}

/// [`show`] for a path of key names.
fn show_keys(keys: &[String]) -> String {
    keys.iter()
        .enumerate()
        .map(|(at, k)| shown_key(k, at))
        .collect::<Vec<_>>()
        .join(".")
}

fn get_at<'a>(root: &'a Value, path: &[Seg]) -> Option<&'a Value> {
    path.iter().try_fold(root, |value, seg| match seg {
        Seg::Key(k) => value.get(k.as_str()),
        Seg::Idx(i) => value.get(*i),
    })
}

fn get_mut_at<'a>(root: &'a mut Value, path: &[Seg]) -> Option<&'a mut Value> {
    path.iter().try_fold(root, |value, seg| match seg {
        Seg::Key(k) => value.get_mut(k.as_str()),
        Seg::Idx(i) => value.get_mut(*i),
    })
}

fn remove_at(root: &mut Value, path: &[Seg]) -> Option<Value> {
    let (last, parent) = path.split_last()?;
    let parent = get_mut_at(root, parent)?;
    match (last, parent) {
        (Seg::Key(k), Value::Table(t)) => t.remove(k.as_str()),
        (Seg::Idx(i), Value::Array(a)) if *i < a.len() => Some(a.remove(*i)),
        _ => None,
    }
}

fn set_at(root: &mut Value, path: &[Seg], value: Value) -> bool {
    let Some((last, parent)) = path.split_last() else {
        return false;
    };
    match (last, get_mut_at(root, parent)) {
        (Seg::Key(k), Some(Value::Table(t))) => {
            t.insert(k.clone(), value);
            true
        }
        (Seg::Idx(i), Some(Value::Array(a))) if *i < a.len() => {
            a[*i] = value;
            true
        }
        _ => false,
    }
}

fn segments(path: &serde_path_to_error::Path) -> Option<Vec<Seg>> {
    use serde_path_to_error::Segment;
    path.iter()
        .map(|seg| match seg {
            Segment::Map { key } => Some(Seg::Key(key.clone())),
            Segment::Enum { variant } => Some(Seg::Key(variant.clone())),
            Segment::Seq { index } => Some(Seg::Idx(*index)),
            Segment::Unknown => None,
        })
        .collect()
}

fn parse(root: &Value) -> Result<AppConfig, serde_path_to_error::Error<toml::de::Error>> {
    serde_path_to_error::deserialize(root.clone())
}

/// `name` out of `missing field `name``.
fn missing_field(message: &str) -> Option<&str> {
    let rest = message.split("missing field `").nth(1)?;
    rest.split('`').next()
}

fn key_names(path: &[Seg]) -> Option<Vec<String>> {
    path.iter()
        .map(|seg| match seg {
            Seg::Key(k) => Some(k.clone()),
            Seg::Idx(_) => None,
        })
        .collect()
}

/// Why a value was refused, from a deserialisation message, without the value:
/// serde quotes it (`invalid type: string "sk-…", expected u16`), and whatever
/// sits in a field may be a secret. Only what the message says is expected is
/// kept (a type, a variant list), or a missing field's name; anything else is
/// `unreadable value`.
fn describe_failure(message: &str) -> Option<String> {
    if message.starts_with("missing field ") {
        // Names a field of the schema, quotes no value.
        return Some(message.lines().next()?.to_string());
    }
    // An enum field: the message quotes the offending variant, and the list that
    // follows is not told from a value written to look like one, so neither is
    // kept.
    if message.starts_with("unknown variant ") {
        return Some("not one of the allowed values".to_string());
    }
    // The text after the LAST ", expected " is kept only when it is a known type
    // name: a value that itself contains that text (a custom error quotes it
    // after the real one, or the message ends with it) must not be echoed.
    Some(match message.rsplit_once(", expected ") {
        Some((_, expected)) if EXPECTED_TYPES.contains(&expected) => {
            format!("expected {expected}")
        }
        _ => "unreadable value".to_string(),
    })
}

/// What serde names as the expected type of a refused value: the whole text
/// after `, expected `, none of it a value.
const EXPECTED_TYPES: &[&str] = &[
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "f32",
    "f64",
    "a boolean",
    "a string",
    "a borrowed string",
    "a character",
    "a sequence",
    "a map",
    "a table",
    "an array",
    "an integer",
    "a float",
    "a unit value",
    "unit",
    "a nonnegative integer",
    "a positive integer",
];

/// Read `table` as an `AppConfig`, dropping every value this build cannot
/// read. `None` when nothing in it is a Kronn setting, or when a value cannot
/// be dropped without guessing.
pub fn read(table: &toml::Table) -> Option<Reading> {
    if !SECTIONS.iter().any(|s| table.contains_key(*s)) {
        return None;
    }
    let defaults = Value::try_from(super::config::default_config()).ok()?;
    let mut root = Value::Table(table.clone());
    let mut ignored = Vec::new();
    let mut preserved: Vec<Preserved> = Vec::new();
    let mut key_unreadable = false;
    let mut credential_left = false;
    let mut seen = std::collections::HashSet::new();

    let config = loop {
        let err = match parse(&root) {
            Ok(config) => break config,
            Err(err) => err,
        };
        let path = segments(err.path())?;
        let message = err.inner().message().to_string();
        // Each step must change something, or the loop would never end.
        if !seen.insert((path.clone(), message.clone())) {
            return None;
        }
        if let Some(name) = missing_field(&message) {
            // A required field is absent (or was just dropped): its default,
            // so the siblings around it survive. A list element has none: it
            // goes whole, below.
            let mut full = path.clone();
            full.push(Seg::Key(name.to_string()));
            match get_at(&defaults, &full) {
                Some(default) => {
                    if !set_at(&mut root, &full, default.clone()) {
                        return None;
                    }
                    continue;
                }
                None if path.iter().any(|s| matches!(s, Seg::Idx(_))) => {}
                None => return None,
            }
        }
        if path.is_empty() {
            return None;
        }
        // A bad element of a list goes with the whole element: its siblings
        // do not depend on it, and a half-element cannot be rebuilt.
        let cut = path
            .iter()
            .position(|s| matches!(s, Seg::Idx(_)))
            .map_or(path.len(), |i| i + 1);
        let path = &path[..cut];
        let original = get_at(&root, path)?.clone();
        if path == [Seg::Key("encryption_secret".into())] {
            key_unreadable = true;
        }
        // The message quotes the offending value, and a secret pasted into the
        // wrong field (a token in `server.port`) is as much a secret as one in
        // a credential field: the value is never quoted, for any path.
        let why = describe_failure(&message)?;
        ignored.push(format!("{} ({why})", show(path)));
        match (path.last()?, get_at(&defaults, path)) {
            (Seg::Key(_), Some(default)) => {
                set_at(&mut root, path, default.clone());
            }
            _ => {
                remove_at(&mut root, path)?;
            }
        }
        // A list element is kept whole; anything else where it sat.
        let entry = match path.last()? {
            Seg::Idx(_) => {
                key_names(&path[..path.len() - 1]).map(|k| Preserved::Element(k, original))
            }
            Seg::Key(_) => key_names(path).map(|k| Preserved::Value(k, original)),
        };
        if let Some(entry) = entry {
            if READ_ONLY.iter().any(|p| p.iter().eq(entry.path().iter())) {
                continue;
            }
            credential_left |= match &entry {
                Preserved::Value(p, v) | Preserved::Element(p, v) => holds_credential(p, v),
            };
            preserved.push(entry);
        }
    };

    // Keys this build has no field for. One it serializes is known; one it
    // does not is unknown unless it is a field kept off the file at its
    // default (`skip_serializing_if`), which any value of another type would
    // be refused by.
    let baseline = Value::try_from(&config).ok()?;
    let mut unknown = Vec::new();
    for keys in leaf_paths(&root, &mut Vec::new()) {
        let path: Vec<Seg> = keys.iter().cloned().map(Seg::Key).collect();
        if READ_ONLY.iter().any(|p| p.iter().eq(keys.iter()))
            || get_at(&baseline, &path).is_some()
            || preserved.iter().any(|p| *p.path() == keys)
        {
            continue;
        }
        if ignores_every_value(&root, &path, &baseline) {
            let value = get_at(&root, &path)?.clone();
            unknown.push(show_keys(&keys));
            credential_left |= holds_credential(&keys, &value);
            preserved.push(Preserved::Value(keys, value));
        }
    }

    Some(Reading {
        config,
        ignored,
        unknown,
        kept: Kept {
            entries: preserved,
            sheltered: Vec::new(),
            baseline: baseline.as_table().cloned().unwrap_or_default(),
        },
        key_unreadable,
        credential_left,
    })
}

/// The config is the same without the value at `path` and with it replaced by
/// a value of each TOML type: no field of this build reads it.
fn ignores_every_value(root: &Value, path: &[Seg], baseline: &Value) -> bool {
    let probes = [
        Value::String("\u{1}probe".into()),
        Value::Integer(1),
        Value::Boolean(true),
        Value::Float(0.5),
        Value::Array(Vec::new()),
        Value::Table(toml::Table::new()),
    ];
    let unchanged = |probe: &Value| {
        parse(probe)
            .ok()
            .and_then(|c| Value::try_from(&c).ok())
            .is_some_and(|v| v == *baseline)
    };
    let mut without = root.clone();
    if remove_at(&mut without, path).is_none() || !unchanged(&without) {
        return false;
    }
    probes.into_iter().all(|value| {
        let mut with = root.clone();
        set_at(&mut with, path, value) && unchanged(&with)
    })
}

/// The path of every leaf of the nested tables of `value`. Arrays are leaves.
fn leaf_paths(value: &Value, prefix: &mut Vec<String>) -> Vec<Vec<String>> {
    let Value::Table(table) = value else {
        return vec![prefix.clone()];
    };
    let mut out = Vec::new();
    for (key, child) in table {
        prefix.push(key.clone());
        match child {
            Value::Table(_) => out.extend(leaf_paths(child, prefix)),
            _ => out.push(prefix.clone()),
        }
        prefix.pop();
    }
    out
}

/// A key name as snake_case words: `apiKey`, `x-api-key` and `API_KEY` alike.
fn normalised(name: &str) -> String {
    let mut out = String::new();
    let mut after_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            if after_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            after_lower = false;
        } else if c.is_alphanumeric() {
            out.push(c);
            after_lower = true;
        } else {
            out.push('_');
            after_lower = false;
        }
    }
    out
}

/// A key name that holds a credential, whatever table it sits in and however
/// it is cased.
fn credential_name(name: &str) -> bool {
    let mut name = normalised(name);
    // A version or rotation suffix does not make a credential a setting:
    // `token_v2`, `api_key_2`.
    while let Some((head, last)) = name.rsplit_once('_') {
        let numbered = last.strip_prefix('v').unwrap_or(last);
        if numbered.is_empty() || !numbered.chars().all(|c| c.is_ascii_digit()) {
            break;
        }
        name = head.to_string();
    }
    // `tokens` alone is a credential table; `max_tokens` is a count.
    if name == "tokens" {
        return true;
    }
    [
        "token",
        "secret",
        "secrets",
        "password",
        "passwords",
        "passwd",
        "pwd",
        "passphrase",
        "credential",
        "credentials",
        "key",
        "keys",
        "apikey",
        "auth",
        "authorization",
        "bearer",
        "dsn",
        "connection_string",
    ]
    .iter()
    .any(|word| name == *word || name.ends_with(&format!("_{word}")))
}

/// A key that holds a credential by its name ([`credential_name`]), or that IS a
/// secret (a token pasted as a key name, [`secret_name`]): its entry is kept out
/// of the clear file like a credential's value, and the name is never printed.
fn credential_key(name: &str) -> bool {
    credential_name(name) || secret_name(name)
}

/// A string that is an authorization header value, whatever key holds it.
fn secret_string(text: &str) -> bool {
    let text = text.trim_start().to_ascii_lowercase();
    text.starts_with("bearer ") || text.starts_with("basic ")
}

fn holds_string(value: &Value) -> bool {
    match value {
        Value::String(_) => true,
        Value::Array(items) => items.iter().any(holds_string),
        Value::Table(table) => table.values().any(holds_string),
        _ => false,
    }
}

/// The whole value at `path` is a credential: the token store (any text under
/// `tokens` is a provider key), the encryption secret, a place named like one,
/// an authorization header. It is never written to `config.toml` once the
/// encrypted store holds the credentials.
fn whole_credential(path: &[String], value: &Value) -> bool {
    let token_store = match path {
        [first] => first == "tokens",
        [first, second, ..] => first == "tokens" && second != "disabled_overrides",
        [] => false,
    } && (path.len() == 1 || holds_string(value));
    token_store
        || path.first().is_some_and(|k| k == "encryption_secret")
        // The root `tokens` is the store, judged above: its settings of a newer
        // build are not credentials. Any other place named like one is.
        || path
            .iter()
            .enumerate()
            .any(|(at, name)| !(at == 0 && name == "tokens") && credential_key(name))
        || matches!(value, Value::String(text) if secret_string(text))
}

/// `value` without any credential-named key or authorization header, at any
/// depth.
fn scrub(value: &Value) -> Value {
    match value {
        Value::Table(table) => Value::Table(
            table
                .iter()
                .filter(|(k, v)| {
                    !credential_key(k) && !matches!(v, Value::String(t) if secret_string(t))
                })
                .map(|(k, v)| (k.clone(), scrub(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|v| !matches!(v, Value::String(t) if secret_string(t)))
                .map(scrub)
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The value at `path` is, or holds, a credential.
fn holds_credential(path: &[String], value: &Value) -> bool {
    whole_credential(path, value) || scrub(value) != *value
}

fn filled(value: Option<&Value>) -> bool {
    match value {
        None => false,
        Some(Value::Table(t)) => !t.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(_) => true,
    }
}

fn key_path(path: &[String]) -> Vec<Seg> {
    path.iter().cloned().map(Seg::Key).collect()
}

/// The user set or cleared this place since the config was loaded: what was
/// preserved there is theirs to replace, it must not come back.
fn superseded(entry: &Preserved, baseline: &Value, now: &Value) -> bool {
    let path = key_path(entry.path());
    // A value is replaced when the config holds something other than it held at
    // load. A list is the config's: what it holds now is what the user left.
    let (ancestors, replaced) = match entry {
        Preserved::Value(..) => (1..path.len(), get_at(now, &path) != get_at(baseline, &path)),
        Preserved::Element(..) => (1..path.len() + 1, false),
    };
    replaced
        || ancestors
            .into_iter()
            .any(|n| filled(get_at(baseline, &path[..n])) && !filled(get_at(now, &path[..n])))
}

/// What of `kept` a save still has to write, given the config it saves
/// (`current`, credentials included): a place the user set or cleared since the
/// load is theirs and its preserved value goes for good.
pub fn prune(kept: &Kept, current: &toml::Table) -> Kept {
    let baseline = Value::Table(kept.baseline.clone());
    let now = Value::Table(current.clone());
    let live = |entries: &[Preserved]| -> Vec<Preserved> {
        entries
            .iter()
            .filter(|e| !superseded(e, &baseline, &now))
            .cloned()
            .collect()
    };
    Kept {
        entries: live(&kept.entries),
        sheltered: live(&kept.sheltered),
        baseline: kept.baseline.clone(),
    }
}

fn value_of(entry: &Preserved) -> &Value {
    let (Preserved::Value(_, value) | Preserved::Element(_, value)) = entry;
    value
}

/// What a save writes to `config.toml` for `entry`: nothing for a credential
/// once the encrypted store holds them, the value as is otherwise (without its
/// credential keys under `strip_credentials`).
fn written(entry: &Preserved, strip_credentials: bool) -> Option<Value> {
    let value = value_of(entry);
    if !strip_credentials {
        return Some(value.clone());
    }
    (!whole_credential(entry.path(), value)).then(|| scrub(value))
}

/// Whether the file holds `entry` as a save writes it.
fn in_file(entry: &Preserved, file: &toml::Table, strip_credentials: bool) -> bool {
    let Some(expected) = written(entry, strip_credentials) else {
        // Not written to the file at all: nothing there to compare.
        return true;
    };
    let path = key_path(entry.path());
    let file = Value::Table(file.clone());
    // As the last save wrote it, or as the file had it before that save
    // stripped its credentials.
    let is_it = |found: &Value| *found == expected || found == value_of(entry);
    match (entry, get_at(&file, &path)) {
        (Preserved::Value(..), found) => found.is_some_and(is_it),
        (Preserved::Element(..), Some(Value::Array(items))) => items.iter().any(is_it),
        (Preserved::Element(..), _) => false,
    }
}

/// `kept` minus what `file` (the `config.toml` on disk now) no longer holds:
/// the user removed it by hand, a revoked credential must not be written back
/// by the next save. Entries read from the encrypted shelter live nowhere else
/// and stay.
pub(crate) fn drop_gone(kept: &Kept, file: &toml::Table, strip_credentials: bool) -> Kept {
    Kept {
        entries: kept
            .entries
            .iter()
            .filter(|e| in_file(e, file, strip_credentials))
            .cloned()
            .collect(),
        sheltered: kept.sheltered.clone(),
        baseline: kept.baseline.clone(),
    }
}

/// Write back what a save would otherwise lose. With `strip_credentials`
/// nothing credential comes back and the rest loses its credential keys: the
/// encrypted store and the shelter hold those, the file must not.
pub fn restore(table: &mut toml::Table, entries: &[Preserved], strip_credentials: bool) {
    for entry in entries {
        if entry
            .path()
            .first()
            .is_some_and(|k| k == "encryption_secret")
        {
            continue;
        }
        let Some(value) = written(entry, strip_credentials) else {
            continue;
        };
        match entry {
            Preserved::Value(path, _) => put(table, path, value),
            Preserved::Element(path, _) => append(table, path, value),
        }
    }
}

/// Whether `a` and `b` are the same place: a value of the same path (the one
/// the file holds now replaces the one an earlier save sheltered), or the same
/// element of a list.
fn same_place(a: &Preserved, b: &Preserved) -> bool {
    match (a, b) {
        (Preserved::Value(pa, _), Preserved::Value(pb, _)) => pa == pb,
        _ => a == b,
    }
}

/// What the encrypted shelter must hold: every preserved value that is, or
/// holds, a credential (the file does not carry it, or not whole), once per
/// place. What the file holds (`entries`) is newer than what an earlier save
/// sheltered: the user changed that place by hand, the old value is revoked.
pub(crate) fn to_shelter(kept: &Kept) -> Vec<Preserved> {
    let mut out: Vec<Preserved> = Vec::new();
    for entry in kept.entries.iter().chain(&kept.sheltered) {
        if entry
            .path()
            .first()
            .is_some_and(|k| k == "encryption_secret")
        {
            continue;
        }
        if holds_credential(entry.path(), value_of(entry))
            && !out.iter().any(|held| same_place(held, entry))
        {
            out.push(entry.clone());
        }
    }
    out
}

/// The file holds `sheltered`'s place with the value a stripped save leaves
/// there (the credentials taken out): nobody touched it, the shelter's value is
/// the whole one.
fn left_stripped(held: &Preserved, sheltered: &Preserved) -> bool {
    same_place(held, sheltered)
        && value_of(held) != value_of(sheltered)
        && *value_of(held) == scrub(value_of(sheltered))
}

/// `kept` plus the shelter's entries it does not hold yet, against `baseline`
/// (the config as the boot leaves it, credentials filled in). A place the file
/// holds again with another value (the user changed it by hand) keeps the
/// file's value: the shelter's is revoked. A place the file holds as a save
/// strips it is the shelter's own, not a change. A later read of the shelter
/// replaces what an earlier one brought for the same place.
pub fn adopt(kept: &Kept, shelter: Vec<Preserved>, baseline: toml::Table) -> Kept {
    let mut sheltered = kept.sheltered.clone();
    for entry in shelter {
        if kept
            .entries
            .iter()
            .any(|held| same_place(held, &entry) && !left_stripped(held, &entry))
        {
            continue;
        }
        sheltered.retain(|held| !same_place(held, &entry));
        sheltered.push(entry);
    }
    Kept {
        entries: kept.entries.clone(),
        sheltered,
        baseline,
    }
}

/// The table at `path` in `table`, created on the way; `None` when something
/// else than a table is in the way.
fn table_at<'a>(table: &'a mut toml::Table, path: &[String]) -> Option<&'a mut toml::Table> {
    match path {
        [] => Some(table),
        [key, rest @ ..] => {
            let entry = table
                .entry(key.clone())
                .or_insert_with(|| Value::Table(toml::Table::new()));
            match entry {
                Value::Table(inner) => table_at(inner, rest),
                _ => None,
            }
        }
    }
}

fn put(table: &mut toml::Table, path: &[String], value: Value) {
    if let Some((last, parents)) = path.split_last() {
        if let Some(parent) = table_at(table, parents) {
            parent.insert(last.clone(), value);
        }
    }
}

fn append(table: &mut toml::Table, path: &[String], element: Value) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let Some(parent) = table_at(table, parents) else {
        return;
    };
    let list = parent
        .entry(last.clone())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(items) = list {
        if !items.contains(&element) {
            items.push(element);
        }
    }
}

/// What a save by this build never writes, whatever was restored: the
/// credentials the encrypted store holds (`strip_credentials`), and the auth
/// token of a session that must not persist it (`session_token`).
pub fn strip(table: &mut toml::Table, strip_credentials: bool, session_token: bool) {
    if strip_credentials || session_token {
        if let Some(Value::Table(server)) = table.get_mut("server") {
            server.remove("auth_token");
        }
    }
    if strip_credentials {
        table.remove("encryption_secret");
        if let Some(Value::Table(tokens)) = table.get_mut("tokens") {
            // The credentials only: a setting of a newer build that sits in
            // `tokens` without being one stays.
            tokens.retain(|k, v| !whole_credential(&["tokens".to_string(), k.to_string()], v));
            tokens.insert("keys".into(), Value::Array(Vec::new()));
        }
    }
}

/// The header line as TOML: as written, or with the bracket a truncated line
/// lost (`[tokens`). `None` when it is neither.
fn header_text(line: &str) -> Option<String> {
    let line = line.trim();
    let candidates = [
        line.to_string(),
        format!("{line}{}", if line.starts_with("[[") { "]]" } else { "]" }),
    ];
    candidates
        .into_iter()
        .map(|c| format!("{c}\n"))
        .find(|c| c.parse::<toml::Table>().is_ok())
}

/// The parseable part of a file whose TOML is broken: every table that parses,
/// and in a table that does not, every line that still parses on its own. A
/// header missing its closing bracket is repaired, its lines kept; any other
/// broken header is dropped with its lines: they cannot be attributed to a
/// section. The result is valid TOML text, `None` when nothing
/// is left.
pub(crate) fn salvage_sections(content: &str) -> Option<String> {
    let mut chunks: Vec<(Option<&str>, Vec<&str>)> = vec![(None, Vec::new())];
    for line in content.lines() {
        if line.trim_start().starts_with('[') {
            chunks.push((Some(line), Vec::new()));
        } else if let Some((_, lines)) = chunks.last_mut() {
            lines.push(line);
        }
    }
    let mut out = String::new();
    for (header, lines) in chunks {
        let head = match header {
            None => String::new(),
            Some(h) => match header_text(h) {
                Some(head) => head,
                None => continue,
            },
        };
        let whole = format!("{head}{}\n", lines.join("\n"));
        if whole.parse::<toml::Table>().is_ok() {
            out.push_str(&whole);
            continue;
        }
        let mut good = String::new();
        for line in lines {
            if !line.trim().is_empty() && format!("{head}{line}\n").parse::<toml::Table>().is_ok() {
                good.push_str(line);
                good.push('\n');
            }
        }
        if header.is_none() || !good.is_empty() {
            out.push_str(&head);
            out.push_str(&good);
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

/// Where credentials this build could not hold are kept once the encrypted
/// store holds the credentials: encrypted with the instance key, next to
/// `config.toml`, which must not carry them in clear.
pub const SHELTER_FILENAME: &str = "config.toml.preserved.enc";

/// One writer of the shelter at a time in this process: the read-compare-write
/// of `write_shelter` must not interleave with another save's.
static SHELTER_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());
static SHELTER_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Sheltered {
    element: bool,
    path: Vec<String>,
    value: Value,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ShelterFile {
    #[serde(default)]
    entries: Vec<Sheltered>,
}

fn sheltered_entries(entries: &[Preserved]) -> Vec<Sheltered> {
    let mut out: Vec<Sheltered> = entries
        .iter()
        .map(|e| Sheltered {
            element: matches!(e, Preserved::Element(..)),
            path: e.path().to_vec(),
            value: value_of(e).clone(),
        })
        .collect();
    out.sort_by(|a, b| (&a.path, a.element).cmp(&(&b.path, b.element)));
    out.dedup();
    out
}

fn decode_shelter(encrypted: &str, key_hex: &str) -> Result<Vec<Sheltered>> {
    let key = crypto::parse_secret(key_hex).map_err(anyhow::Error::msg)?;
    let text = crypto::decrypt(encrypted.trim(), &key).map_err(anyhow::Error::msg)?;
    // The decrypted text holds credentials: the parse error is reduced to its
    // kind and position, as its own Display would print the offending line.
    let file: ShelterFile = toml::from_str(&text).map_err(|e| {
        anyhow::anyhow!(
            "parse the preserved values: {}",
            super::redact::toml_error_summary(&text, &e)
        )
    })?;
    Ok(file.entries)
}

/// The values the shelter of `dir` holds, decrypted with `key_hex`. Empty when
/// there is no shelter.
pub fn read_shelter(dir: &Path, key_hex: &str) -> Result<Vec<Preserved>> {
    let encrypted = match std::fs::read_to_string(dir.join(SHELTER_FILENAME)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context("read the preserved values"),
    };
    Ok(decode_shelter(&encrypted, key_hex)?
        .into_iter()
        .map(|s| {
            if s.element {
                Preserved::Element(s.path, s.value)
            } else {
                Preserved::Value(s.path, s.value)
            }
        })
        .collect())
}

/// Make the shelter of `dir` hold exactly `entries`, encrypted with `key_hex`
/// (0600). A shelter this key cannot open is set aside, never overwritten.
pub fn write_shelter(dir: &Path, key_hex: &str, entries: &[Preserved]) -> Result<()> {
    let _writing = SHELTER_WRITE.lock().unwrap_or_else(|p| p.into_inner());
    let path = dir.join(SHELTER_FILENAME);
    let wanted = sheltered_entries(entries);
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(decode_shelter(&text, key_hex)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("read the preserved values"),
    };
    match existing {
        None if wanted.is_empty() => return Ok(()),
        Some(Ok(have)) if have == wanted => return Ok(()),
        Some(Ok(_)) if wanted.is_empty() => {
            return std::fs::remove_file(&path).context("remove the preserved values");
        }
        // Not ours to read, and nothing to write: left as it is.
        Some(Err(_)) if wanted.is_empty() => return Ok(()),
        Some(Err(_)) => {
            let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.6fZ");
            let aside = dir.join(format!("{SHELTER_FILENAME}.unreadable.{stamp}"));
            match std::fs::rename(&path, &aside) {
                Ok(()) => tracing::warn!(
                    "{SHELTER_FILENAME} could not be read with the current key; kept as {}",
                    aside.display()
                ),
                // Another process already moved it.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(e).context("move the preserved values this key cannot read aside")
                }
            }
        }
        _ => {}
    }
    let text = toml::to_string(&ShelterFile { entries: wanted })
        .context("serialize the preserved values")?;
    let key = crypto::parse_secret(key_hex).map_err(anyhow::Error::msg)?;
    let encrypted = crypto::encrypt(&text, &key).map_err(anyhow::Error::msg)?;
    // A name of its own per write, like config.toml's temp: concurrent saves
    // never meet on one temp file.
    let seq = SHELTER_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(
        ".{SHELTER_FILENAME}.{}.{seq}.tmp",
        std::process::id()
    ));
    super::keyvault::write_private_atomic(&tmp, &path, encrypted.as_bytes())
        .context("write the preserved values")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// KT-1528 — a value refused by the schema is never quoted, whatever the
    /// field: a secret pasted into `server.port` is a secret all the same.
    #[test]
    fn a_refused_value_is_never_quoted_for_any_path() {
        let text = "encryption_secret = 5\n[server]\nport = \"sk-clear-d\"\n\
                    [tokens]\nanthropic = \"sk-clear-e\"\n";
        let table: toml::Table = text.parse().unwrap();
        let reading = read(&table).expect("the sections still read");
        let notice = reading.notice().expect("something was ignored");
        assert!(notice.contains("server.port (expected u16)"), "{notice}");
        assert!(!notice.contains("sk-clear"), "{notice}");

        // The value holds the separator serde puts before the expected type, and
        // spans lines: nothing of it survives, only the real expectation.
        for value in [
            "sk-clear-f, expected u16",
            "sk-clear-g\\n, expected a\\nsk-clear-h",
        ] {
            let text = format!("[server]\nport = \"{value}\"\n");
            let table: toml::Table = text.parse().unwrap();
            let reading = read(&table).expect("reads");
            let notice = reading.notice().unwrap();
            assert!(notice.contains("server.port (expected u16)"), "{notice}");
            assert!(!notice.contains("sk-clear"), "{notice}");
        }

        assert_eq!(
            describe_failure("missing field `name`").as_deref(),
            Some("missing field `name`")
        );
        assert_eq!(
            describe_failure("invalid type: string \"sk-x\", expected u16").as_deref(),
            Some("expected u16")
        );
        assert_eq!(
            describe_failure("some message quoting \"sk-x\"").as_deref(),
            Some("unreadable value")
        );
    }

    /// KT-1528 — only a known type name is kept after `, expected `: a message
    /// that ends with the value's own `, expected …` text, or that quotes a
    /// variant, says nothing of the value.
    #[test]
    fn only_a_known_type_name_is_kept_after_expected() {
        for (message, shown) in [
            ("invalid type: string \"x\", expected u16", "expected u16"),
            (
                "invalid type: string \"x\", expected a boolean",
                "expected a boolean",
            ),
            // The value itself ends the message with a believable expectation.
            (
                "custom: sk-clear-i, expected sk-clear-j",
                "unreadable value",
            ),
            (
                "custom: sk-clear-k, expected u16 sk-clear-l",
                "unreadable value",
            ),
            (
                "custom: sk-clear-m, expected `sk-clear-n`",
                "unreadable value",
            ),
            (
                "unknown variant `sk-clear-o`, expected one of `a`, `b`",
                "not one of the allowed values",
            ),
            ("custom: sk-clear-p", "unreadable value"),
        ] {
            let why = describe_failure(message).unwrap();
            assert_eq!(why, shown, "{message}");
            assert!(!why.contains("sk-clear"), "{why}");
        }
    }

    /// KT-1528 — a secret used as a key name (pasted as one) reaches neither the
    /// ignored nor the unknown list of a notice; an ordinary name still does.
    #[test]
    fn a_secret_used_as_a_key_name_is_not_printed() {
        let secret = "sk-clear-abcdefghijklmnopqrstuvwxyz0123456789";
        // Unknown: a key this build has no field for.
        let text = format!("[server]\nport = 3140\n\"{secret}\" = \"v\"\nfuture_flag = true\n");
        let reading = read(&table(&text)).expect("reads");
        let notice = reading.notice().expect("something is unknown");
        assert!(!notice.contains(secret), "{notice}");
        assert!(!notice.contains("sk-clear"), "{notice}");
        assert!(notice.contains("server.<key #2>"), "{notice}");
        assert!(notice.contains("server.future_flag"), "{notice}");

        // Ignored: a value of the wrong type under such a key.
        let shown = show(&[
            Seg::Key("server".into()),
            Seg::Key(secret.into()),
            Seg::Idx(3),
        ]);
        assert_eq!(shown, "server.<key #2>[3]");
        assert_eq!(
            show(&[Seg::Key(secret.into()), Seg::Key("port".into())]),
            "<key #1>.port"
        );
        assert_eq!(show_keys(&path("server.port")), "server.port");
        assert_eq!(
            show_keys(&["tokens".to_string(), secret.to_string()]),
            "tokens.<key #2>"
        );
    }

    /// KT-1528 — an opaque token with no vendor prefix used as a key name (a
    /// Kronn instance key, any case, or a long hex / base64 run) is not printed
    /// either; a setting's name, however long, still is.
    #[test]
    fn a_kronn_key_used_as_a_key_name_is_not_printed() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let upper = hex.to_uppercase();
        let short_hex = "0123456789abcdef01234567";
        let b64 = "q83vEjRWeJq83vEjRWeJq83vEjRWeJq83vEjRWeJ+/8=";
        for name in [hex, upper.as_str(), short_hex, b64] {
            let text = format!("[server]\nport = 3140\n\"{name}\" = 1\n");
            let notice = read(&table(&text))
                .expect("reads")
                .notice()
                .expect("something is unknown");
            assert!(!notice.contains(name), "{name}: {notice}");
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
            assert_eq!(
                show_keys(&["tokens".to_string(), name.to_string()]),
                "tokens.<key #2>"
            );
        }
        for name in [
            "future_flag",
            "a_rather_long_setting_name_made_of_words_only",
            "deadbeef",
        ] {
            assert_eq!(shown_key(name, 0), name);
        }
    }

    /// KT-1528 — a token embedded in a longer key name (a suffix, a label, a
    /// neighbour, two halves) is as much a token as one that is the whole name.
    #[test]
    fn a_token_inside_a_longer_key_name_is_not_printed() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let half = "0123456789abcdef0123456789abcdef";
        let names = [
            format!("{hex}.old"),
            format!("encryption_secret: {hex}"),
            format!("key {hex}"),
            format!("{half}:{half}"),
            format!("backup-of-{hex}"),
            "label q83vEjRWeJq83vEjRWeJq83vEjRWeJq83vEjRWeJ+/8= copy".to_string(),
        ];
        for name in &names {
            let text = format!("[server]\nport = 3140\n\"{name}\" = \"\"\n");
            let notice = read(&table(&text))
                .expect("reads")
                .notice()
                .expect("something is unknown");
            assert!(!notice.contains(half), "{name}: {notice}");
            assert!(!notice.contains("q83vEjRWeJ"), "{name}: {notice}");
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
            assert_eq!(
                show_keys(&["tokens".to_string(), name.clone()]),
                "tokens.<key #2>"
            );
        }
    }

    /// KT-1528 — an instance key written in groups of fewer than 24 digits (spaces,
    /// dashes, colons between groups of 16 or 8) is masked too, and a 32-hex or
    /// 40-hex name (a dashless UUID, a SHA) is hidden on the safe side. An ordinary
    /// setting name is not.
    #[test]
    fn a_key_name_written_in_short_groups_is_not_printed() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let groups = |sep: &str, n: usize| {
            hex.as_bytes()
                .chunks(n)
                .map(|c| std::str::from_utf8(c).unwrap())
                .collect::<Vec<_>>()
                .join(sep)
        };
        let names = [
            groups(" ", 16),
            groups("-", 16),
            groups(":", 8),
            groups("_", 4),
            format!("key {}", groups(" ", 16)),
            "0123456789abcdef0123456789abcdef".to_string(),
            "0123456789abcdef0123456789abcdef01234567".to_string(),
            // Not a canonical UUID: two of them side by side, or one plus more.
            "01234567-89ab-cdef-0123-456789abcdef 01234567-89ab-cdef-0123-456789abcdef".to_string(),
            "01234567-89ab-cdef-0123-456789abcdef0123".to_string(),
            "key_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef_\
             01234567-89ab-cdef-0123-456789abcdef"
                .to_string(),
        ];
        for name in &names {
            let text = format!("[server]\nport = 3140\n\"{name}\" = \"\"\n");
            let notice = read(&table(&text))
                .expect("reads")
                .notice()
                .expect("something is unknown");
            assert!(!notice.contains("0123"), "{name}: {notice}");
            assert!(!notice.contains("89ab"), "{name}: {notice}");
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
        }
        for plain in ["theme", "default_agent_timeout_seconds", "acbd-fade-cafe"] {
            assert!(!secret_name(plain), "{plain}");
        }
    }

    /// KT-1528 — a canonical dashed UUID (8-4-4-4-12), alone or after a
    /// `<prefix>_`, is an identifier, not a secret: it is shown, and not a
    /// credential on save. A prefix that is itself a token is still masked.
    #[test]
    fn a_canonical_uuid_key_name_is_shown() {
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        for name in [
            uuid.to_string(),
            uuid.to_uppercase(),
            format!("proj_{uuid}"),
            format!("agent_profile_{uuid}"),
        ] {
            assert!(!secret_name(&name), "{name}");
            assert!(!secret_name(&name), "{name}");
            assert_eq!(shown_key(&name, 0), name);
            let text = format!("[server]\nport = 3140\n\"{name}\" = \"\"\n");
            let notice = read(&table(&text))
                .expect("reads")
                .notice()
                .expect("something is unknown");
            assert!(notice.contains(&name), "{name}: {notice}");
        }
        for name in [format!("{hex}_{uuid}"), format!("{uuid}.{uuid}")] {
            assert!(secret_name(&name), "{name}");
            assert!(!shown_key(&name, 0).contains("550e"), "{name}");
        }
    }

    /// KT-1528 — the UUID exemption is for a name that is exactly one canonical
    /// UUID or `<label>_<uuid>`: hex before the UUID (another UUID, 16 or 15 digits)
    /// adds up to a key, so those names take the squeeze and are masked, shown
    /// nowhere and a credential on save.
    #[test]
    fn a_uuid_after_hex_is_not_an_identifier() {
        let uuid = "01234567-89ab-cdef-0123-456789abcdef";
        for name in [
            format!("{uuid}_{uuid}"),
            format!("0123456789abcdef_{uuid}"),
            format!("0123456789abcdef-0123456789abcde_{uuid}"),
            format!("a1b2c3d4_{uuid}"),
        ] {
            assert!(secret_name(&name), "{name}");
            assert!(credential_key(&name), "{name}");
            let text = format!("[server]\nport = 3140\n\"{name}\" = 1\n");
            let reading = read(&table(&text)).expect("reads");
            assert!(reading.credential_left, "{name}");
            let notice = reading.notice().expect("something is unknown");
            assert!(!notice.contains("0123"), "{name}: {notice}");
            assert!(!notice.contains("89ab"), "{name}: {notice}");
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
        }
        // A label with no hex run of 8 is still an identifier's prefix.
        for name in [
            format!("proj_{uuid}"),
            format!("dead_{uuid}"),
            uuid.to_string(),
        ] {
            assert!(!secret_name(&name), "{name}");
        }
    }

    /// KT-1528 — a vendor token or authorization header that follows a label in a
    /// key name (`_` is a word character, so `\b` does not see it) is masked and a
    /// credential on save; ordinary setting names are not.
    #[test]
    fn a_token_after_a_label_in_a_key_name_is_not_printed() {
        let names = [
            "old_sk-clear-abcdefghijklmnopqrstuvwxyz0123456789",
            "my_AKIAIOSFODNN7EXAMPLE",
            "bot_xoxb-123456789012-123456789012",
            "hdr: bearer my-secret-token",
            "x-Basic dXNlcjpwYXNz",
        ];
        for name in names {
            assert!(secret_name(name), "{name}");
            assert!(credential_key(name), "{name}");
            let text = format!("[server]\nport = 3140\n\"{name}\" = \"v\"\n");
            let reading = read(&table(&text)).expect("reads");
            assert!(reading.credential_left, "{name}");
            let notice = reading.notice().expect("something is unknown");
            for secret in [
                "sk-clear",
                "AKIAIOSFODNN7",
                "xoxb-1234",
                "my-secret-token",
                "dXNlcjpwYXNz",
            ] {
                assert!(!notice.contains(secret), "{name}: {notice}");
            }
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
        }
        for plain in [
            "port",
            "max_tokens",
            "model_id",
            "skip_tls",
            "task_basic_info",
            "bearer_policy",
            "old_basic_auth_mode",
            "sk_rate",
        ] {
            assert!(!secret_name(plain), "{plain}");
            assert_eq!(shown_key(plain, 0), plain);
        }
    }

    /// KT-1528 — an authorization header value used as a key name is masked in
    /// a notice, whatever its case, like the value `secret_string` knows, once a
    /// token of 12 characters or more follows it. `Bearer abc` is words.
    #[test]
    fn an_authorization_header_used_as_a_key_name_is_not_printed() {
        for name in ["bearer my-secret-token", "BASIC dXNlcjpwYXNz"] {
            let text = format!("[server]\nport = 3140\n\"{name}\" = \"v\"\n");
            let notice = read(&table(&text))
                .expect("reads")
                .notice()
                .expect("something is unknown");
            let secret = name.split(' ').nth(1).unwrap();
            assert!(!notice.contains(secret), "{name}: {notice}");
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
        }
        for name in ["Bearer abc", "bearer token", "basic auth"] {
            assert!(!secret_name(name), "{name}");
        }
    }

    /// KT-1528 round 16 — the whole key-name rule over every name of the review
    /// (masked and shown) and the inputs of rounds 12-15.
    #[test]
    fn the_key_name_rule_over_every_reviewed_name() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let uuid = "550e8400-e29b-41d4-a716-446655440000";
        let uuid2 = "01234567-89ab-cdef-0123-456789abcdef";
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let masked: Vec<String> = vec![
            // (a) over-long
            "x".repeat(257),
            "port_".repeat(60),
            // (b) hex squeeze
            hex.to_string(),
            hex.to_uppercase(),
            format!("{hex}.old"),
            format!("encryption_secret: {hex}"),
            format!("key {hex}"),
            format!("{}:{}", &hex[..32], &hex[32..]),
            hex.as_bytes()
                .chunks(16)
                .map(|c| std::str::from_utf8(c).unwrap())
                .collect::<Vec<_>>()
                .join(" "),
            "0123_4567_89ab_cdef_0123_4567_89ab_cdef_0123_4567_89ab_cdef_0123_4567_89ab_cdef"
                .to_string(),
            format!("{uuid2}_{uuid2}"),
            format!("0123456789abcdef_{uuid2}"),
            format!("0123456-789abcd-0123456-789abcd-0123456-789abcd-0123456_{uuid2}"),
            format!("a1b2c3d4_{uuid}"),
            // round 17, (b) is a TOTAL of the digit-bearing hex runs, not one run
            "0x0123456789abcdef_0x0123456789abcdef_0x0123456789abcdef_0x0123456789abcdef"
                .to_string(),
            "0x0123456789abcdef_0x0123456789abcdef".to_string(),
            "k1_0123456789abcdef_k2_0123456789abcdef".to_string(),
            "0123456789abcdef0123456789abcdef".to_string(),
            // (c) vendor shapes, anywhere
            "old_sk-clear-abcdefghijklmnopqrstuvwxyz0123456789".to_string(),
            "oldsk-clear-abcdefghijklmnopqrstuvwxyz0123456789".to_string(),
            format!("{aws}_old"),
            format!("my_{aws}"),
            format!("my{aws}"),
            format!("my_{aws}_old"),
            format!("{aws}_{uuid}"),
            // round 17: the UUID exemption waives (b) ONLY, a token before it is
            // judged on the whole name
            format!("sk-{uuid}"),
            format!("old_sk-{uuid}"),
            format!("xoxb-{uuid}"),
            format!("glpat-{uuid}"),
            format!("p8e-{uuid}"),
            format!("bearer -{uuid}"),
            format!("bearer:_{uuid}"),
            // round 17: the name shapes keep the vendors' own minimum lengths
            "old_p8e-12345678".to_string(),
            "old_glpat-abcdefghijklmnop".to_string(),
            "myglpat-abcdefghijklmnop".to_string(),
            // round 22: a 32-byte base64 key with three digits or fewer
            "J3GBqgtdTdHqtRpygAMtiXimewPRHDDsoe6ngumYD8k=".to_string(),
            "u/h/A/tywu8mlpkmiHsTIzcNEzXPhq0sEGLcPXXFnKU=".to_string(),
            "qbvEjRWeJqXvEjRWeJqYvEjRWeJqZvEjRWeJqWvEjR=".to_string(),
            // round 21: a key with few digits behind a UUID is judged with it
            "qbvEjRWeJqXvEjRWeJqYvEjRWeJqZvEjRWeJqWvEjR=_550e8400-e29b-41d4-a716-446655440000"
                .to_string(),
            "AbCdEfGhIjKlMnOpQrStUvWxYz01234_550e8400-e29b-41d4-a716-446655440000".to_string(),
            "q83vEjRWeJq83vEjRWeJq83vE_550e8400-e29b-41d4-a716-446655440000".to_string(),
            "myAKIAIOSFODNNXEXAMPLE".to_string(),
            "myhf_aBcDeFgHiJkLmNoPqRsTuVwXyZaBcDeFgH".to_string(),
            "bot_xoxb-123456789012-123456789012".to_string(),
            "botxoxb-123456789012-123456789012".to_string(),
            "xoxb-123456789012-123456789012_old".to_string(),
            "sk_live_abcdefghij1234567890_old".to_string(),
            "kbt_abcdefghijklmnop_old".to_string(),
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789_old".to_string(),
            // (d) authorization, any white space
            "hdr: bearer my-secret-token".to_string(),
            "hdr: bearer\tmy-secret-token".to_string(),
            "hdr: bearer\u{a0}my-secret-token".to_string(),
            "hdrbearer my-secret-token".to_string(),
            "BASIC dXNlcjpwYXNz".to_string(),
            "bearer=my-secret-token".to_string(),
            "Authorization: Basic dXNlcjpwYXNzd29yZA==".to_string(),
            // (e) instance key pieces, base64
            "q83vEjRWeJq83vEjRWeJq83vEjRWeJq83vEjRWeJ+/8=".to_string(),
            "0123456789abcdef01234567".to_string(),
        ];
        for name in &masked {
            assert!(secret_name(name), "{name}");
            assert!(credential_key(name), "{name}");
            assert!(shown_key(name, 1).starts_with("<key #"), "{name}");
        }
        let shown = [
            "port",
            "max_tokens",
            "model_id",
            "skip_tls",
            "task_basic_info",
            "bearer_policy",
            "old_basic_auth_mode",
            "sk_rate",
            "auth_basic_realm",
            "basic_auth_enabled",
            "bearer_token_ttl",
            "theme",
            "default_agent_timeout_seconds",
            "acbd-fade-cafe",
            "future_flag",
            "a_rather_long_setting_name_made_of_words_only",
            "deadbeef",
            uuid,
            "proj_550e8400-e29b-41d4-a716-446655440000",
            "agent_profile_550e8400-e29b-41d4-a716-446655440000",
            "proj-550e8400-e29b-41d4-a716-446655440000",
            "PROJ_550E8400-E29B-41D4-A716-446655440000",
            // round 19: a capital label beside a lower-case UUID, and a vendor
            // prefix inside an ordinary word
            "PROJ_550e8400-e29b-41d4-a716-446655440000",
            "TEAM-550e8400-e29b-41d4-a716-446655440000",
            "AGENT_550e8400-e29b-41d4-a716-446655440000",
            "MCP_SERVER_550e8400-e29b-41d4-a716-446655440000",
            "disk-cache-max-size-bytes",
            "task-runner-max-concurrency",
            "mask-sensitive-headers-in-logs",
            "risk-assessment-threshold-ms",
            "kiosk-mode-refresh-interval-seconds",
            "ask-before-running-shell-commands",
            // round 17: a label of plain `a`-`f` words holds no digit-bearing run
            "default_agent_profile_550e8400-e29b-41d4-a716-446655440000",
            "deadbee_cafebab_01234567-89ab-cdef-0123-456789abcdef",
            // round 17: long setting names with a digit or two and capitals are
            // not base64 blobs (4 digits, 4 capitals, 4 lower-case letters needed)
            "enable_OAuth2_authorization_code_flow",
            "default_ClaudeCode_http2_timeout_secs",
            "enableOAuth2AuthorizationCodeFlow",
        ];
        for name in shown {
            assert!(!secret_name(name), "{name}");
            assert!(!credential_key(name), "{name}");
            assert_eq!(shown_key(name, 1), name);
        }
        // Words, not a header (`bearer token` is a credential NAME by the existing
        // name policy, `credential_name`, a different question).
        for name in ["bearer token", "basic auth"] {
            assert!(!secret_name(name), "{name}");
        }
        // The two outcomes reach the notice.
        for name in &masked {
            let text = format!("[server]\nport = 3140\n\"{name}\" = 1\n");
            let reading = read(&table(&text)).expect("reads");
            assert!(reading.credential_left, "{name}");
            let notice = reading.notice().expect("something is unknown");
            assert!(notice.contains("server.<key #2>"), "{name}: {notice}");
            for secret in [
                "0123456789ab",
                "AKIAIOSFODNN7",
                "my-secret-token",
                "xoxb-1234",
                "550e8400",
                "p8e-1234",
                "glpat-abcdef",
            ] {
                assert!(!notice.contains(secret), "{name}: {notice}");
            }
        }
    }

    /// KT-1528 round 16 — the matcher is linear: a huge name is masked by its
    /// length alone, and the longest name that is still judged stays fast, for
    /// shapes that were quadratic (`port_` x N, `bearer=` x N).
    #[test]
    fn the_key_name_rule_is_linear() {
        let limit = if cfg!(debug_assertions) { 100 } else { 10 };
        for unit in ["port_", "bearer=", "a-", "sk-", "0", "A1b", "\u{a0}"] {
            let huge = unit.repeat(64 * 1024 / unit.len());
            let started = std::time::Instant::now();
            assert!(secret_name(&huge), "{unit}");
            assert!(
                started.elapsed().as_millis() < limit,
                "{unit} took {:?}",
                started.elapsed()
            );
            // Just under the cap: judged by the clauses, still bounded.
            let near: String = unit
                .repeat(NAME_MAX_CHARS)
                .chars()
                .take(NAME_MAX_CHARS)
                .collect();
            let started = std::time::Instant::now();
            let _ = secret_name(&near);
            assert!(
                started.elapsed().as_millis() < limit,
                "{unit} (near the cap) took {:?}",
                started.elapsed()
            );
        }
        assert!(secret_name(&"x".repeat(NAME_MAX_CHARS + 1)));
        assert!(!secret_name(&"x".repeat(NAME_MAX_CHARS)));
    }

    /// KT-1528 — a secret used as a key name is a credential on the save path
    /// too: the entry is flagged, sheltered and never written back to
    /// config.toml with that name in clear.
    #[test]
    fn a_secret_key_name_is_a_credential_on_save() {
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        for name in [
            "sk-clear-abcdefghijklmnopqrstuvwxyz0123456789".to_string(),
            "bearer my-secret-token".to_string(),
            hex.to_string(),
            format!("{hex}.old"),
        ] {
            assert!(credential_key(&name), "{name}");
            assert!(whole_credential(
                &["server".into(), name.clone()],
                &Value::Integer(1)
            ));
            let text = format!("[server]\nport = 3140\n\"{name}\" = \"v\"\n");
            let reading = read(&table(&text)).expect("reads");
            assert!(reading.credential_left, "{name}");
            let entry = reading
                .kept
                .entries
                .iter()
                .find(|e| e.path().contains(&name))
                .unwrap_or_else(|| panic!("{name}: an entry is kept"));
            // Nothing of it is written to config.toml once the store holds the
            // credentials, and the name is scrubbed from a table that holds it.
            assert!(written(entry, true).is_none(), "{name}");
            let holder: Value = Value::Table(table(&text));
            let scrubbed = scrub(&holder);
            assert!(
                !toml::to_string(&scrubbed).unwrap().contains(&name),
                "{name}"
            );
        }
        // A setting's name, however long, is not one.
        for name in [
            "future_flag",
            "a_rather_long_setting_name_made_of_words_only",
        ] {
            assert!(!credential_key(name), "{name}");
        }
    }

    /// A header that lost its closing bracket keeps its lines: they belong to
    /// the table it names.
    #[test]
    fn a_truncated_header_keeps_its_lines() {
        let text = salvage_sections(
            "language = \"en\"\n[tokens\ndisabled_overrides = [\"x\"]\n[scan]\npaths = [\"/a\"]\n",
        )
        .unwrap();
        let table: toml::Table = text.parse().unwrap();
        assert_eq!(table["language"].as_str(), Some("en"));
        assert_eq!(table["tokens"]["disabled_overrides"][0].as_str(), Some("x"));
        assert_eq!(table["scan"]["paths"][0].as_str(), Some("/a"));
    }

    #[test]
    fn a_header_that_cannot_be_repaired_is_dropped_with_its_lines() {
        let text =
            salvage_sections("language = \"en\"\n[a b c\nx = 1\n[scan]\npaths = []\n").unwrap();
        let table: toml::Table = text.parse().unwrap();
        assert!(!table.contains_key("x"));
        assert!(table.contains_key("scan"));
    }

    fn path(p: &str) -> Vec<String> {
        p.split('.').map(str::to_string).collect()
    }

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn credential_places_are_recognised() {
        let text = |t: &str| Value::String(t.into());
        let whole = |p: &str, v: &Value| whole_credential(&path(p), v);
        assert!(whole("tokens.keys", &Value::Array(vec![])));
        assert!(whole("tokens.mistral", &text("sk-future")));
        assert!(whole("server.auth_token", &Value::Integer(7)));
        assert!(whole("encryption_secret", &text("k")));
        assert!(whole("future.api_key", &text("sk-x")));
        assert!(!whole("tokens.disabled_overrides", &Value::Array(vec![])));
        assert!(!whole("comfyui.image_family", &text("flux2_klein4b")));
        assert!(!whole("future.max_tokens", &Value::Integer(5)));
        // A setting of a newer build under `tokens` is not a credential.
        assert!(!whole("tokens.future_rotation_days", &Value::Integer(30)));
        assert!(!whole("tokens.future_flag", &Value::Boolean(true)));
        // An authorization header is, whatever holds it.
        assert!(whole("future.header", &text("Bearer abc")));
    }

    /// One policy for every spelling of a credential name.
    #[test]
    fn credential_names_are_normalised() {
        for name in [
            "api_key",
            "apiKey",
            "API_KEY",
            "APIKey",
            "x-api-key",
            "accessToken",
            "access_token",
            "clientSecret",
            "privateKey",
            "Authorization",
            "proxy-authorization",
            "Auth",
            "dbPassword",
            "secrets",
            "passwords",
            "credentials",
            "tokens",
            "Tokens",
            "pwd",
            "db_pwd",
            "dsn",
            "DATABASE_DSN",
            "token_v2",
            "api_key_2",
            "secretV3",
        ] {
            assert!(credential_name(name), "{name} must be a credential name");
        }
        for name in [
            "v2",
            "tokens_per_second",
            "maxTokens",
            "max_tokens",
            "image_family",
            "authority",
            "monkey_patch",
            "port",
        ] {
            assert!(!credential_name(name), "{name} must not be one");
        }
    }

    /// A table named like a credential store holds credentials, wherever it
    /// sits: its whole content is kept out of the clear file.
    #[test]
    fn a_table_named_like_a_credential_store_is_one_wherever_it_sits() {
        let github: Value = toml::from_str("github = \"ghp_x\"\n").unwrap();
        for place in [
            "future.secrets",
            "future.passwords",
            "future.credentials",
            "future.tokens",
            "future.token_v2",
            "future.dsn",
            "future.pwd",
        ] {
            assert!(
                whole_credential(&path(place), &github),
                "{place} must be kept out of the clear file"
            );
        }
        let mut entries = vec![Preserved::Value(path("future.secrets"), github.clone())];
        entries.push(Preserved::Value(
            path("future.pwd"),
            Value::String("p".into()),
        ));
        let mut stripped = toml::Table::new();
        restore(&mut stripped, &entries, true);
        let text = toml::to_string(&stripped).unwrap();
        assert!(!text.contains("ghp_x") && !text.contains("\"p\""), "{text}");
        // They are sheltered instead, so nothing is lost.
        let kept = Kept {
            entries,
            ..Kept::default()
        };
        assert_eq!(to_shelter(&kept).len(), 2);
    }

    /// A place the user changed by hand: the file's value replaces what the
    /// shelter held, and the revoked value is in neither.
    #[test]
    fn a_value_changed_by_hand_replaces_the_sheltered_one() {
        let old = Preserved::Value(path("tokens.mistral"), Value::String("sk-old".into()));
        let new = Preserved::Value(path("tokens.mistral"), Value::String("sk-new".into()));
        let other = Preserved::Value(path("tokens.cohere"), Value::String("sk-c".into()));
        let from_file = Kept {
            entries: vec![new.clone()],
            ..Kept::default()
        };
        let adopted = adopt(
            &from_file,
            vec![old.clone(), other.clone()],
            toml::Table::new(),
        );
        assert_eq!(adopted.sheltered, vec![other.clone()]);
        let held = to_shelter(&adopted);
        assert!(held.contains(&new) && held.contains(&other));
        assert!(!held.contains(&old), "{held:?}");

        // A later read of the shelter replaces the earlier one's value.
        let again = adopt(&adopted, vec![old.clone()], toml::Table::new());
        assert_eq!(again.sheltered, vec![other]);
        let twice = adopt(&Kept::default(), vec![old.clone()], toml::Table::new());
        let newer = adopt(&twice, vec![new.clone()], toml::Table::new());
        assert_eq!(newer.sheltered, vec![new]);
        // Two elements of one list are two places.
        let a = Preserved::Element(path("tokens.keys"), Value::String("a".into()));
        let b = Preserved::Element(path("tokens.keys"), Value::String("b".into()));
        let both = adopt(
            &Kept::default(),
            vec![a.clone(), b.clone()],
            toml::Table::new(),
        );
        assert_eq!(both.sheltered, vec![a, b]);
    }

    /// An unknown array holding a credential: the file keeps it stripped, which
    /// is the shelter's own value and not a change by hand; another array the
    /// user wrote there is.
    #[test]
    fn an_array_left_stripped_in_the_file_is_not_a_change_by_hand() {
        let whole: Value = toml::from_str::<toml::Table>(
            "headers = [\"Bearer sk-hdr\", \"plain\"]\n\
             [[servers]]\nname = \"a\"\npassword = \"pw\"\n",
        )
        .unwrap()
        .into();
        for (place, full) in [
            ("future.headers", &whole["headers"]),
            ("future.servers", &whole["servers"]),
        ] {
            let sheltered = Preserved::Value(path(place), full.clone());
            let stripped = Preserved::Value(path(place), scrub(full));
            assert_ne!(stripped, sheltered, "{place}: the scrub changes it");
            let from_file = Kept {
                entries: vec![stripped],
                ..Kept::default()
            };
            let adopted = adopt(&from_file, vec![sheltered.clone()], toml::Table::new());
            assert_eq!(adopted.sheltered, vec![sheltered.clone()], "{place}");
            assert!(to_shelter(&adopted).contains(&sheltered), "{place}");

            let by_hand = Preserved::Value(path(place), Value::Array(vec![Value::from("mine")]));
            let from_file = Kept {
                entries: vec![by_hand],
                ..Kept::default()
            };
            let adopted = adopt(&from_file, vec![sheltered.clone()], toml::Table::new());
            assert!(
                adopted.sheltered.is_empty(),
                "{place}: the old one is revoked"
            );
            assert!(!to_shelter(&adopted).contains(&sheltered), "{place}");
        }
    }

    /// Saves racing on one directory never meet on a temp file or lose the
    /// shelter.
    #[test]
    fn parallel_shelter_writes_do_not_collide() {
        let dir = tempfile::tempdir().unwrap();
        let key = crypto::generate_secret();
        let handles: Vec<_> = (0..4)
            .map(|worker| {
                let (dir, key) = (dir.path().to_path_buf(), key.clone());
                std::thread::spawn(move || {
                    for round in 0..30 {
                        let entries = [Preserved::Value(
                            path("tokens.mistral"),
                            Value::String(format!("sk-{worker}-{round}")),
                        )];
                        write_shelter(&dir, &key, &entries).unwrap();
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(read_shelter(dir.path(), &key).unwrap().len(), 1);
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_value_is_scrubbed_of_each_spelling_of_a_credential() {
        let value: Value = toml::from_str(
            "name = \"a\"\napiKey = \"sk-1\"\naccessToken = \"sk-2\"\n\
             Authorization = \"Bearer sk-3\"\nnote = \"Bearer sk-4\"\n\
             list = [\"Bearer sk-5\", \"ok\"]\n[nested]\nprivate_key = \"sk-6\"\nkept = 1\n",
        )
        .unwrap();
        let clean = toml::to_string(&scrub(&value)).unwrap();
        for secret in ["sk-1", "sk-2", "sk-3", "sk-4", "sk-5", "sk-6"] {
            assert!(!clean.contains(secret), "{secret} survived: {clean}");
        }
        assert!(clean.contains("name = \"a\"") && clean.contains("kept = 1"));
        assert!(clean.contains("\"ok\""), "{clean}");
    }

    /// Under credential stripping a preserved value loses its credential keys
    /// but keeps the rest; without it, it is written as it was.
    #[test]
    fn a_stripped_save_writes_a_preserved_value_without_its_credentials() {
        let element: Value = toml::from_str("name = \"h\"\napiKey = \"sk-in-list\"\n").unwrap();
        let entries = [
            Preserved::Value(path("future_hosts"), Value::Array(vec![element])),
            Preserved::Value(path("tokens.mistral"), Value::String("sk-future".into())),
            Preserved::Value(path("tokens.future_rotation_days"), Value::Integer(30)),
            Preserved::Value(path("server.auth_token"), Value::Integer(7)),
        ];
        let mut stripped = toml::Table::new();
        restore(&mut stripped, &entries, true);
        let text = toml::to_string(&stripped).unwrap();
        assert!(text.contains("name = \"h\""), "{text}");
        assert!(
            !text.contains("sk-in-list") && !text.contains("apiKey"),
            "{text}"
        );
        assert!(
            !text.contains("sk-future") && !text.contains("auth_token"),
            "{text}"
        );
        assert!(text.contains("future_rotation_days = 30"), "{text}");

        let mut plain = toml::Table::new();
        restore(&mut plain, &entries, false);
        let text = toml::to_string(&plain).unwrap();
        assert!(
            text.contains("sk-in-list") && text.contains("sk-future"),
            "{text}"
        );
    }

    #[test]
    fn the_strip_keeps_a_setting_of_a_newer_build_under_tokens() {
        let mut config = table(
            "encryption_secret = \"k\"\n[server]\nauth_token = \"t\"\n\
             [tokens]\nkeys = []\nmistral = \"sk-x\"\nfuture_rotation_days = 30\n\
             disabled_overrides = [\"a\"]\n",
        );
        strip(&mut config, true, false);
        let text = toml::to_string(&config).unwrap();
        assert!(
            !text.contains("sk-x") && !text.contains("auth_token"),
            "{text}"
        );
        assert!(!text.contains("encryption_secret"), "{text}");
        assert!(text.contains("future_rotation_days = 30"), "{text}");
        assert!(text.contains("disabled_overrides"), "{text}");
    }

    /// Clearing a whole list: what was preserved for it does not come back.
    #[test]
    fn a_cleared_list_drops_its_preserved_elements() {
        let kept = Kept {
            entries: vec![Preserved::Element(
                path("disabled_agents"),
                Value::String("agent_from_the_future".into()),
            )],
            sheltered: Vec::new(),
            baseline: table("disabled_agents = [\"ClaudeCode\"]\n"),
        };
        let untouched = prune(&kept, &table("disabled_agents = [\"ClaudeCode\"]\n"));
        assert_eq!(untouched.entries.len(), 1);
        let cleared = prune(&kept, &table("disabled_agents = []\n"));
        assert!(cleared.entries.is_empty(), "{:?}", cleared.entries);
    }

    #[test]
    fn a_value_removed_from_the_file_by_hand_is_not_written_back() {
        let kept = Kept {
            entries: vec![
                Preserved::Value(path("tokens.mistral"), Value::String("sk-old".into())),
                Preserved::Value(path("future.flag"), Value::Boolean(true)),
                Preserved::Element(path("disabled_agents"), Value::String("x".into())),
            ],
            sheltered: vec![Preserved::Value(
                path("tokens.cohere"),
                Value::String("sk-c".into()),
            )],
            baseline: toml::Table::new(),
        };
        // The user revoked the key and left the rest.
        let file = table("[future]\nflag = true\n");
        let seen = drop_gone(&kept, &file, false);
        assert_eq!(seen.entries.len(), 1);
        assert_eq!(seen.entries[0].path(), path("future.flag").as_slice());
        // What only the shelter holds is not the file's to judge.
        assert_eq!(seen.sheltered.len(), 1);
        // Under the strip a credential is not in the file by design.
        let stripped = drop_gone(&kept, &file, true);
        assert!(stripped
            .entries
            .iter()
            .any(|e| e.path() == path("tokens.mistral").as_slice()));
        assert!(!stripped
            .entries
            .iter()
            .any(|e| e.path() == path("disabled_agents").as_slice()));
    }

    /// The file holds the value either as the load read it or, after a stripped
    /// save, without its credential keys: both are "still there".
    #[test]
    fn a_value_holding_a_credential_is_still_in_the_file_before_and_after_a_strip() {
        let original = table("future_hosts = [{ name = \"h\", apiKey = \"sk-x\" }]\n");
        let entry = Preserved::Value(path("future_hosts"), original["future_hosts"].clone());
        let kept = Kept {
            entries: vec![entry],
            ..Kept::default()
        };
        let scrubbed = table("future_hosts = [{ name = \"h\" }]\n");
        for file in [&original, &scrubbed] {
            assert_eq!(drop_gone(&kept, file, true).entries.len(), 1);
        }
        assert_eq!(drop_gone(&kept, &scrubbed, false).entries.len(), 0);
        assert_eq!(drop_gone(&kept, &toml::Table::new(), true).entries.len(), 0);
    }

    #[test]
    fn the_notice_says_where_a_credential_is_kept_and_never_quotes_it() {
        let reading = read(&table(
            "language = \"en\"\n[server]\nauth_token = 12345678\n\
             [tokens]\nmistral = \"sk-future\"\n",
        ))
        .unwrap();
        let notice = reading.notice().unwrap();
        assert!(notice.contains(SHELTER_FILENAME), "{notice}");
        assert!(notice.contains("encrypted"), "{notice}");
        assert!(
            !notice.contains("12345678") && !notice.contains("sk-future"),
            "{notice}"
        );
    }

    #[test]
    fn the_shelter_is_encrypted_exact_and_never_overwritten_by_another_key() {
        let dir = tempfile::tempdir().unwrap();
        let key = crypto::generate_secret();
        let other = crypto::generate_secret();
        let entries = vec![
            Preserved::Value(path("tokens.mistral"), Value::String("sk-future".into())),
            Preserved::Element(
                path("tokens.keys"),
                toml::from_str::<Value>("id = \"2\"\nvalue = \"sk-other\"\nactive = \"yes\"\n")
                    .unwrap(),
            ),
        ];
        write_shelter(dir.path(), &key, &entries).unwrap();
        let on_disk = std::fs::read_to_string(dir.path().join(SHELTER_FILENAME)).unwrap();
        assert!(!on_disk.contains("sk-future") && !on_disk.contains("sk-other"));
        let read_back = read_shelter(dir.path(), &key).unwrap();
        assert_eq!(read_back.len(), 2);
        assert!(read_back.contains(&entries[0]) && read_back.contains(&entries[1]));
        assert!(read_shelter(dir.path(), &other).is_err());

        // Nothing to add and nothing to remove: the file is left alone.
        write_shelter(dir.path(), &key, &entries).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(SHELTER_FILENAME)).unwrap(),
            on_disk
        );

        // Another key never overwrites it: the old file is set aside.
        write_shelter(dir.path(), &other, &entries[..1]).unwrap();
        assert_eq!(read_shelter(dir.path(), &other).unwrap().len(), 1);
        let aside = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".unreadable."))
            .count();
        assert_eq!(aside, 1);

        // Nothing left to keep: the shelter goes.
        write_shelter(dir.path(), &other, &[]).unwrap();
        assert!(!dir.path().join(SHELTER_FILENAME).exists());
    }
}
