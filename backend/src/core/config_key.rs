//! The configuration key reader shared by startup and backup handling.
/// File-name prefix of a config.toml value that was not the key in use.
pub const RETIRED_KEY_PREFIX: &str = "config.toml.retired-key.";

/// What a text says about its top-level `encryption_secret`.
#[derive(Default, PartialEq, Eq)]
pub struct KeyRead {
    /// The key line's string, when the text gives one ([`read_key`]).
    pub value: Option<String>,
    /// The text mentions the key where it was not read (see [`read_key`]): it may
    /// hold the only copy of a live key, so a copy of it is never dropped nor cut
    /// down.
    pub unreadable: bool,
}

crate::debug_without_secrets!(KeyRead { unreadable; masked: value });

/// The name of the key's line in config.toml.
const KEY_NAME: &str = "encryption_secret";

/// The most a damaged text is read for its key: lines, and bytes. Kronn's own
/// config is far smaller (a few dozen lines) and writes the key near its top, so a
/// damaged file of its own still recovers within the cap. Every damaged file
/// reaches the cap and each line re-parses the growing prefix, so the cost is
/// quadratic in the cap and the shape of the text decides it: a few tens of
/// milliseconds for ordinary lines, but about a second in release for 500 lines of
/// pathological shapes (36-segment dotted keys, deeply nested arrays), hence these
/// low caps. Past the cap nothing is read: the text after it is the rest, so a key
/// there is not recovered, it stays in the copy that is kept, reported (fail
/// closed).
const PREFIX_MAX_LINES: usize = 200;
const PREFIX_MAX_BYTES: usize = 32 * 1024;

/// The top-level `encryption_secret` of `content`, decided by toml itself:
/// 1. a text that parses: its top-level string value (a number, an array or a
///    value under a table is not the key);
/// 2. else the LONGEST prefix of WHOLE lines that parses (every prefix up to the
///    cap is tried and the last one that parses is kept: a multi-line array, string
///    or inline table before the key does not hide it, though the prefixes inside
///    it do not parse): its top-level `encryption_secret`, when it is a real key
///    ([`crypto::canonical_secret`]);
/// 3. else nothing is read: `value` is `None`.
///
/// Nothing else is ever offered (no line is read on its own, no region or table
/// header is guessed at): a key that sits after that prefix is not recovered
/// here, it stays in the copy that is kept. `unreadable` says so: the part of the
/// text that was not read (all of it when no prefix parses) spells the name
/// `encryption_secret`, or an escape (`\u`, `\U`, `\x`) that could spell it another
/// way, so the text may hold a key it could not read; or the prefix's own
/// top-level `encryption_secret` is a non-blank string that is no key. A name
/// that only sits in the prefix (blank, a number, a comment, under a table) is
/// read by toml and holds no key. A text that parses has no unread part.
pub fn read_key(content: &str) -> KeyRead {
    if let Ok(table) = content.parse::<toml::Table>() {
        return KeyRead {
            value: top_level_key(&table),
            unreadable: false,
        };
    }
    let (prefix, rest) = longest_parsing_prefix(content);
    let Some(prefix) = prefix else {
        // Nothing parses: all of the text is unread.
        return KeyRead {
            value: None,
            unreadable: may_spell_key(content),
        };
    };
    let own = top_level_key(&prefix);
    match own
        .clone()
        .filter(|k| super::crypto::canonical_secret(k).is_ok())
    {
        Some(key) => KeyRead {
            value: Some(key),
            unreadable: may_spell_key(rest),
        },
        None => KeyRead {
            value: None,
            // A string that is no key is kept and reported, never cut away.
            unreadable: own.is_some() || may_spell_key(rest),
        },
    }
}

/// The top-level `encryption_secret` of `table`, when it is a string that is not
/// blank.
fn top_level_key(table: &toml::Table) -> Option<String> {
    table
        .get(KEY_NAME)
        .and_then(|v| v.as_str())
        .filter(|k| !k.trim().is_empty())
        .map(str::to_string)
}

/// The longest prefix of whole lines of `content` that parses (a byte-order mark
/// on its first line ignored), with the table it gives and the text after it.
/// Every prefix up to the cap is tried, and a prefix that does not parse (it ends
/// inside an array, a string or an inline table) does not end the search: the
/// last one that parses wins. No prefix parses (or the cap is reached at once): no
/// table, and all of `content` is the rest.
fn longest_parsing_prefix(content: &str) -> (Option<toml::Table>, &str) {
    let text = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut best: Option<(toml::Table, usize)> = None;
    let mut end = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        end += line.len();
        if n >= PREFIX_MAX_LINES || end > PREFIX_MAX_BYTES {
            break;
        }
        if let Ok(table) = text[..end].parse::<toml::Table>() {
            best = Some((table, end));
        }
    }
    match best {
        Some((table, end)) => (Some(table), &text[end..]),
        None => (None, content),
    }
}

/// Whether `text` could spell the key's name: it contains it, or an escape that a
/// quoted key can spell it with.
fn may_spell_key(text: &str) -> bool {
    text.contains(KEY_NAME) || ["\\u", "\\U", "\\x"].iter().any(|e| text.contains(e))
}

/// The top-level `encryption_secret` of `content` for the boot recovery: see
/// [`read_key`] (the value it finds, whatever it says about the rest).
pub fn salvage_key_line(content: &str) -> Option<String> {
    read_key(content).value
}
