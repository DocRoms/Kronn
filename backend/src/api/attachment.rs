//! The `Content-Disposition` of a downloaded export.
//!
//! A header carries bytes, and a browser reads a non-ASCII byte of
//! `filename="…"` as Latin-1: « Prévenir » became « PrÃ©venir ». The name
//! travels percent-encoded in `filename*` (RFC 6266, RFC 5987), with an ASCII
//! `filename` for a reader that ignores it.

/// `attachment; filename="<ascii>"; filename*=UTF-8''<percent-encoded>`.
pub fn attachment(filename: &str) -> String {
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
    for byte in filename.bytes().filter(|byte| !byte.is_ascii_control()) {
        // attr-char of RFC 5987: kept as is, every other byte percent-encoded.
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
mod tests {
    use super::attachment;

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
            value.starts_with("attachment; filename=\"a---filename-b--.json\"; "),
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
}
