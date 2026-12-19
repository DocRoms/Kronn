//! The `Content-Disposition` of a downloaded export.
//!
//! A header carries bytes, and a browser reads a non-ASCII byte of
//! `filename="…"` as Latin-1: « Prévenir » became « PrÃ©venir ». The name
//! travels percent-encoded in `filename*` (RFC 6266, RFC 5987), with an ASCII
//! `filename` for a reader that ignores it.

/// `attachment; filename="<ascii>"; filename*=UTF-8''<percent-encoded>`, of
/// `filename` as one plain name ([`plain_name`]).
pub fn attachment(filename: &str) -> String {
    disposition("attachment", filename)
}

/// [`attachment`]'s value for a file the browser shows in place.
pub fn inline(filename: &str) -> String {
    disposition("inline", filename)
}

fn disposition(kind: &str, filename: &str) -> String {
    let filename = plain_name(filename);
    let fallback: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut encoded = String::with_capacity(filename.len());
    for byte in filename.bytes() {
        // attr-char of RFC 5987: kept as is, every other byte percent-encoded.
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

/// `filename` as the name of one file in the download folder: a path
/// separator becomes `-`, a control or [`formatting`] character goes but for a
/// [`joiner`] between two characters it can join, a run of dots is one dot
/// (`..` names the parent), and leading or trailing dots and spaces go (a
/// hidden file). Nothing left: `export`.
fn plain_name(filename: &str) -> String {
    let shown: Vec<char> = filename
        .chars()
        .filter(|&c| !c.is_control() && (joiner(c) || !formatting(c)))
        .collect();
    let joins = |at: Option<usize>| at.and_then(|at| shown.get(at)).is_some_and(|&c| joined(c));
    let mut name = String::with_capacity(filename.len());
    for (at, &c) in shown.iter().enumerate() {
        let joining = joins(at.checked_sub(1)) && joins(Some(at + 1));
        if joiner(c) && !joining {
            continue;
        }
        let c = if matches!(c, '/' | '\\') { '-' } else { c };
        if !(c == '.' && name.ends_with('.')) {
            name.push(c);
        }
    }
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if name.is_empty() {
        "export".to_owned()
    } else {
        name.to_owned()
    }
}

/// A format character (General_Category=Cf, Unicode 16): invisible, it can
/// show a name other than the one saved (« invoice\u{202E}gnp.exe » reads
/// « invoiceexe.png »). The interface drops `\p{Cf}` (downloadBlob.ts).
fn formatting(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061C}'
            | '\u{06DD}'
            | '\u{070F}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08E2}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{110BD}'
            | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// ZWNJ or ZWJ: scripts and emoji need them, so each stays where it joins two
/// characters ([`joined`]), never alone or beside a dot.
fn joiner(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}')
}

/// A character a joiner joins: an ASCII letter or digit, or any other
/// character beyond ASCII that is not a space (a letter, a mark, an emoji).
fn joined(c: char) -> bool {
    c.is_ascii_alphanumeric() || !(c.is_ascii() || c.is_whitespace() || joiner(c))
}

#[cfg(test)]
mod tests {
    use super::{attachment, inline, plain_name};

    #[test]
    fn an_accented_name_travels_in_ascii_and_reads_back_whole() {
        let value = attachment("Prévenir-Grace.kronn-workflow.json");
        assert!(value.is_ascii(), "{value}");
        assert_eq!(
            value,
            "attachment; filename=\"Pr-venir-Grace.kronn-workflow.json\"; \
             filename*=UTF-8''Pr%C3%A9venir-Grace.kronn-workflow.json"
        );
        let header = axum::http::HeaderValue::from_str(&value).unwrap();
        assert_eq!(header.to_str().unwrap(), value);
    }

    #[test]
    fn a_name_cannot_break_out_of_its_parameter() {
        let value = attachment("a\"; filename=b\r\n.json");
        assert!(value.is_ascii() && !value.contains('\r') && !value.contains('\n'));
        assert!(
            value.starts_with("attachment; filename=\"a---filename-b.json\"; "),
            "{value}"
        );
        assert!(
            value.ends_with("filename*=UTF-8''a%22%3B%20filename%3Db.json"),
            "{value}"
        );
        assert_eq!(
            attachment("日報.json"),
            "attachment; filename=\"--.json\"; filename*=UTF-8''%E6%97%A5%E5%A0%B1.json"
        );
    }

    #[test]
    fn a_file_shown_in_place_carries_the_same_plain_name() {
        assert_eq!(
            inline("../Prévenir \"a\"\r\n.png"),
            "inline; filename=\"-Pr-venir--a-.png\"; filename*=UTF-8''-Pr%C3%A9venir%20%22a%22.png"
        );
    }

    #[test]
    fn a_name_loses_the_characters_that_disguise_it_and_keeps_joiners() {
        assert_eq!(
            inline("invoice\u{202E}gnp.exe"),
            "inline; filename=\"invoicegnp.exe\"; filename*=UTF-8''invoicegnp.exe"
        );
        for c in [
            '\u{061C}', '\u{200B}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}',
            '\u{202D}', '\u{202E}', '\u{2060}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
            '\u{FEFF}',
        ] {
            let value = attachment(&format!("a{c}.{c}.b{c}.json"));
            let encoded = value.split("filename*=UTF-8''").nth(1).unwrap();
            assert_eq!(percent_decoded(encoded), "a.b.json", "U+{:04X}", c as u32);
        }
        for joiner in ['\u{200C}', '\u{200D}'] {
            let name = format!("👩{joiner}💻.json");
            let encoded = attachment(&name)
                .split("filename*=UTF-8''")
                .nth(1)
                .unwrap()
                .to_owned();
            assert_eq!(percent_decoded(&encoded), name);
        }
    }

    #[test]
    fn a_name_loses_every_format_character_and_keeps_a_joiner_only_where_it_joins() {
        // The other ranges of General_Category=Cf, by their ends.
        let others = "\u{00AD}\u{0600}\u{0605}\u{06DD}\u{070F}\u{0890}\u{0891}\u{08E2}\u{180E}\
                      \u{2061}\u{2064}\u{206A}\u{206F}\u{FFF9}\u{FFFB}\u{110BD}\u{110CD}\
                      \u{13430}\u{1343F}\u{1BCA0}\u{1BCA3}\u{1D173}\u{1D17A}\u{E0001}\u{E0020}\
                      \u{E007F}";
        for c in others.chars() {
            let name = format!("a{c}.{c}.b{c}.json");
            assert_eq!(plain_name(&name), "a.b.json", "U+{:04X}", c as u32);
        }
        for (name, plain) in [
            ("\u{200D}", "export"),
            ("\u{200C}", "export"),
            (".\u{200D}.", "export"),
            ("\u{00AD}", "export"),
            ("\u{00AD}.bashrc", "bashrc"),
            ("\u{200D}.bashrc", "bashrc"),
            ("\u{E0001}.\u{E0020}bashrc", "bashrc"),
            ("a.\u{200D}json", "a.json"),
            ("a \u{200D}b.json", "a b.json"),
            ("a\u{200C}\u{200D}b.json", "ab.json"),
            ("a\u{200D}b.json", "a\u{200D}b.json"),
            ("می\u{200C}خواهم.json", "می\u{200C}خواهم.json"),
            ("क्\u{200D}ष.json", "क्\u{200D}ष.json"),
            ("👩\u{00AD}\u{200D}💻.json", "👩\u{200D}💻.json"),
        ] {
            assert_eq!(plain_name(name), plain, "{name:?}");
        }
    }

    #[test]
    fn a_name_cannot_climb_out_of_the_download_folder_nor_hide() {
        for (name, plain) in [
            ("../../.bashrc", "-.-.bashrc"),
            ("..\\..\\Startup\\run.json", "-.-Startup-run.json"),
            ("a/b\\c.json", "a-b-c.json"),
            ("..json", "json"),
            ("Notes...kronn-qp.json", "Notes.kronn-qp.json"),
            (" .hidden.json. ", "hidden.json"),
            ("...", "export"),
            ("%2F..%5C.json", "%2F.%5C.json"),
        ] {
            let value = attachment(name);
            let encoded = value.split("filename*=UTF-8''").nth(1).unwrap();
            let decoded = percent_decoded(encoded);
            assert_eq!(decoded, plain, "{name}");
            for read in [decoded.as_str(), value.split('"').nth(1).unwrap()] {
                assert!(
                    !read.contains(['/', '\\']) && !read.contains("..") && !read.starts_with('.'),
                    "{name}: {read}"
                );
            }
        }
    }

    /// What a browser reads of a `filename*` value.
    fn percent_decoded(value: &str) -> String {
        let mut bytes = Vec::new();
        let mut rest = value.as_bytes();
        while let Some((&byte, tail)) = rest.split_first() {
            if byte == b'%' {
                let hex = std::str::from_utf8(&tail[..2]).unwrap();
                bytes.push(u8::from_str_radix(hex, 16).unwrap());
                rest = &tail[2..];
            } else {
                bytes.push(byte);
                rest = tail;
            }
        }
        String::from_utf8(bytes).unwrap()
    }
}
