//! The language Kronn speaks in a room (KT-1316): the discussion's own
//! `language`, one of the four the interface has (KT-2500). Anything else — a
//! language with no translation — reads English rather than guessing.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RoomLang {
    #[default]
    En,
    Fr,
    Es,
    Zh,
}

impl RoomLang {
    /// The four languages, in `pick`'s order.
    pub const ALL: [RoomLang; 4] = [Self::Fr, Self::En, Self::Es, Self::Zh];

    /// `fr`, `es-ES`, `zh_CN`… read by their primary code; anything else
    /// reads English.
    pub fn from_code(code: &str) -> Self {
        let primary = code
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match primary.as_str() {
            "fr" => Self::Fr,
            "es" => Self::Es,
            "zh" => Self::Zh,
            _ => Self::En,
        }
    }

    /// The text for this language. Every room text goes through here with its
    /// four versions: a test reads each call and refuses a missing one.
    pub fn pick<T>(self, fr: T, en: T, es: T, zh: T) -> T {
        match self {
            Self::Fr => fr,
            Self::En => en,
            Self::Es => es,
            Self::Zh => zh,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    #[test]
    fn each_interface_code_reads_its_language_and_everything_else_reads_english() {
        for (codes, lang) in [
            (["fr", "FR", " fr ", "fr-CA", "fr_BE"], RoomLang::Fr),
            (["es", "ES", " es ", "es-MX", "es_ES"], RoomLang::Es),
            (["zh", "ZH", " zh ", "zh-CN", "zh_TW"], RoomLang::Zh),
            (["en", "en-US", "de", "", "frisian"], RoomLang::En),
        ] {
            for code in codes {
                assert_eq!(RoomLang::from_code(code), lang, "{code}");
            }
        }
    }

    #[test]
    fn pick_returns_the_text_of_the_language() {
        let pick = |lang: RoomLang| lang.pick("bonjour", "hello", "hola", "你好");
        assert_eq!(pick(RoomLang::Fr), "bonjour");
        assert_eq!(pick(RoomLang::En), "hello");
        assert_eq!(pick(RoomLang::Es), "hola");
        assert_eq!(pick(RoomLang::Zh), "你好");
    }

    // ─── KT-2500: every room text has its four versions ─────────────────────

    /// The end of a string literal starting at `at` (a `"` or an `r"`/`r#"`).
    fn literal_end(text: &[u8], at: usize) -> usize {
        if text[at] == b'r' {
            let mut hashes = 0;
            while text[at + 1 + hashes] == b'#' {
                hashes += 1;
            }
            let body = at + 2 + hashes;
            let mut close = vec![b'"'];
            close.extend(vec![b'#'; hashes]);
            let rest = &text[body..];
            let found = rest
                .windows(close.len())
                .position(|window| window == close.as_slice())
                .expect("a closed raw string");
            return body + found + close.len();
        }
        let mut index = at + 1;
        loop {
            match text[index] {
                b'\\' => index += 2,
                b'"' => return index + 1,
                _ => index += 1,
            }
        }
    }

    fn starts_literal(text: &[u8], at: usize) -> bool {
        match text[at] {
            b'"' => true,
            b'r' => {
                let word_before =
                    at > 0 && (text[at - 1].is_ascii_alphanumeric() || text[at - 1] == b'_');
                let mut next = at + 1;
                while text.get(next) == Some(&b'#') {
                    next += 1;
                }
                !word_before && text.get(next) == Some(&b'"')
            }
            _ => false,
        }
    }

    /// The arguments of the call whose `(` is at `open`, as source text.
    fn call_args(source: &str, open: usize) -> Vec<String> {
        let text = source.as_bytes();
        let (mut depth, mut start, mut index) = (0usize, open + 1, open);
        let mut args = Vec::new();
        loop {
            if starts_literal(text, index) {
                index = literal_end(text, index);
                continue;
            }
            if text[index] == b'\'' {
                // A char literal ('a', '\n', '"'), else a lifetime.
                if text.get(index + 1) == Some(&b'\\') && text.get(index + 3) == Some(&b'\'') {
                    index += 4;
                    continue;
                }
                if text.get(index + 2) == Some(&b'\'') {
                    index += 3;
                    continue;
                }
            }
            if text[index..].starts_with(b"//") {
                index += source[index..].find('\n').unwrap_or(0);
                continue;
            }
            match text[index] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        args.push(source[start..index].trim().to_string());
                        args.retain(|arg| !arg.is_empty());
                        return args;
                    }
                }
                b',' if depth == 1 => {
                    args.push(source[start..index].trim().to_string());
                    start = index + 1;
                }
                _ => {}
            }
            index += 1;
        }
    }

    /// The text of the first string literal of an argument, if it has one.
    fn first_literal(arg: &str) -> Option<String> {
        let text = arg.as_bytes();
        let at = (0..text.len()).find(|&index| starts_literal(text, index))?;
        let end = literal_end(text, at);
        let raw = &arg[at..end];
        let body = raw.trim_start_matches('r').trim_matches('#');
        Some(body[1..body.len() - 1].to_string())
    }

    /// The end of the block whose `{` is at `open`.
    fn block_end(text: &[u8], open: usize) -> usize {
        let (mut depth, mut index) = (0usize, open);
        loop {
            if starts_literal(text, index) {
                index = literal_end(text, index);
                continue;
            }
            if text[index..].starts_with(b"//") {
                while text[index] != b'\n' {
                    index += 1;
                }
                continue;
            }
            if text[index] == b'\'' {
                if text.get(index + 1) == Some(&b'\\') && text.get(index + 3) == Some(&b'\'') {
                    index += 4;
                    continue;
                }
                if text.get(index + 2) == Some(&b'\'') {
                    index += 3;
                    continue;
                }
            }
            match text[index] {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return index + 1;
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    /// The source without its test modules, line numbers kept: what ships.
    fn shipped(source: &str) -> String {
        let text = source.as_bytes();
        let mut kept = String::with_capacity(source.len());
        let mut index = 0;
        while index < source.len() {
            let line_end = source[index..]
                .find('\n')
                .map_or(source.len(), |at| index + at);
            let attribute = source[index..line_end].trim_start();
            let next = source[(line_end + 1).min(source.len())..]
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start();
            let test_module = (attribute.starts_with("#[cfg(test)]")
                || attribute.starts_with("#[cfg(all(test"))
                && next.contains("mod ")
                && next.ends_with('{');
            if test_module {
                let open = line_end + 1 + source[line_end + 1..].find('{').unwrap();
                let end = block_end(text, open);
                kept.extend(source[index..end].matches('\n').map(|_| '\n'));
                index = end;
                continue;
            }
            let through = (line_end + 1).min(source.len());
            kept.push_str(&source[index..through]);
            index = through;
        }
        kept
    }

    fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if path.is_dir() {
                if name != "uptests" && name != "tests" {
                    rust_files(&path, found);
                }
            } else if name.ends_with(".rs") && !name.contains("test") && name != "room_lang.rs" {
                found.push(path);
            }
        }
    }

    /// Whether the `RoomLang::<variant>` ending at `end` is a pattern: an arm,
    /// an alternative, or a comparison that splits the languages in two.
    fn is_pattern(source: &str, start: usize, end: usize) -> bool {
        let line_start = source[..start].rfind('\n').map_or(0, |at| at + 1);
        let before = &source[line_start..start];
        if before.trim_end().ends_with("==")
            || before.trim_end().ends_with("!=")
            || before.contains("matches!(")
            || before.trim_end().ends_with("let")
        {
            return true;
        }
        let after = source[end..].trim_start_matches([' ', '\n', ',', ')', '\t']);
        after.starts_with("=>") || after.starts_with('|') || after.starts_with("if ")
    }

    #[test]
    fn every_room_text_has_its_spanish_and_chinese_version() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
        let mut files = Vec::new();
        rust_files(&root, &mut files);
        files.sort();
        let (mut texts, mut problems) = (0, Vec::new());
        for file in &files {
            let source = shipped(&std::fs::read_to_string(file).unwrap());
            let source = source.as_str();
            let name = file.strip_prefix(&root).unwrap().display().to_string();
            let line = |at: usize| source[..at].matches('\n').count() + 1;
            for variant in ["Fr", "En", "Es", "Zh"] {
                let needle = format!("RoomLang::{variant}");
                for (start, _) in source.match_indices(&needle) {
                    let end = start + needle.len();
                    let whole = !source[end..].starts_with(|c: char| c.is_alphanumeric());
                    if whole && is_pattern(source, start, end) {
                        problems.push(format!(
                            "{name}:{}: `{needle}` as a pattern: write the four texts with `pick`",
                            line(start)
                        ));
                    }
                }
            }
            for (at, _) in source.match_indices(".pick(") {
                let args = call_args(source, at + ".pick".len());
                let place = format!("{name}:{}", line(at));
                if args.len() != 4 {
                    problems.push(format!("{place}: pick takes fr, en, es, zh"));
                    continue;
                }
                let [fr, en, es, zh] = [0, 1, 2, 3].map(|index| first_literal(&args[index]));
                // A text built elsewhere (`trigger.reason()`): its versions are checked there.
                let Some(en) = en else { continue };
                texts += 1;
                let worded = en.chars().any(char::is_alphabetic);
                for (code, text) in [("fr", fr), ("es", es), ("zh", zh)] {
                    match text {
                        None => problems.push(format!("{place}: no {code} text")),
                        Some(text) if text.trim().is_empty() && !en.trim().is_empty() => {
                            problems.push(format!("{place}: empty {code} text"))
                        }
                        Some(text) if worded && code != "fr" && text == en => {
                            problems.push(format!("{place}: the {code} text is the English one"))
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        assert!(texts > 50, "the scan found only {texts} room texts");
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_scan_refuses_a_missing_or_copied_translation_and_a_split_pattern() {
        let call = r#"lang.pick("Validation arrêtée", "Validation stopped", format!("Validación {x}"), "Validation stopped")"#;
        let args = call_args(call, call.find('(').unwrap());
        assert_eq!(args.len(), 4);
        assert_eq!(first_literal(&args[2]).as_deref(), Some("Validación {x}"));
        assert_eq!(first_literal(&args[3]), first_literal(&args[1]));
        for pattern in [
            "match lang { RoomLang::Fr => a, _ => b }",
            "if lang == RoomLang::Fr { a } else { b }",
            "match (x, lang) { (_, RoomLang::Es | RoomLang::En) => a }",
        ] {
            let at = pattern.find("RoomLang::").unwrap();
            assert!(
                is_pattern(pattern, at, at + "RoomLang::Fr".len()),
                "{pattern}"
            );
        }
        let value = "notice_in(\n    RoomLang::Fr,\n    kind,\n)";
        let at = value.find("RoomLang::").unwrap();
        assert!(!is_pattern(value, at, at + "RoomLang::Fr".len()));
    }
    /// The end of the parenthesised call whose `(` is at `open`.
    fn paren_end(text: &[u8], open: usize) -> usize {
        let (mut depth, mut index) = (0usize, open);
        loop {
            if starts_literal(text, index) {
                index = literal_end(text, index);
                continue;
            }
            if text[index..].starts_with(b"//") {
                while text[index] != b'\n' {
                    index += 1;
                }
                continue;
            }
            match text[index] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return index + 1;
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    /// KT-2560 — a room notice is a markdown title (`**…**`) the orchestrator
    /// posts: written in French alone, it bypasses `RoomLang`. Every such
    /// literal that reads French must sit inside a `pick`.
    #[test]
    fn no_room_notice_reads_french_outside_a_pick() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
        let mut files = Vec::new();
        rust_files(&root, &mut files);
        files.sort();
        let french = |text: &str| {
            text.chars().any(|c| "éèêàùçôîûœ".contains(c))
                || [
                    " le ", " la ", " les ", " des ", " une ", " est ", " sans ", " pour ",
                ]
                .iter()
                .any(|word| text.contains(word))
        };
        // Known and not room notices: a prompt written for an agent, and an audit
        // helper that picks its language by hand. Nothing else is exempt.
        const EXEMPT: [&str; 2] = ["api/agent_jobs.rs", "api/audit/helpers.rs"];
        let mut problems = Vec::new();
        for file in &files {
            let source = shipped(&std::fs::read_to_string(file).unwrap());
            let text = source.as_bytes();
            let name = file.strip_prefix(&root).unwrap().display().to_string();
            if EXEMPT.contains(&name.as_str()) {
                continue;
            }
            let picks: Vec<(usize, usize)> = source
                .match_indices(".pick(")
                .map(|(at, _)| (at, paren_end(text, at + ".pick".len())))
                .collect();
            let mut index = 0;
            while index < text.len() {
                if text[index..].starts_with(b"//") {
                    index += source[index..].find('\n').unwrap_or(text.len() - index);
                    continue;
                }
                if text[index] == b'\'' {
                    if text.get(index + 1) == Some(&b'\\') && text.get(index + 3) == Some(&b'\'') {
                        index += 4;
                        continue;
                    }
                    if text.get(index + 2) == Some(&b'\'') {
                        index += 3;
                        continue;
                    }
                }
                if !starts_literal(text, index) {
                    index += 1;
                    continue;
                }
                let end = literal_end(text, index);
                let body = source[index..end].trim_start_matches('r').trim_matches('#');
                let body = &body[1..body.len() - 1];
                let inside_pick = picks.iter().any(|&(from, to)| from <= index && index < to);
                if body.starts_with("**") && french(body) && !inside_pick {
                    let line = source[..index].matches('\n').count() + 1;
                    problems.push(format!(
                        "{name}:{line}: a French room notice outside `pick`"
                    ));
                }
                index = end;
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
