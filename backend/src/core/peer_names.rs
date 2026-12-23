//! Size and display rules shared by contact invitations and mirrored discussions.
/// Longest pseudo carried by an invite code, in characters.
pub const MAX_PSEUDO_CHARS: usize = 64;

/// A character that changes how the text around it reads without showing
/// itself: a control, a bidi embedding, override or isolate, a zero-width
/// space or joiner, a direction mark.
pub fn is_spoofing_char(c: char) -> bool {
    c.is_control()
        || ('\u{200B}'..='\u{200F}').contains(&c)
        || ('\u{202A}'..='\u{202E}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

/// What a peer sent as a title or a name, fit to show: no control or
/// invisible direction character, no surrounding blanks, and capped.
pub fn peer_text(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .chars()
        .map(|c| if is_spoofing_char(c) { ' ' } else { c })
        .collect();
    let trimmed = clean.trim();
    match trimmed.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", trimmed[..cut].trim_end()),
        None => trimmed.to_owned(),
    }
}
