//! Size and display rules shared by contact invitations and mirrored discussions.
/// Longest pseudo carried by an invite code, in characters.
pub const MAX_PSEUDO_CHARS: usize = 64;

/// A character that changes how the text around it reads without showing
/// itself: a control, a bidi embedding, override or isolate, a zero-width
/// space or joiner, a direction mark, a blank letter, a tag.
pub fn is_spoofing_char(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}'
            | '\u{17B4}' | '\u{17B5}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{2800}'
            | '\u{3164}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0000}'..='\u{E007F}')
}

/// A character that only shows as part of the one before it.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{180B}'..='\u{180F}' | '\u{FE00}'..='\u{FE0F}'
        | '\u{E0100}'..='\u{E01EF}')
}

/// What a peer sent as a title or a name, fit to show: no control or invisible
/// character, single spaces only (padding would push away the mark that says
/// who shared it), and capped.
pub fn peer_text(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .chars()
        .filter_map(|c| match c {
            // Blank but as wide as a letter, or a line break: a space.
            '\u{115F}' | '\u{1160}' | '\u{2028}' | '\u{2029}' | '\u{2800}' | '\u{3164}'
            | '\u{FFA0}' => Some(' '),
            c if c.is_control() => Some(' '),
            // No width: a space would cut the word.
            c if is_spoofing_char(c) => None,
            c => Some(c),
        })
        .collect();
    let trimmed = clean
        .split_whitespace()
        .filter(|word| !word.chars().all(is_mark))
        .collect::<Vec<_>>()
        .join(" ");
    match trimmed.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}…", trimmed[..cut].trim_end()),
        None => trimmed,
    }
}

#[cfg(test)]
mod tests {
    use super::peer_text;

    #[test]
    fn a_name_keeps_no_invisible_character_and_no_padding() {
        for blank in ['\u{2028}', '\u{2800}', '\u{3164}', '\u{FFA0}', '\n', ' '] {
            let padded = format!("{blank}Alice{}Bob{blank}", blank.to_string().repeat(40));
            assert_eq!(peer_text(&padded, 64), "Alice Bob", "{:x}", blank as u32);
        }
        for hidden in [
            '\u{00AD}',
            '\u{061C}',
            '\u{200D}',
            '\u{202E}',
            '\u{2060}',
            '\u{FEFF}',
            '\u{E0041}',
        ] {
            let split = format!("{hidden}Ali{hidden}ce Bob{hidden}");
            assert_eq!(peer_text(&split, 64), "Alice Bob", "{:x}", hidden as u32);
        }
        for mark in ['\u{0301}', '\u{180B}', '\u{FE0F}', '\u{E0100}'] {
            let padded = format!("Alice{}", format!(" {mark}").repeat(40));
            assert_eq!(peer_text(&padded, 64), "Alice", "{:x}", mark as u32);
        }
        assert_eq!(
            peer_text("Équipe  ❤\u{FE0F} 日本", 64),
            "Équipe ❤\u{FE0F} 日本"
        );
        assert_eq!(peer_text("Alice Bob", 6), "Alice…");
    }
}
