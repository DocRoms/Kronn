//! KT-1745 — a guard, not a behaviour test: every function that runs `git` on a
//! worker's worktree builds its command through `lane_git`, never `git_cmd()` nor
//! `cmd::agent_git_output` (drivers off, but the repository found from the directory).
//!
//! A `git_cmd()` that is not the lane builder lets git discover the repository
//! from the worktree (so from the `.git` file the worker writes) and run the
//! hooks, filters and programs that repository names, as the host user. A line
//! that is legitimate (the registered checkout, the user's own checkout) carries
//! a `lane-git-allow:` comment, on its line or the one above, saying why.
//!
//! A lint on the source text against a plain spawn written by mistake, not a proof against
//! code written to fool it: tokens a macro synthesizes and function pointers stored in data
//! stay out of its sight.

use std::path::Path;

fn source(relative: &str) -> String {
    let path = Path::new(crate::BACKEND_DIR).join("src").join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The production part of a file: each module a production build leaves out (`#[cfg(..)]`
/// needing `test` or `test-support` on a `mod`) cut to its own `;` or closing brace, read
/// on the code alone (KT-2278); its lines stay, blank.
fn production(text: &str) -> String {
    let code = blanked(text, true);
    let mut kept = String::with_capacity(text.len());
    let (mut from, mut at) = (0, 0);
    while let Some(found) = code[at..].find("#[cfg(") {
        let attribute = at + found;
        let Some(end) = attribute_end(&code, attribute) else {
            break;
        };
        at = end;
        if !test_only(&text[attribute..end], &code[attribute..end]) {
            continue;
        }
        let Some(module) = module_after(&code, end) else {
            continue;
        };
        let cut = item_end(&code, module);
        kept.push_str(&text[from..attribute]);
        kept.extend(std::iter::repeat_n(
            '\n',
            text[attribute..cut].matches('\n').count(),
        ));
        (from, at) = (cut, cut);
    }
    kept.push_str(&text[from..]);
    kept
}

/// Where the attribute that opens at `code[open]` (`#[`) ends, just past its `]`.
fn attribute_end(code: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in code[open..].char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Where the item after `code[from]` starts, past spacing and attributes, when it is a
/// module (`mod`, `pub mod`, `pub(..) mod`).
fn module_after(code: &str, from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        at = code.len() - code[at..].trim_start().len();
        if !code[at..].starts_with("#[") {
            break;
        }
        at = attribute_end(code, at)?;
    }
    let mut rest = &code[at..];
    if let Some(after) = rest.strip_prefix("pub") {
        let spaced = after.trim_start();
        rest = if spaced.starts_with('(') {
            spaced[parenthesised(spaced, 0)?.len() + 2..].trim_start()
        } else if after.starts_with(char::is_whitespace) {
            spaced
        } else {
            return None;
        };
    }
    rest.strip_prefix("mod")
        .is_some_and(|after| after.starts_with(char::is_whitespace))
        .then_some(at)
}

/// Whether the attribute (`raw` as written, `code` the same bytes blanked) is a `#[cfg(..)]`
/// a production build leaves out (KT-2278): it needs `test` or the `test-support` feature;
/// `not(test)` is compiled.
fn test_only(raw: &str, code: &str) -> bool {
    let Some(rest) = code.strip_prefix("#[cfg(") else {
        return false;
    };
    let from = code.len() - rest.len();
    let mut depth = 1;
    for (at, c) in rest.char_indices() {
        depth += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        if depth == 0 {
            return in_production(&raw[from..from + at], &rest[..at]) == Some(false);
        }
    }
    false
}

/// Whether a production build has the `cfg` predicate (`raw` as written, `code` the same
/// bytes blanked, where its structure is read): `None` when the target decides.
fn in_production(raw: &str, code: &str) -> Option<bool> {
    let start = code.len() - code.trim_start().len();
    let end = code.trim_end().len().max(start);
    let (raw, code) = (&raw[start..end], &code[start..end]);
    let list = |name: &str| {
        let inner = code
            .strip_prefix(name)?
            .strip_prefix('(')?
            .strip_suffix(')')?;
        let raw = &raw[name.len() + 1..name.len() + 1 + inner.len()];
        let mut items = Vec::new();
        let (mut depth, mut from) = (0, 0);
        for (at, c) in inner.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    items.push(in_production(&raw[from..at], &inner[from..at]));
                    from = at + 1;
                }
                _ => {}
            }
        }
        if !inner[from..].trim().is_empty() {
            items.push(in_production(&raw[from..], &inner[from..]));
        }
        Some(items)
    };
    if let Some(items) = list("all") {
        return if items.contains(&Some(false)) {
            Some(false)
        } else {
            items.iter().all(|item| *item == Some(true)).then_some(true)
        };
    }
    if let Some(items) = list("any") {
        return if items.contains(&Some(true)) {
            Some(true)
        } else {
            items
                .iter()
                .all(|item| *item == Some(false))
                .then_some(false)
        };
    }
    if let Some(items) = list("not") {
        return items.first().copied().flatten().map(|item| !item);
    }
    let spaced: String = raw.split_whitespace().collect();
    (code == "test" || spaced == "feature=\"test-support\"").then_some(false)
}

/// The text of function `name`, from its `fn` to the brace that closes its body (a
/// method's included). Found on the code alone (KT-2278): a signature or a brace in a
/// comment or a literal is none. Two definitions of one name would leave one unchecked:
/// the list must name it apart.
fn function<'a>(text: &'a str, name: &str) -> &'a str {
    let code = blanked(text, true);
    let definitions = definitions(&code, |declared| declared == name);
    let [(start, _)] = definitions[..] else {
        panic!(
            "function `{name}`: {} definitions, one expected (none: the guard list is stale)",
            definitions.len()
        );
    };
    &text[start..item_end(&code, start)]
}

/// Where each function `code` (its comments and literals blanked) defines starts (its
/// `fn`), and where its name lies (a raw `r#` left out), for the names `wanted` keeps: the
/// `fn` token after an item's qualifiers alone, a name, then `(` or `<` (KT-2278). A type
/// `fn(..)` names none, nor a `fn` among a macro call's tokens.
fn definitions(code: &str, wanted: impl Fn(&str) -> bool) -> Vec<(usize, std::ops::Range<usize>)> {
    let mut found = Vec::new();
    for (at, _) in code.match_indices("fn") {
        let after = &code[at + 2..];
        let named = after.trim_start();
        if !starts_identifier(code, at)
            || after.starts_with(word)
            || named.len() == after.len()
            || !only_qualifiers(qualifiers(code, at))
        {
            continue;
        }
        let named = named.strip_prefix("r#").unwrap_or(named);
        let length = named.find(|c: char| !word(c)).unwrap_or(named.len());
        let opens = named[length..].trim_start().starts_with(['(', '<']);
        if length > 0 && opens && wanted(&named[..length]) {
            let name_at = code.len() - named.len();
            found.push((at, name_at..name_at + length));
        }
    }
    found
}

/// Whether `c` belongs in an identifier.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `qualifiers` are a function's own alone (`pub(crate) const async unsafe extern " "`):
/// its `fn` then starts an item, not a token of a macro call (`run!(fn git_cmd())`).
fn only_qualifiers(qualifiers: &str) -> bool {
    const WORDS: [&str; 7] = [
        "pub", "const", "async", "unsafe", "extern", "default", "safe",
    ];
    let mut rest = qualifiers.trim_start();
    while !rest.is_empty() {
        if let Some(abi) = rest.strip_prefix('"') {
            let Some(close) = abi.find('"') else {
                return false;
            };
            rest = &abi[close + 1..];
        } else {
            let length = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
            if !WORDS.contains(&&rest[..length]) {
                return false;
            }
            let after = rest[length..].trim_start();
            rest = if &rest[..length] == "pub" && after.starts_with('(') {
                let Some(scope) = parenthesised(after, 0) else {
                    return false;
                };
                &after[scope.len() + 2..]
            } else {
                &rest[length..]
            };
        }
        rest = rest.trim_start();
    }
    true
}

/// The byte ranges of the function names `code` (literals and comments blanked) defines: a
/// builder's name there is its definition, not a call.
fn defined_names(code: &str) -> Vec<std::ops::Range<usize>> {
    definitions(code, |_| true)
        .into_iter()
        .map(|(_, name)| name)
        .collect()
}

/// Whether `at` lies in one of the `names`.
fn in_a_name(names: &[std::ops::Range<usize>], at: usize) -> bool {
    names.iter().any(|name| name.contains(&at))
}

/// What qualifies the function whose `fn` is at `code[at]`: the code before it, back to
/// the item or attribute ahead of it (`pub(crate) async`, `extern " "`).
fn qualifiers(code: &str, at: usize) -> &str {
    let before = &code[..at];
    let from = before.rfind([';', '{', '}', ']']).map_or(0, |end| end + 1);
    before[from..].trim()
}

/// Where the item whose signature starts at `code[start]` ends: past the `}` that closes
/// its body, or past the `;` of a body-less declaration. `code` has its comments and
/// literals blanked, so only the code's own braces count; a `{ .. }` inside `<..>`, `(..)`
/// or `[..]` is a const argument, and one right after a macro's `name!` its tokens, not the
/// body (KT-2278); the never type `-> !` names no macro.
fn item_end(code: &str, start: usize) -> usize {
    let (mut depth, mut angle) = (0usize, 0usize);
    for (at, c) in code[start..].char_indices() {
        let at = start + at;
        let after_macro = || {
            code[..at]
                .trim_end()
                .strip_suffix('!')
                .is_some_and(|name| name.trim_end().ends_with(word))
        };
        match c {
            '(' | '[' => depth += 1,
            '{' if depth > 0 || angle > 0 || after_macro() => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '<' if depth == 0 => angle += 1,
            // The `>` of `->` closes nothing.
            '>' if depth == 0 && !code[..at].ends_with('-') => angle = angle.saturating_sub(1),
            ';' if depth == 0 && angle == 0 => return at + 1,
            '{' => return braced_end(code, at).unwrap_or(code.len()),
            _ => {}
        }
    }
    code.len()
}

/// What starts a git process that is not the lane builder.
const SPAWNS: [&str; 8] = [
    "git_cmd()",
    "async_git_cmd()",
    "project_git_cmd()",
    // Open: `Command::new("git".to_string())` is one too.
    "Command::new(\"git\"",
    "sync_cmd(\"git\"",
    "async_cmd(\"git\"",
    // Drivers off, but the repository is the one the directory's `.git` names.
    "agent_touched_git_cmd(",
    "agent_git_output(",
];

/// What starts a program: `Command::new` and every builder `cmd` exports that takes one
/// (KT-2278, held to `cmd.rs` by a test), its first argument naming the program.
const STARTS: [&str; 11] = [
    "Command::new(",
    "sync_cmd(",
    "async_cmd(",
    "sync_cmd_with(",
    "async_cmd_with(",
    "sync_cmd_planned(",
    "async_cmd_planned(",
    "tool_cmd(",
    "sync_tool_cmd(",
    "discovery_cmd(",
    // Split: `cmd`'s count of full-environment sites reads this file's text as well.
    concat!("full_env", "_sync_cmd("),
];

/// The first argument of the call whose `(` is at `code[open]`, as `text` writes it (`code`
/// is the same bytes with the literals blanked, where the structure is read).
fn first_argument<'a>(text: &'a str, code: &str, open: usize) -> &'a str {
    let mut depth = 0usize;
    for (at, c) in code[open + 1..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' | ',' if depth == 0 => return &text[open + 1..open + 1 + at],
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
    }
    &text[open + 1..]
}

/// Whether a literal of `argument` names git as a program (KT-2278): `git`, `git.exe`, or a
/// path ending in either, whatever its case or separators.
fn names_git(argument: &str) -> bool {
    literal_programs(argument)
        .iter()
        .any(|program| matches!(program.as_str(), "git" | "git.exe"))
}

/// Whether a literal of `argument` names a shell (KT-2278): `sh`, `bash`, `zsh`, `dash`,
/// `cmd`, `pwsh` or `powershell`, `.exe` or a path around it, whatever its case.
fn names_shell(argument: &str) -> bool {
    literal_programs(argument).iter().any(|program| {
        matches!(
            program.strip_suffix(".exe").unwrap_or(program),
            "sh" | "bash" | "zsh" | "dash" | "cmd" | "pwsh" | "powershell"
        )
    })
}

/// The last path component of each literal of `argument`, lowercased, either separator.
fn literal_programs(argument: &str) -> Vec<String> {
    let quotes: Vec<usize> = blanked(argument, true)
        .match_indices('"')
        .map(|(at, _)| at)
        .collect();
    quotes
        .chunks(2)
        .filter_map(|pair| {
            let [open, close] = pair else {
                return None;
            };
            let program = argument[open + 1..*close]
                .to_ascii_lowercase()
                .replace('\\', "/");
            program.rsplit('/').next().map(str::to_string)
        })
        .collect()
}

/// The lines of `text` that start a plain git command without saying why.
fn plain_git(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    spawn_lines(text)
        .into_iter()
        .filter(|(_, explained)| !explained)
        .map(|(index, _)| format!("{}: {}", index + 1, lines[index].trim_start()))
        .collect()
}

/// Each line of `text` that starts a plain git process, and whether a `lane-git-allow:` on
/// it or the line above explains it. Read with the comments blanked (KT-2278): a builder's
/// name is no call only where a function of that name is defined, and a start whose first
/// argument names git (`"git.exe"`, `"/usr/bin/git"`, on the lines below too) is a spawn.
fn spawn_lines(text: &str) -> Vec<(usize, bool)> {
    let code = blanked(text, false);
    let structure = blanked(text, true);
    let names = defined_names(&structure);
    let lines: Vec<&str> = text.lines().collect();
    let explained = |index: usize| lines[index].contains("lane-git-allow:");
    let mut found = Vec::new();
    let mut offset = 0;
    for (index, line) in code.split_inclusive('\n').enumerate() {
        let calls = |spawn: &str| -> Vec<usize> {
            line.match_indices(spawn)
                .map(|(at, _)| offset + at)
                .filter(|at| !in_a_name(&names, *at))
                .collect()
        };
        let spawns = SPAWNS.iter().any(|spawn| !calls(spawn).is_empty())
            || STARTS.iter().any(|start| {
                calls(start).into_iter().any(|at| {
                    structure[at..].starts_with(start)
                        && names_git(first_argument(&code, &structure, at + start.len() - 1))
                })
            });
        offset += line.len();
        if spawns {
            found.push((index, explained(index) || index > 0 && explained(index - 1)));
        }
    }
    found
}

/// How many spawn lines of `text` carry a `lane-git-allow:` explanation.
fn explained_git(text: &str) -> usize {
    spawn_lines(text)
        .into_iter()
        .filter(|(_, explained)| *explained)
        .count()
}

/// Whether `text[at..]` starts a whole identifier (no identifier character before it).
fn starts_identifier(text: &str, at: usize) -> bool {
    at == 0
        || !text[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// `text` with its comments blanked and, with `strings`, the contents of its string and
/// character literals too (KT-2278). Byte for byte as long, lines included: an offset in
/// one is the same place in the other.
fn blanked(text: &str, strings: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let blank = |out: &mut Vec<u8>, range: std::ops::Range<usize>| {
        for byte in &mut out[range] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let identifier =
        |at: usize| at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if rest.starts_with(b"//") {
            let end = rest
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |n| at + n);
            blank(&mut out, at..end);
            at = end;
        } else if rest.starts_with(b"/*") {
            let (mut depth, mut end) = (0usize, at);
            while end < bytes.len() {
                if bytes[end..].starts_with(b"/*") {
                    depth += 1;
                    end += 2;
                } else if bytes[end..].starts_with(b"*/") {
                    depth -= 1;
                    end += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    end += 1;
                }
            }
            let end = end.min(bytes.len());
            blank(&mut out, at..end);
            at = end;
        } else if rest.starts_with(b"r#")
            && !identifier(at)
            && rest
                .get(2)
                .is_some_and(|&b| b.is_ascii_alphabetic() || b == b'_' || b >= 0x80)
        {
            // A raw identifier, whole: `r#r"…"` is `r#r` then a string, no raw string.
            let name = rest[2..]
                .iter()
                .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80)
                .count();
            at += 2 + name;
        } else if rest[0] == b'r'
            && (!identifier(at) || matches!(bytes[at - 1], b'b' | b'c') && !identifier(at - 1))
            && rest[1 + rest[1..].iter().take_while(|&&b| b == b'#').count()..].starts_with(b"\"")
        {
            // A raw string: no escape, closed by a quote and as many `#`.
            let hashes = rest[1..].iter().take_while(|&&b| b == b'#').count();
            let open = at + 2 + hashes;
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            let end = bytes[open..]
                .windows(close.len())
                .position(|window| window == close.as_slice())
                .map_or(bytes.len(), |n| open + n);
            if strings {
                blank(&mut out, open..end);
            }
            at = (end + close.len()).min(bytes.len());
        } else if rest[0] == b'"' {
            let mut end = at + 1;
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(bytes.len());
            if strings {
                blank(&mut out, at + 1..end);
            }
            at = end + 1;
        } else if rest[0] == b'\'' {
            // `'x'`, `'\n'` or `'\u{..}'`; anything else is a lifetime.
            let length = if rest.get(1) == Some(&b'\\') {
                rest.get(3..)
                    .and_then(|tail| tail.iter().position(|&b| b == b'\''))
                    .map(|n| n + 4)
            } else {
                let width = match rest.get(1) {
                    Some(&lead) if lead >= 0xF0 => 4,
                    Some(&lead) if lead >= 0xE0 => 3,
                    Some(&lead) if lead >= 0xC0 => 2,
                    _ => 1,
                };
                (rest.get(1 + width) == Some(&b'\'')).then_some(width + 2)
            };
            match length {
                Some(length) => {
                    if strings {
                        blank(&mut out, at + 1..at + length - 1);
                    }
                    at += length;
                }
                None => at += 1,
            }
        } else {
            at += 1;
        }
    }
    String::from_utf8(out).expect("whole characters are blanked")
}

/// The `use` statements of `folded` (spacing folded), each from its path to its `;`.
fn use_statements(folded: &str) -> Vec<&str> {
    folded
        .match_indices("use ")
        .filter(|(at, _)| {
            *at == 0 || matches!(folded.as_bytes()[at - 1], b' ' | b';' | b'{' | b'}' | b')')
        })
        .map(|(at, _)| {
            let statement = &folded[at + "use ".len()..];
            &statement[..statement.find(';').unwrap_or(statement.len())]
        })
        .collect()
}

/// Whether the line `code` starts a `use`, `pub use` or `pub(…) use`.
fn starts_use(code: &str) -> bool {
    code.starts_with("use ")
        || code.starts_with("pub use ")
        || code.starts_with("pub(")
            && code
                .split_once(") ")
                .is_some_and(|(_, rest)| rest.starts_with("use "))
}

/// Spawns the line count cannot see (KT-2100): a call split over lines, a builder renamed
/// by `use … as`, or a builder taken as a value instead of called.
fn hidden_git(text: &str) -> Vec<String> {
    let text = &blanked(text, false);
    let mut found = Vec::new();
    let squeezed: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    // Each spawn whole, and without its closing parenthesis (`Command::new(\n"git",\n)`).
    let mut spawns: Vec<&str> = SPAWNS
        .iter()
        .flat_map(|spawn| [*spawn, spawn.strip_suffix(')').unwrap_or(spawn)])
        .collect();
    spawns.sort_unstable();
    spawns.dedup();
    for spawn in spawns {
        let on_lines: usize = text.lines().map(|line| line.matches(spawn).count()).sum();
        let anywhere = squeezed.matches(spawn).count();
        if anywhere > on_lines {
            found.push(format!("`{spawn}` split over lines"));
        }
    }
    // The git builders and every start (KT-2278); `Command::new` is renamed as `Command`.
    let builders: Vec<&str> = [
        "git_cmd",
        "async_git_cmd",
        "project_git_cmd",
        "agent_touched_git_cmd",
        "agent_git_output",
    ]
    .into_iter()
    .chain(STARTS.iter().map(|start| start.trim_end_matches('(')))
    .collect();
    let renamable: Vec<&str> = builders
        .iter()
        .map(|name| name.split("::").next().unwrap_or(name))
        .collect();
    // A rename spread over lines, or spaced out, read on the text with its spacing folded.
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for name in &renamable {
        let pattern = format!("{name} as ");
        let on_lines: usize = text
            .lines()
            .map(|line| line.matches(&pattern).count())
            .sum();
        if folded.matches(&pattern).count() > on_lines {
            found.push(format!("`{name}` renamed over lines"));
        }
    }
    let code = blanked(text, true);
    let names = defined_names(&code);
    let mut in_use = false;
    let mut offset = 0;
    for (index, line) in code.split_inclusive('\n').enumerate() {
        let line_at = offset;
        offset += line.len();
        let line = line.trim_end_matches(['\n', '\r']);
        let code = line.trim_start();
        let indent = line.len() - code.len();
        // A `use` over several lines names builders without taking them as values.
        let use_line = in_use || starts_use(code);
        in_use = use_line && !code.contains(';');
        for name in &renamable {
            if code.contains(&format!("{name} as ")) {
                found.push(format!("{}: `{name}` renamed: {code}", index + 1));
            }
        }
        if use_line {
            continue;
        }
        for name in &builders {
            for (at, _) in code.match_indices(name) {
                let after = &code[at + name.len()..];
                let defined = in_a_name(&names, line_at + indent + at);
                if starts_identifier(code, at)
                    && !defined
                    && !after.starts_with('(')
                    && !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                {
                    found.push(format!("{}: `{name}` taken as a value: {code}", index + 1));
                }
            }
        }
    }
    found.extend(hidden_lane_builders(text));
    found
}

/// Lane builders out of [`unpinned_git`]'s sight (KT-2278): renamed by `use … as`, reached
/// through a renamed or glob-imported `lane_git` or `cmd`, or taken as a value instead of
/// called. `text` has its comments blanked.
fn hidden_lane_builders(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for statement in use_statements(&folded) {
        for module in ["lane_git", "cmd"] {
            for (at, _) in statement.match_indices(module) {
                let rest = &statement[at + module.len()..];
                if !starts_identifier(statement, at)
                    || rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                {
                    continue;
                }
                let items = rest
                    .strip_prefix("::{")
                    .map(|items| &items[..items.find('}').unwrap_or(items.len())]);
                if rest.starts_with(" as ")
                    || rest.starts_with("::*")
                    || items.is_some_and(|items| {
                        items.split(',').any(|item| {
                            let item = item.trim();
                            item == "*" || item.starts_with("self as ")
                        })
                    })
                {
                    found.push(format!(
                        "`{module}` renamed or glob-imported: use {statement}"
                    ));
                }
            }
        }
        if !statement.contains("lane_git") && !statement.contains("cmd") {
            continue;
        }
        for builder in LANE_BUILDERS {
            let name = builder.trim_end_matches('(');
            let renamed = format!("{} as ", name.split("::").next().unwrap_or(name));
            if statement
                .match_indices(&renamed)
                .any(|(at, _)| starts_identifier(statement, at))
            {
                found.push(format!("`{name}` renamed: use {statement}"));
            }
        }
    }
    // Taken as a value, read on the whole text (a turbofish rustfmt wraps), its `use`
    // statements and literals aside.
    let code = blanked(text, true);
    let names = defined_names(&code);
    let mut uses = Vec::new();
    let mut in_use = None;
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        if in_use.is_none() && starts_use(line.trim_start()) {
            in_use = Some(offset);
        }
        offset += line.len();
        if let Some(from) = in_use.filter(|_| line.contains(';')) {
            uses.push(from..offset);
            in_use = None;
        }
    }
    for builder in LANE_BUILDERS {
        let name = builder.trim_end_matches('(');
        // `git` and `async_git` are words of the code base too: taken qualified only.
        let generic = matches!(name, "git" | "async_git");
        for (at, _) in code.match_indices(name) {
            let after = &code[at + name.len()..];
            if (generic && !code[..at].ends_with("lane_git::"))
                || uses.iter().any(|range| range.contains(&at))
                || !starts_identifier(&code, at)
                || in_a_name(&names, at)
                || after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                || call_open(&code, at + name.len()).is_some()
            {
                continue;
            }
            let line = code[..at].lines().count();
            found.push(format!("{line}: `{name}` taken as a value"));
        }
    }
    found
}

/// The lane builders, which pin git to the repository registered for the directory given.
const LANE_BUILDERS: [&str; 10] = [
    "git(",
    "async_git(",
    "git_or_refuse(",
    "git_keeping_owner_hooks(",
    "git_without_drivers(",
    "git_output_without_drivers(",
    // `cmd`'s entry points behind the two above, called with a `LaneGit`.
    "lane_without_drivers(",
    "lane_output_without_drivers(",
    // The lane reader, and a lane resolved by hand: its `.command()` is pinned (KT-2278).
    "git_output(",
    "LaneGit::resolve(",
];

/// Where the argument list opens of a call whose name ends at `text[from]`: there or after
/// spacing (a comment, blanked by the callers, is spacing), or after a turbofish
/// (`name::<&str>(`, KT-2278).
fn call_open(text: &str, from: usize) -> Option<usize> {
    let rest = text[from..].trim_start();
    if rest.starts_with('(') {
        return Some(text.len() - rest.len());
    }
    let generics = rest.strip_prefix("::")?.trim_start().strip_prefix('<')?;
    let mut depth = 1usize;
    for (at, c) in generics.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth == 0 {
                    let open = generics[at + 1..].trim_start();
                    return open.starts_with('(').then_some(text.len() - open.len());
                }
            }
            '(' | ')' | ';' | '{' | '}' => return None,
            _ => {}
        }
    }
    None
}

/// Whether the file imports `lane_git::git`, so that a bare `git(` is the lane builder.
fn imports_lane_git(text: &str) -> bool {
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    use_statements(&folded).into_iter().any(|statement| {
        let Some((_, items)) = statement.split_once("lane_git::") else {
            return false;
        };
        items == "git"
            || items.starts_with("git as ")
            || items.starts_with('{')
                && items
                    .trim_matches(['{', '}', ' '])
                    .split(',')
                    .any(|item| item.trim() == "git" || item.trim().starts_with("git as "))
    })
}

/// The statements after `from` that act on the binding `name` (it is followed by a `.`
/// somewhere in them), up to the end of the block they are in, each with where it ends.
/// `code` is `text` with its literals blanked: braces and `;` are counted there.
fn later_uses<'a>(text: &'a str, code: &str, from: usize, name: &str) -> Vec<(usize, &'a str)> {
    let mut depth = 0i64;
    let mut end = code.len();
    for (at, c) in code[from..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    end = from + at;
                    break;
                }
            }
            _ => {}
        }
    }
    let acts_on = |statement: &str| {
        let folded = statement
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace(" .", ".");
        let pattern = format!("{name}.");
        folded
            .match_indices(&pattern)
            .any(|(at, _)| starts_identifier(&folded, at))
    };
    let mut statements = Vec::new();
    let mut start = from;
    for (at, _) in code[from..end]
        .match_indices(';')
        .map(|(at, c)| (from + at, c))
        .chain([(end, "")])
    {
        if acts_on(&code[start..at]) {
            statements.push((at, &text[start..at]));
        }
        start = (at + 1).min(end);
    }
    statements
}

/// Where the statement at `code[at]` ends: its first `;`, or the `}` of the block it is in,
/// unless the expression goes on past that block (`}.args(..)`, `}?`, `} else {`); never in
/// the next function (KT-2278).
fn statement_end(code: &str, at: usize) -> usize {
    let mut depth = 0usize;
    for (offset, c) in code[at..].char_indices() {
        match c {
            ';' => return at + offset,
            '{' => depth += 1,
            '}' if depth == 0 => {
                let after = code[at + offset + 1..].trim_start();
                let goes_on = after.starts_with(['.', '?'])
                    || after.strip_prefix("else").is_some_and(|rest| {
                        !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    });
                if !goes_on {
                    return at + offset;
                }
            }
            '}' => depth -= 1,
            _ => {}
        }
    }
    code.len()
}

/// The binding `statement` makes of `<name>.command()` (`let mut c = lane.command()`), if it
/// makes one (KT-2278). Read with its literals blanked: a `let` in a string is none.
fn command_binding(statement: &str, name: &str) -> Option<String> {
    let folded = statement
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" .", ".");
    let at = folded
        .rmatch_indices("let ")
        .map(|(at, _)| at)
        .find(|at| starts_identifier(&folded, *at))?;
    let (pattern, value) = folded[at + "let ".len()..].split_once('=')?;
    if !value.trim_start().starts_with(&format!("{name}.command()")) {
        return None;
    }
    let pattern = pattern.trim_start();
    let pattern = pattern.strip_prefix("mut ").unwrap_or(pattern);
    let command: String = pattern
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!command.is_empty()).then_some(command)
}

/// What re-points a git command at another repository or tree than its builder's.
const REPOINTS: [&str; 9] = [
    // `-C <dir>`, and `-C<dir>` attached (KT-2278).
    "\"-C",
    "\"--git-dir",
    "\"--work-tree",
    "\"GIT_DIR\"",
    "\"GIT_WORK_TREE\"",
    "\"GIT_COMMON_DIR\"",
    "\"GIT_INDEX_FILE\"",
    "core.worktree=",
    // Drops the builder's hardening environment.
    ".env_clear(",
];

/// Where the block that opens at `text[open]` ends, just past its `}`.
fn braced_end(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(open + at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The text inside the parentheses that open at `text[open]`, `None` when they never close.
fn parenthesised(text: &str, open: usize) -> Option<&str> {
    let mut depth = 0usize;
    for (at, c) in text[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&text[open + 1..open + at]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Lane-builder statements that run in, or name, another directory than the one the builder
/// pinned (KT-2100): `.current_dir(<other>)`, `-C`, `--git-dir`, `--work-tree`, `GIT_DIR`.
fn unpinned_git(text: &str) -> Vec<String> {
    let text = &blanked(text, false);
    // The structure is read with the literals blanked, what the statements say in `text`.
    let code = &blanked(text, true);
    let squeeze = |part: &str| -> String {
        part.chars()
            .filter(|c| !c.is_whitespace() && *c != '&' && *c != '?')
            .collect()
    };
    let mut found = Vec::new();
    let imported = imports_lane_git(code);
    let names = defined_names(code);
    for builder in LANE_BUILDERS {
        let name = builder.trim_end_matches('(');
        for (at, _) in code.match_indices(name) {
            let before = &code[..at];
            let qualified = before.ends_with("lane_git::")
                || name != "git"
                || imported && !before.ends_with("::") && !before.ends_with('.');
            if !qualified || !starts_identifier(code, at) || in_a_name(&names, at) {
                continue;
            }
            let Some(open) = call_open(code, at + name.len()) else {
                continue;
            };
            let Some(arguments) = parenthesised(code, open) else {
                continue;
            };
            let close = open + arguments.len() + 1;
            let pinned = &text[open + 1..close];
            // The statement the call is in, from the last `;`, `{` or `}` before it: a binding
            // rustfmt put on the line above is in it. The `else` of an `else if let` is not.
            let statement_start = before.rfind([';', '{', '}']).map_or(0, |start| start + 1);
            let head = before[statement_start..].trim_start();
            let head = head.strip_prefix("else ").map_or(head, str::trim_start);
            let if_let = head.starts_with("if let ");
            // After the call: `let … else { … }` puts the binding's uses after its block,
            // `if let … {` inside its own (KT-2278: the builders that return an `Option`).
            let after_call = code[close + 1..].trim_start();
            let block = code.len() - after_call.len();
            let semicolon = || statement_end(code, at);
            let (first_end, uses_from) = if after_call.starts_with("else") {
                match after_call
                    .find('{')
                    .and_then(|brace| braced_end(code, block + brace))
                {
                    Some(end) => (block, end),
                    None => (semicolon(), semicolon()),
                }
            } else if if_let && after_call.starts_with('{') {
                (block + 1, block + 1)
            } else {
                (semicolon(), semicolon())
            };
            let mut statements = vec![&text[at..first_end]];
            // `let mut command = git(wt)?;` then `command.current_dir(..)`: the binding's
            // later statements are the command's too.
            let binding = head
                .strip_prefix("let ")
                .or_else(|| head.strip_prefix("if let "))
                .and_then(|pattern| {
                    let pattern = pattern
                        .split_once('=')
                        .map_or(pattern, |(pattern, _)| pattern);
                    // `Some(mut c)`, `Option::Some(c)`, `Ok(c)`; `mut c: Command`.
                    let inner = match pattern.rfind('(') {
                        Some(open) => &pattern[open + 1..],
                        None => pattern.split(':').next().unwrap_or(pattern),
                    };
                    let inner = inner.trim_start();
                    let inner = inner.strip_prefix("mut ").unwrap_or(inner);
                    let inner = inner.strip_prefix("ref ").unwrap_or(inner);
                    let name: String = inner
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    (!name.is_empty()).then_some(name)
                });
            // `let mut c = lane.command();`: the command a tracked lane builds is tracked too.
            let mut tracked: Vec<(usize, String)> =
                binding.map(|name| (uses_from, name)).into_iter().collect();
            while let Some((from, name)) = tracked.pop() {
                for (end, statement) in later_uses(text, code, from, &name) {
                    let blanked = &code[end - statement.len()..end];
                    tracked.extend(command_binding(blanked, &name).map(|command| (end, command)));
                    statements.push(statement);
                }
            }
            let line = before.lines().count();
            for statement in statements {
                for repoint in REPOINTS {
                    if statement.contains(repoint) {
                        found.push(format!("{line}: {repoint} after the lane builder"));
                    }
                }
                for (dir_at, _) in statement.match_indices(".current_dir(") {
                    let dir = parenthesised(statement, dir_at + ".current_dir".len());
                    if dir.is_some_and(|dir| squeeze(dir) != squeeze(pinned)) {
                        found.push(format!(
                            "{line}: runs in {} after pinning {}",
                            dir.unwrap_or_default().trim(),
                            pinned.trim()
                        ));
                    }
                }
            }
        }
    }
    found
}

/// Spawns whose program is named at run time (`Command::new(GIT)`, `sync_cmd(program, ..)`):
/// git, for all the line says (KT-2100).
fn run_time_programs(text: &str) -> usize {
    // Read on the code alone (KT-2278): a literal keeps its opening quote, and a builder's
    // name is skipped only where a function of that name is defined.
    let code = blanked(text, true);
    let names = defined_names(&code);
    let mut offset = 0;
    let lines: Vec<(usize, &str)> = code
        .split_inclusive('\n')
        .map(|line| {
            offset += line.len();
            (offset - line.len(), line.trim_end_matches(['\n', '\r']))
        })
        .collect();
    let mut count = 0;
    for (index, (line_at, code)) in lines.iter().enumerate() {
        for start in STARTS {
            for (at, _) in code.match_indices(start) {
                if in_a_name(&names, line_at + at)
                    || !starts_identifier(code, at) && !code[..at].ends_with("::")
                {
                    continue;
                }
                let after = code[at + start.len()..].trim_start();
                let after = if after.is_empty() {
                    lines
                        .get(index + 1)
                        .map_or("", |(_, next)| next.trim_start())
                } else {
                    after
                };
                if !after.starts_with('"') {
                    count += 1;
                }
            }
        }
    }
    count
}

/// Shells started on a script (`bash -lc "git …"` hides git from every count), read with the
/// comments blanked (KT-2278): a start by any builder whose first argument names a shell, and
/// a shell's name whose next literal in the statement is a script flag (`"bash", "-lc"`
/// handed to another program, `program: "/bin/sh"` then `"-c"`), wrapped by rustfmt or not.
fn shell_scripts(text: &str) -> usize {
    let code = blanked(text, false);
    let structure = blanked(text, true);
    let names = defined_names(&structure);
    let mut started: Vec<std::ops::Range<usize>> = Vec::new();
    for start in STARTS {
        for (at, _) in structure.match_indices(start) {
            let open = at + start.len() - 1;
            if !starts_identifier(&structure, at) || in_a_name(&names, at) {
                continue;
            }
            let argument = first_argument(&code, &structure, open);
            if names_shell(argument) {
                started.push(open + 1..open + 1 + argument.len());
            }
        }
    }
    let quotes: Vec<usize> = structure.match_indices('"').map(|(at, _)| at).collect();
    let literals: Vec<std::ops::Range<usize>> = quotes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[open, close]| *open..close + 1)
        .collect();
    let flagged = literals
        .windows(2)
        .filter(|pair| {
            let (shell, flag) = (&pair[0], &pair[1]);
            let script_flag = matches!(
                code[flag.start + 1..flag.end - 1]
                    .to_ascii_lowercase()
                    .as_str(),
                "-c" | "-lc" | "/c" | "-command"
            );
            script_flag
                && names_shell(&code[shell.clone()])
                && !structure[shell.end..flag.start].contains([';', '{', '}'])
                && !started
                    .iter()
                    .any(|argument| argument.contains(&shell.start))
        })
        .count();
    started.len() + flagged
}

/// Per file: spawns of a program named at run time, and shells started on a script. Each is
/// a claim a reviewer checks (it is not git, or its git is pinned): a new one moves this list.
const RUN_TIME_PROGRAMS_ALLOWED: &[(&str, usize, usize)] = &[
    ("acp.rs", 1, 0),
    // KT-2278: new starts and wrapped shells, none git: agent CLIs and their install shells
    // (`sh -c`, `cmd /C`), the priority launcher, the docs sidecar, WSL's `bash -lc 'exec "$@"'`
    // on the claude CLI. The Exec step's program may be git, or start it: in a managed
    // worktree the worktrees are verified first and every git it starts carries the lane's
    // switches, its repository the one git finds.
    // login_status moved from readiness.rs. It probes the selected CLI's account. The other
    // is macOS's `security`, asked whether Gemini CLI's keychain item exists (KT-2680).
    ("agents/login.rs", 2, 0),
    ("agents/mod.rs", 3, 5),
    ("agents/runner.rs", 3, 3),
    ("api/git_ops.rs", 2, 0),
    // The plugin probe prepares the command and, for a confined launch,
    // the host's sandbox launcher (KT-2355). Neither runs a lane Git command.
    ("api/mcps.rs", 2, 0),
    ("api/orchestration.rs", 1, 0),
    ("core/background_priority.rs", 1, 0),
    // The owner's hook through `/bin/sh -c`, in the lane's sandbox, its git pinned to the
    // registration (`pinned_git_env`).
    ("core/commit_hooks.rs", 0, 1),
    ("core/dependency_updates.rs", 1, 0),
    ("core/docs_sidecar.rs", 2, 0),
    ("core/model_catalog/claude_discovery.rs", 1, 1),
    ("core/model_catalog/codex_discovery.rs", 1, 0),
    ("core/process_probe.rs", 1, 0),
    ("core/quick_exec.rs", 1, 0),
    // The owner's declared first build through the host's shell, in the lane: its git is NOT
    // pinned (found by round 12's shell count, left to KT-2282).
    ("core/task_worker_lane_warm.rs", 1, 2),
    ("core/task_worker_sandbox.rs", 3, 0),
    // Test helpers: the fixture writer's `/bin/sh -c` runs `cat` alone (KT-2360), and a test
    // runs again in a copy of its own binary, `current_exe()` (KT-2350).
    ("core/test_mode.rs", 1, 1),
    ("core/trust_sandbox.rs", 1, 0),
    ("core/usage.rs", 1, 0),
    ("core/versions.rs", 1, 0),
    ("workflows/api_call_executor.rs", 1, 0),
    ("workflows/exec_step.rs", 1, 0),
    ("workflows/workspace.rs", 0, 1),
];

#[test]
fn programs_named_at_run_time_and_shell_scripts_are_counted() {
    let mut surprises = Vec::new();
    let mut seen = Vec::new();
    for file in production_files() {
        if file == "core/cmd.rs" {
            continue; // defines the builders
        }
        let text = production(&source(&file));
        let (programs, shells) = (run_time_programs(&text), shell_scripts(&text));
        let allowed = RUN_TIME_PROGRAMS_ALLOWED
            .iter()
            .find(|(name, _, _)| *name == file)
            .map_or((0, 0), |(_, programs, shells)| (*programs, *shells));
        if (programs, shells) != (0, 0) || allowed != (0, 0) {
            seen.push(format!("    (\"{file}\", {programs}, {shells}),"));
        }
        if (programs, shells) != allowed {
            surprises.push(format!(
                "{file}: {programs} run-time program(s) and {shells} shell script(s), {allowed:?} listed"
            ));
        }
    }
    assert!(
        surprises.is_empty(),
        "{surprises:#?}\ncurrent counts:\n{}",
        seen.join("\n")
    );
}

/// Spawn lines carrying `lane-git-allow:`, per file: an explanation is a claim a reviewer
/// checks, so a new one moves this list (KT-2100).
const EXPLAINED_GIT_ALLOWED: &[(&str, usize)] = &[
    ("agents/read_only_repos.rs", 1),
    ("api/projects/resource_republish.rs", 1),
    ("api/workflows.rs", 1),
    ("core/commit_hooks.rs", 2),
    ("core/docs_write_filter.rs", 1),
    ("core/git_global_config.rs", 5),
    ("core/integration_seed.rs", 2),
    ("core/lane_git.rs", 8),
    ("core/lane_git_snapshot.rs", 3),
    ("core/repository_bundles.rs", 6),
    ("core/upstream_mirror.rs", 1),
    ("core/worktree.rs", 3),
    ("workflows/gate_checkpoint.rs", 1),
    ("workflows/shadow.rs", 1),
    ("workflows/workspace.rs", 2),
];

#[test]
fn explained_git_commands_are_counted_and_none_is_hidden_or_unpinned() {
    let mut surprises = Vec::new();
    let mut seen = Vec::new();
    for file in production_files() {
        if file == "core/cmd.rs" {
            continue; // defines the plain builders
        }
        let text = production(&source(&file));
        let explained = explained_git(&text);
        let allowed = EXPLAINED_GIT_ALLOWED
            .iter()
            .find(|(name, _)| *name == file)
            .map_or(0, |(_, allowed)| *allowed);
        if explained != 0 || allowed != 0 {
            seen.push(format!("    (\"{file}\", {explained}),"));
        }
        if explained != allowed {
            surprises.push(format!(
                "{file}: {explained} explained git command(s), {allowed} listed"
            ));
        }
        for finding in hidden_git(&text).into_iter().chain(unpinned_git(&text)) {
            surprises.push(format!("{file}: {finding}"));
        }
    }
    assert!(
        surprises.is_empty(),
        "{surprises:#?}\ncurrent explained counts:\n{}",
        seen.join("\n")
    );
}

/// KT-2278 review: the lexer blanks what it should, at the same offsets, and leaves the
/// code after each literal or comment in sight.
#[test]
fn the_lexer_blanks_literals_and_comments_and_nothing_else() {
    for (source, code) in [
        ("let a = '\"'; f(x);", "let a = ' '; f(x);"),
        ("let a = '\\''; f(x);", "let a = '  '; f(x);"),
        ("let a = '\\u{27}'; f(x);", "let a = '      '; f(x);"),
        ("let a = b'\"'; f(x);", "let a = b' '; f(x);"),
        (
            "fn g<'a>(s: &'a str) { 'outer: loop {} }",
            "fn g<'a>(s: &'a str) { 'outer: loop {} }",
        ),
        ("let s = r#\"a\"b\"#; f(x);", "let s = r#\"   \"#; f(x);"),
        ("let s = br\"\\\"; f(x);", "let s = br\" \"; f(x);"),
        ("let s = cr\"C:\\\"; f(x);", "let s = cr\"   \"; f(x);"),
        ("let s = \"a\\\"b\"; f(x);", "let s = \"    \"; f(x);"),
        (
            "/* a /* b */ c */ f(x); // d",
            "                  f(x);     ",
        ),
        ("let r#type = 1; f(x);", "let r#type = 1; f(x);"),
        // KT-2278 round 6: a raw identifier before a string is no raw string's prefix.
        ("s!(r#r\"\\\"\"); f(x);", "s!(r#r\"  \"); f(x);"),
        ("s!(r#br\"\\\"\"); f(x);", "s!(r#br\"  \"); f(x);"),
        ("let a = '\\x22'; f(x);", "let a = '    '; f(x);"),
        ("let a = '\\x27'; f(x);", "let a = '    '; f(x);"),
        ("let a = b'\\x27'; f(x);", "let a = b'    '; f(x);"),
        ("let a = 'é'; f(x);", "let a = '  '; f(x);"),
        ("let a = '—'; f(x);", "let a = '   '; f(x);"),
        ("/* /*/ */ */ f(x);", "             f(x);"),
    ] {
        assert_eq!(blanked(source, true), code, "{source}");
        assert_eq!(blanked(source, true).len(), source.len());
    }
    // Comments only: the literals are kept, and a comment marker in one opens nothing.
    assert_eq!(blanked("f(\"-C\"); // -C", false), "f(\"-C\");      ");
    let markers = "f(\"/*\"); f(\"//\"); git_cmd();";
    assert_eq!(blanked(markers, false), markers);
    // A comment's accents are blanked byte for byte.
    assert_eq!(blanked("// é\nf(x);", false), "     \nf(x);");
}

#[test]
fn the_guard_sees_split_renamed_valued_and_unpinned_commands() {
    let split = "fn a() {\n    let c = crate::core::cmd::git_cmd(\n    );\n    Command::new(\n        \"git\",\n    );\n}\n";
    assert_eq!(hidden_git(split).len(), 2, "{:?}", hidden_git(split));
    // KT-2278 round 9, a regression pin: a call rustfmt wraps is seen split.
    let wrapped = "fn a() {\n    let c = sync_cmd(\n        \"git\",\n        r,\n    );\n}\n";
    assert_eq!(hidden_git(wrapped).len(), 1, "{:?}", hidden_git(wrapped));
    let renamed = "use crate::core::cmd::git_cmd as g;\nfn a() { g(); }\n";
    assert_eq!(hidden_git(renamed).len(), 1);
    let valued = "fn a() { let f = crate::core::cmd::git_cmd; f(); }\n";
    assert_eq!(hidden_git(valued).len(), 1);
    let imported = "use crate::{\n    core::cmd::git_cmd,\n};\nfn a() { git_cmd(); }\n";
    assert!(
        hidden_git(imported).is_empty(),
        "{:?}",
        hidden_git(imported)
    );
    let fine = "fn git_cmd() {}\nfn a() { let c = git_cmd(); }\n";
    assert!(hidden_git(fine).is_empty(), "{:?}", hidden_git(fine));
    let elsewhere =
        "fn a() { crate::core::lane_git::git(wt)?.current_dir(&other).args([\"status\"]); }\n";
    assert_eq!(unpinned_git(elsewhere).len(), 1);
    let flag = "fn a() { git_or_refuse(wt).args([\"-C\", \"x\", \"status\"]); }\n";
    assert_eq!(unpinned_git(flag).len(), 1);
    let drivers = "fn a() { git_output_without_drivers(wt, &[\"-C\", \"x\"], &[]); }\n";
    assert_eq!(unpinned_git(drivers).len(), 1);
    // KT-2278 review: a generic call, nested generics included, and `cmd`'s entry point.
    for call in [
        "git_output_without_drivers::<&str>(wt, &[\"-C\", x], &[])",
        "crate::core::lane_git::git_output_without_drivers::<Vec<u8>>(wt, &[\"-C\", x], &[])",
        "crate::core::cmd::lane_output_without_drivers(&lane, &[\"-C\", x], &[])",
    ] {
        let text = format!("fn a() {{ {call}; }}\n");
        assert_eq!(unpinned_git(&text).len(), 1, "{text}");
    }
    // KT-2278 round 3: a builder renamed, its module renamed or glob-imported, a builder
    // taken as a value, and the `Option` bindings `let … else` and `if let`.
    for hidden in [
        "use crate::core::lane_git::git_output_without_drivers as run;\nfn a() { run(wt, &[\"-C\", x], &[]); }\n",
        "use crate::core::lane_git::{\n    git_without_drivers as g,\n};\nfn a() { g(wt); }\n",
        "use crate::core::lane_git as lg;\nfn a() { lg::git(wt)?.args([\"-C\", x]); }\n",
        "use crate::core::lane_git::*;\nfn a() { git(wt)?.args([\"-C\", x]); }\n",
        "fn a() { let f = crate::core::lane_git::git_output_without_drivers::<&str>; f(wt, &[\"-C\", x], &[]); }\n",
    ] {
        assert_eq!(hidden_git(hidden).len(), 1, "{hidden}\n{:?}", hidden_git(hidden));
    }
    let lane_imports = "use crate::core::{\n    lane_git::{git_output_without_drivers, LaneGit},\n};\nfn a() { git_output_without_drivers(wt, &[\"status\"], &[]); }\n";
    assert!(
        hidden_git(lane_imports).is_empty(),
        "{:?}",
        hidden_git(lane_imports)
    );
    let let_else = "fn a() -> Option<()> {\n    let Some(mut cmd) = git_without_drivers(wt) else {\n        return None;\n    };\n    cmd.args([\"-C\", other, \"status\"]);\n    None\n}\n";
    assert_eq!(unpinned_git(let_else).len(), 1, "{let_else}");
    let if_let = "fn a() {\n    if let Some(mut cmd) = git_without_drivers(wt) {\n        cmd.arg(\"x\");\n        cmd.current_dir(&other);\n    }\n}\n";
    assert_eq!(unpinned_git(if_let).len(), 1, "{if_let}");
    let pinned_else = "fn a() -> Option<()> {\n    let Some(mut cmd) = git_without_drivers(wt) else {\n        return None;\n    };\n    cmd.args([\"status\"]).current_dir(wt);\n    None\n}\n";
    assert!(
        unpinned_git(pinned_else).is_empty(),
        "{:?}",
        unpinned_git(pinned_else)
    );
    // KT-2278 round 4: `cmd`'s builders and modules, `{self as …}` and `{*}`, a qualified
    // generic builder taken as a value.
    for hidden in [
        "use crate::core::cmd::lane_output_without_drivers as run;\nfn a(lane: &LaneGit) { run(lane, &[\"-C\", x], &[]); }\n",
        "use crate::core::cmd as c;\nfn a(lane: &LaneGit) { c::lane_without_drivers(lane); }\n",
        "use crate::core::lane_git::{self as lg, LaneGit};\nfn a() { lg::git(wt)?.args([\"-C\", x]); }\n",
        "use crate::core::lane_git::{git_or_refuse, *};\nfn a() { git(wt)?.args([\"-C\", x]); }\n",
        "fn a() { let f = crate::core::lane_git::git; f(wt)?.args([\"-C\", x]); }\n",
    ] {
        assert_eq!(hidden_git(hidden).len(), 1, "{hidden}\n{:?}", hidden_git(hidden));
    }
    // Comments, literals, a `pub(crate) use` and a turbofish rustfmt wraps hide nothing.
    for fine in [
        "// Do not misuse git as a plain command; we use lane_git as the wrapper.\nuse crate::core::lane_git::git_or_refuse;\nfn a() { git_or_refuse(wt).args([\"status\"]); }\n",
        "pub(crate) use crate::core::lane_git::git_or_refuse;\n",
        "fn a() {\n    tracing::debug!(\"git_without_drivers returned None\");\n    let x = 1; // delegates to git_or_refuse\n    let y = '{'; /* git_output_without_drivers */\n}\n",
        "fn a() {\n    crate::core::lane_git::git_output_without_drivers::<\n        &str,\n    >(wt, &[\"status\"], &[]);\n}\n",
    ] {
        assert!(hidden_git(fine).is_empty(), "{fine}\n{:?}", hidden_git(fine));
        assert!(unpinned_git(fine).is_empty(), "{fine}\n{:?}", unpinned_git(fine));
    }
    // A binding rustfmt wraps, an `else if let`, a comment before `else`, a qualified
    // pattern, a brace in a literal of the `else` block, a use inside another statement.
    for unpinned in [
        "fn a() -> Option<()> {\n    let Some(mut cmd) =\n        crate::core::lane_git::git_without_drivers(work_dir)\n    else {\n        return None;\n    };\n    cmd.args([\"-C\", other, \"status\"]);\n    None\n}\n",
        "fn a() {\n    if cond {\n    } else if let Some(mut cmd) = git_without_drivers(wt) {\n        let x = 1;\n        cmd.current_dir(&other);\n    }\n}\n",
        "fn a() -> Option<()> {\n    let Some(mut cmd) = git_without_drivers(wt) // refused\n    else {\n        return None;\n    };\n    cmd.args([\"-C\", other]);\n    None\n}\n",
        "fn a() -> Option<()> {\n    let Option::Some(mut cmd) = git_without_drivers(wt) else {\n        return None;\n    };\n    cmd.args([\"-C\", other]);\n    None\n}\n",
        "fn a() -> Option<()> {\n    let Some(mut cmd) = git_without_drivers(wt) else {\n        tracing::warn!(\"unmatched {\");\n        return None;\n    };\n    cmd.args([\"-C\", other]);\n    None\n}\n",
        "fn a() {\n    if let Some(mut cmd) = git_without_drivers(wt) {\n        let out = cmd.args([\"-C\", o]).output();\n    }\n}\n",
    ] {
        assert_eq!(unpinned_git(unpinned).len(), 1, "{unpinned}\n{:?}", unpinned_git(unpinned));
    }
    // What the `else` block of a `let … else` runs is not the binding's.
    let fallback = "fn a() -> Option<()> {\n    let Some(mut cmd) = git_without_drivers(wt) else {\n        let mut other_cmd = std::process::Command::new(\"ls\");\n        other_cmd.current_dir(other).args([\"-C\"]);\n        return None;\n    };\n    cmd.args([\"status\"]);\n    None\n}\n";
    assert!(
        unpinned_git(fallback).is_empty(),
        "{:?}",
        unpinned_git(fallback)
    );
    let generic_definition = "pub fn git_output_without_drivers<S>(wt: &Path, args: &[S]) {}\n";
    assert!(unpinned_git(generic_definition).is_empty());
    let same = "fn a() { git_or_refuse(repo_path).args([\"x\"]).current_dir(repo_path); }\n";
    assert!(unpinned_git(same).is_empty());
    let explained = "fn a() {\n    // lane-git-allow: the owner's checkout\n    let c = git_cmd();\n    let d = git_cmd();\n}\n";
    assert_eq!(explained_git(explained), 1);
    // KT-2100 review: the forms the first guard missed.
    let two_statements = "fn a() {\n    let mut command = crate::core::lane_git::git(wt)?;\n    command.current_dir(&other).args([\"status\"]);\n}\n";
    assert_eq!(unpinned_git(two_statements).len(), 1, "{two_statements}");
    let env =
        "fn a() {\n    let mut c = git_or_refuse(wt);\n    c\n        .env(\"GIT_DIR\", x);\n}\n";
    assert_eq!(unpinned_git(env).len(), 1);
    let unqualified = "use crate::core::lane_git::{git, git_or_refuse};\nfn a() { git(wt)?.args([\"-C\", \"x\"]); }\n";
    assert_eq!(unpinned_git(unqualified).len(), 1);
    let not_imported = "fn a() { self.git(wt).args([\"-C\", \"x\"]); }\n";
    assert!(unpinned_git(not_imported).is_empty());
    for repoint in [
        ".env_clear()",
        ".env_remove(\"GIT_COMMON_DIR\")",
        ".env(\"GIT_INDEX_FILE\", i)",
        ".args([\"-c\", \"core.worktree=/x\"])",
    ] {
        let text = format!("fn a() {{ git_or_refuse(wt){repoint}.args([\"status\"]); }}\n");
        assert_eq!(unpinned_git(&text).len(), 1, "{text}");
    }
    let async_lane = "fn a() { crate::core::lane_git::async_git(wt)?.current_dir(&o); }\n";
    assert_eq!(unpinned_git(async_lane).len(), 1);
    let spaced = "use crate::core::cmd::git_cmd  as g;\nfn a() { g(); }\n";
    assert_eq!(hidden_git(spaced).len(), 1, "{:?}", hidden_git(spaced));
    let over_lines = "use crate::core::cmd::{\n    git_cmd\n    as g,\n};\nfn a() { g(); }\n";
    assert_eq!(
        hidden_git(over_lines).len(),
        1,
        "{:?}",
        hidden_git(over_lines)
    );
    let new_valued = "fn a() { let f = std::process::Command::new; f(\"git\"); }\n";
    assert_eq!(hidden_git(new_valued).len(), 1);
    let owned = "fn a() {\n    std::process::Command::new(\"git\".to_string());\n}\n";
    assert_eq!(plain_git(owned).len(), 1);
    let named = "const GIT: &str = \"git\";\nfn a() {\n    Command::new(GIT);\n    sync_cmd(program, route);\n    sync_cmd(\"ls\", route);\n}\n";
    assert_eq!(run_time_programs(named), 2);
    let shell = "fn a() { c.args([\"-e\", \"bash\", \"-lc\", &script]); }\n";
    assert_eq!(shell_scripts(shell), 1);
}

#[test]
fn files_that_only_run_git_on_a_worktree_never_use_a_plain_git_command() {
    for file in [
        "core/lane_git.rs",
        "core/lane_git_snapshot.rs",
        "core/commit_hooks.rs",
        "core/docs_citations/merge.rs",
        "core/docs_citations/diff_map.rs",
        "core/project_profile.rs",
        "api/worker_time_limit.rs",
        "api/agent_workspace_tools.rs",
    ] {
        let text = source(file);
        let offenders = plain_git(&production(&text));
        assert!(
            offenders.is_empty(),
            "{file} runs a plain git command on what may be a worker's worktree; build it with \
             crate::core::lane_git::git (or say why with `lane-git-allow:`): {offenders:#?}"
        );
    }
}

#[test]
fn the_functions_that_run_git_on_a_worktree_never_use_a_plain_git_command() {
    let lists: [(&str, &[&str]); 7] = [
        (
            "core/docs_write_filter.rs",
            &[
                "document_paths",
                "scan_sensitive_files",
                "forget_published",
                "project_prefix",
            ],
        ),
        // A citation's roots may hold the discussion's own worktree.
        (
            "core/anti_halluc.rs",
            &["is_git_tracked", "is_git_ignored", "agent_git_succeeds"],
        ),
        // KT-2115 — the delivery facts are read in the worker's worktree.
        ("api/orchestration.rs", &["delivery_git_facts_from_repo"]),
        // KT-1727 — a lane's HEAD, cleanliness and untracked files before a seed clone.
        (
            "core/integration_seed.rs",
            &["head_of", "clean_tracked_files", "untracked_files"],
        ),
        ("workflows/delegate_subtasks_step.rs", &["git_diff"]),
        (
            "core/worktree.rs",
            &[
                "build_candidate_with_hooks",
                "settle_branch_docs",
                "abort_merge",
                "merge_subject",
                "git_head",
                "verify_worktree_head",
                "worktree_dirty_files",
                "git_in_scratch_index",
                "git_in_scratch_index_fed",
                "submodule_index_lines",
                "checked_out_commit",
                "uncommitted_content_over",
                "write_capped_git_patch",
                "judged_dirty_files",
                "judged_head",
                "review_worktree_holds_something",
                "write_uncommitted_patches",
                "committed_file_changes",
                "file_at_revision",
                "committer_identity",
                // Called with a worker's worktree (`resolve_commit(child, "HEAD")`),
                // and with a submodule of it by the re-provisioning.
                "resolve_commit",
                "is_ancestor",
                "has_own_commit_since",
                "task_submodule_head",
                // KT-2084 — a discussion delete runs git in the worktree, its
                // submodules and the repository an agent may have configured.
                "find_branch_for_worktree",
                "remove_discussion_worktree",
                "remove_deleted_discussion_worktree",
                "remove_clean_discussion_worktree",
                "populated_submodules",
                "collect_submodules",
                "module_git_dirs",
                "commit_off_remotes",
                "commit_on_detached_head",
                "worktree_files",
                "unsaved_work_with",
                "work_found",
                "submodule_commits_off_remotes",
                "forced_removal_loss",
                "is_managed_discussion_worktree",
                "commit_only_on_branch",
                "remove_cancelled_task_worktree",
                "release_terminal_task_worktree_capped",
                "tips_held_by_source",
                "forced_removal_check",
                // KT-2084 — a run's and an ownerless worktree's judgement and removal.
                "run_checkout_work",
                "remove_judged_run_checkout",
                "remove_judged_checkout",
                "module_worktrees",
                "remove_ownerless_worktree",
                "kept_by_git",
                // KT-2084 — every task-checkout release, judged once.
                "release_task_checkout",
            ],
        ),
        (
            "api/git_ops.rs",
            &[
                "stage_explicit_paths",
                "git_in",
                "run_commit_command",
                "commit_explicit_paths",
                "merge_in_progress",
                "git_path_list",
                "paths_changed_by_merged_side",
                "run_git_merge_commit_for_worker",
                "authenticated_push_command",
                "run_git_push",
            ],
        ),
    ];
    let texts: Vec<String> = lists
        .iter()
        .map(|(file, _)| production(&source(file)))
        .collect();
    // KT-2115 — a helper of any guarded file reaches git the same way, called by name or path.
    let mut helpers: Vec<&str> = texts
        .iter()
        .flat_map(|text| plain_git_helpers(text))
        .collect();
    helpers.sort_unstable();
    helpers.dedup();
    for ((file, functions), text) in lists.iter().zip(&texts) {
        for name in *functions {
            let offenders = plain_git(function(text, name));
            assert!(
                offenders.is_empty(),
                "{file}: `{name}` runs git on a worker's worktree with a plain git command; use \
                 crate::core::lane_git::git: {offenders:#?}"
            );
            let reached = called(function(text, name), &helpers);
            assert!(
                reached.is_empty(),
                "{file}: `{name}` runs git on a worker's worktree through a plain git command \
                 of {reached:?}; use crate::core::lane_git::git"
            );
        }
    }
}

/// Every production `.rs` file under `src`, by path relative to it.
fn production_files() -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "tests" && name != "uptests" {
                    walk(&path, root, found);
                }
            } else if name.ends_with(".rs")
                && !name.ends_with("_test.rs")
                && !name.ends_with("_tests.rs")
                && !name.ends_with("_up.rs")
                && name != "tests.rs"
            {
                let relative = path.strip_prefix(root).unwrap_or(&path);
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let root = Path::new(crate::BACKEND_DIR).join("src");
    let mut found = Vec::new();
    walk(&root, &root, &mut found);
    found.sort();
    found
}

/// Files with plain git commands that do not run on a worker's worktree, and how
/// many each may keep. This ratchet counts DIRECT spawns only: a plain helper that
/// is handed a worktree path (`resolve_commit(child, "HEAD")` was one) is not seen
/// here, so a helper that can be called with a worker's path belongs in the
/// function list of `the_functions_that_run_git_on_a_worktree_...` above. A file that is not listed keeps none; a listed file may
/// not gain one. Each entry claims that its commands run in the REGISTERED
/// project checkout, the owner's own checkout, a repository Kronn creates or a
/// throw-away one, never in a directory a worker writes. A command that does run
/// in a worker's worktree goes through `lane_git`, or says why with
/// `lane-git-allow:` on its line.
const PLAIN_GIT_ALLOWED: &[(&str, usize)] = &[
    ("agents/read_only_repos.rs", 3),
    ("agents/runner.rs", 4),
    ("api/ai_docs.rs", 1),
    ("api/projects/bootstrap.rs", 1),
    ("api/projects/clone.rs", 3),
    ("api/projects/crud.rs", 2),
    ("api/projects/git.rs", 2),
    ("api/projects/template_merge.rs", 1),
    ("core/audit_baseline.rs", 1),
    ("core/audit_run_state.rs", 1),
    ("core/briefing_docs.rs", 1),
    ("core/commit_facts.rs", 1),
    ("core/docs_migration.rs", 3),
    ("core/kronn_state.rs", 1),
    ("core/native_files.rs", 1),
    ("core/repo_facts.rs", 1),
    ("core/repository_resources.rs", 4),
    ("core/repository_skills.rs", 1),
    ("core/scanner.rs", 2),
    ("core/task_worker_lane_seeds.rs", 1),
    ("core/upstream_mirror.rs", 5),
    ("core/worktree.rs", 21),
    ("workflows/batch_step.rs", 1),
    ("workflows/shadow.rs", 1),
    ("workflows/workspace.rs", 2),
];

#[test]
fn every_production_git_command_is_the_lane_builder_or_explained() {
    let mut surprises = Vec::new();
    let mut seen = Vec::new();
    for file in production_files() {
        if file == "core/cmd.rs" {
            continue; // defines the plain builders
        }
        let text = source(&file);
        let count = plain_git(&production(&text)).len();
        let allowed = PLAIN_GIT_ALLOWED
            .iter()
            .find(|(name, _)| *name == file)
            .map_or(0, |(_, allowed)| *allowed);
        if count == 0 && allowed == 0 {
            continue;
        }
        seen.push(format!("    (\"{file}\", {count}),"));
        // A ratchet: a command that left (moved to the lane builder) lowers the
        // allowance, so a later plain one cannot hide in the slack.
        if count != allowed {
            surprises.push(format!(
                "{file}: {count} plain git command(s), {allowed} allowed"
            ));
        }
    }
    assert!(
        surprises.is_empty(),
        "a plain git command was added where none was expected. If it runs in a worker's \
         worktree, build it with crate::core::lane_git::git; if it runs in the registered or \
         the owner's checkout, say so with `// lane-git-allow: <why>` on its line.\n\
         {surprises:#?}\ncurrent counts:\n{}",
        seen.join("\n")
    );
}

#[test]
fn the_guard_sees_a_plain_command_and_an_explained_one() {
    let sample = "fn a() {\n    let c = git_cmd();\n}\nfn b() {\n    // lane-git-allow: the owner's checkout\n    let c = git_cmd();\n}\n";
    assert_eq!(plain_git(function(sample, "a")).len(), 1);
    assert!(plain_git(function(sample, "b")).is_empty());
}

/// KT-2278 review: functions are found on the code alone. A brace or a signature in a
/// literal or a comment is none; any visibility, `async` or generic is a definition.
#[test]
fn the_function_finder_reads_the_code_alone() {
    let literal = "fn lane() {\n    let s = \"\n}\n\";\n    let c = git_cmd();\n}\n";
    assert_eq!(plain_git(function(literal, "lane")).len(), 1);
    assert_eq!(plain_git_helpers(literal), ["lane"]);
    let commented = "/*\nfn lane() {}\n*/\nfn lane() {\n    let c = git_cmd();\n}\n";
    assert_eq!(plain_git(function(commented, "lane")).len(), 1);
    let ghost = "/*\nfn ghost() {\n    let c = git_cmd();\n}\n*/\n";
    assert!(plain_git_helpers(ghost).is_empty());
    let generic =
        "impl X {\n    pub(crate) async fn lane<T>(t: T) {\n        let c = git_cmd();\n    }\n}\n";
    assert_eq!(plain_git(function(generic, "lane")).len(), 1);
    // A second definition in either form is one `function` refuses to choose between.
    let twice = format!("fn lane() {{}}\n{generic}");
    let found = definitions(&blanked(&twice, true), |name| name == "lane");
    assert_eq!(found.len(), 2);
}

/// KT-2278 review: a definition is the `fn` token wherever the line starts, and its
/// signature ends at its body, not at a const argument `{ .. }`.
#[test]
fn the_function_finder_sees_every_definition_and_its_whole_signature() {
    let spawn = "{\n    let c = git_cmd();\n}\n";
    for signature in [
        "#[inline] pub fn sneaky() -> Command ",
        "impl X { fn sneaky() -> Command ",
        "pub /* c */ fn sneaky() ",
        "extern \"C\" fn sneaky() ",
        "fn sneaky () ",
        "fn sneaky\n() ",
        "fn r#sneaky() ",
        "fn sneaky() -> Foo<{ 1 + 1 }> ",
        "fn sneaky() -> Tr<fn() -> u8, { 1 }> ",
        "fn sneaky<T>()\nwhere\n    T: Trait<{ 0 }>,\n",
        // KT-2278 round 8: a macro in type position is no body.
        "fn sneaky() -> ty! { () } ",
    ] {
        let text = format!("{signature}{spawn}");
        assert_eq!(plain_git(function(&text, "sneaky")).len(), 1, "{text}");
        assert_eq!(plain_git_helpers(&text), ["sneaky"], "{text}");
    }
    // One-line functions: a spawn after `fn x() {` is a call, whatever starts the line.
    // Regression pins: they pass at b23d07f9e too, against a line-start `fn ` skip.
    for one_line in [
        "impl X { fn sneaky() -> Command { git_cmd() } }\n",
        "pub fn sneaky() { git_cmd(); }\n",
        "fn sneaky() { git_cmd(); }\n",
    ] {
        assert_eq!(plain_git(one_line).len(), 1, "{one_line}");
        assert_eq!(plain_git_helpers(one_line), ["sneaky"], "{one_line}");
    }
    let pointer = "fn a(f: fn(u8) -> u8) {}\ntype F = fn (u8);\n";
    let names: Vec<_> = definitions(pointer, |_| true)
        .into_iter()
        .map(|(_, name)| &pointer[name])
        .collect();
    assert_eq!(names, ["a"]);
}

/// KT-2278 review: only a module a production build leaves out is cut, `not(test)` kept.
#[test]
fn production_cuts_the_test_only_modules_alone() {
    let module =
        |cfg: &str| format!("{cfg}\nmod m {{\n    fn a() {{\n        git_cmd();\n    }}\n}}\n");
    for cut in [
        "#[cfg(test)]",
        "#[cfg(all(test, unix))] // links",
        "#[cfg(any(test, feature = \"test-support\"))]",
        "#[cfg(all(any(test, feature = \"test-support\"), unix))]",
        "#[cfg(any(all(test, feature = \"full-tests\"), feature = \"test-support\"))]",
        // KT-2278 round 8: parentheses in a literal are none.
        "#[cfg(all(test, feature = \"((\"))]",
    ] {
        assert!(plain_git(&production(&module(cut))).is_empty(), "{cut}");
    }
    for kept in [
        "#[cfg(not(test))]",
        "#[cfg(any(unix, test))]",
        "#[cfg(not(any(test, feature = \"test-support\")))]",
        "#[cfg(any(all(test, feature = \")))\"), not(test)))]",
    ] {
        assert_eq!(plain_git(&production(&module(kept))).len(), 1, "{kept}");
    }
}

/// KT-2278 round 8: a test module ends at its own closing brace, or at the `;` of `mod x;`,
/// whatever follows on that line; any visibility is a module.
#[test]
fn production_cuts_a_test_module_to_its_own_end() {
    let after = "fn b() {\n    git_cmd();\n}\n";
    for kept in [
        format!("#[cfg(test)]\nmod m {{\n    fn a() {{}}\n}} // mod m\n{after}"),
        "#[cfg(test)]\nmod t {} pub fn sneaky() { git_cmd(); }\n".to_string(),
        format!("#[cfg(test)]\nmod t;\n{after}"),
        format!("#[cfg(test)]\n#[path = \"t.rs\"]\nmod t;\n{after}"),
    ] {
        assert_eq!(plain_git(&production(&kept)).len(), 1, "{kept}");
    }
    for cut in [
        "#[cfg(test)]\npub(crate) mod m {\n    fn a() { git_cmd(); }\n}\n",
        "    #[cfg(test)]\n    mod m {\n        fn a() { git_cmd(); }\n    }\n",
    ] {
        assert!(plain_git(&production(cut)).is_empty(), "{cut}");
    }
}

/// KT-2278 round 8: a `fn` among a macro call's tokens defines nothing, so the builder's
/// name after it is still a spawn, a value or a lane command; a comment says nothing.
#[test]
fn a_fn_token_in_a_macro_call_hides_no_spawn() {
    let call = "fn a() {\n    run!(fn git_cmd());\n}\n";
    assert_eq!(plain_git(call).len(), 1);
    assert_eq!(plain_git_helpers(call), ["a"]);
    let value = "fn a() {\n    m!(fn git_cmd);\n}\n";
    assert_eq!(hidden_git(value).len(), 1, "{:?}", hidden_git(value));
    let lane_value = "fn a() {\n    m!(fn git_or_refuse);\n}\n";
    assert_eq!(
        hidden_git(lane_value).len(),
        1,
        "{:?}",
        hidden_git(lane_value)
    );
    let unpinned = "fn a() {\n    m!(fn git_or_refuse(wt).args([\"-C\", \"x\"]));\n}\n";
    assert_eq!(unpinned_git(unpinned).len(), 1);
    let program = "const P: &str = \"git\";\nfn a() {\n    Command::new(P); // a fn here\n}\n";
    assert_eq!(run_time_programs(program), 1);
    let nested = "fn a() {\n    Command::new(P); fn g() {}\n}\n";
    assert_eq!(run_time_programs(nested), 1);
    let defined = "pub fn sync_cmd(program: &str) {}\n";
    assert_eq!(run_time_programs(defined), 0);
}

/// The functions of `text` that start a plain git command, explained or not. Read on the
/// code alone, as [`function`] reads it.
fn plain_git_helpers(text: &str) -> Vec<&str> {
    let code = blanked(text, true);
    let mut names: Vec<&str> = definitions(&code, |_| true)
        .into_iter()
        .filter(|(start, _)| {
            let body = &text[*start..item_end(&code, *start)];
            !plain_git(body).is_empty() || explained_git(body) > 0
        })
        .map(|(_, name)| &text[name])
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The `helpers` that the code of `body` (comments and literals blanked) calls, or takes as
/// a value (followed by `,` `;` `)` `]` `}`, ` as` or a turbofish), a raw `r#` before the name
/// or not (KT-2278). A method of that name (`.helper(`) is none, nor a macro (`helper!`).
fn called<'a>(body: &str, helpers: &[&'a str]) -> Vec<&'a str> {
    let code = blanked(body, true);
    let names = defined_names(&code);
    helpers
        .iter()
        .copied()
        .filter(|name| {
            code.match_indices(name).any(|(at, _)| {
                let before = &code[..at];
                let before = before.strip_suffix("r#").unwrap_or(before);
                let end = at + name.len();
                let after = code[end..].trim_start();
                let cast = after.len() < code.len() - end
                    && after
                        .strip_prefix("as")
                        .is_some_and(|rest| !rest.starts_with(word));
                let used = call_open(&code, end).is_some()
                    || after.starts_with([',', ';', ')', ']', '}'])
                    || after.starts_with("::<")
                    || cast;
                starts_identifier(&code, at)
                    && !before.ends_with('.')
                    && !in_a_name(&names, at)
                    && used
            })
        })
        .collect()
}

#[test]
fn the_guard_sees_a_call_to_a_plain_git_helper() {
    // Helpers in another file: crate-visible, generic, and an indented method.
    let other = "pub(crate) fn owner() {\n    // lane-git-allow: the owner's checkout\n    let c = git_cmd();\n}\npub fn generic<T>(t: T) {\n    let c = git_cmd();\n}\nimpl X {\n    async fn method(&self) {\n        let c = git_cmd();\n    }\n    fn clean(&self) {}\n}\n";
    let helpers = plain_git_helpers(other);
    assert_eq!(helpers, ["generic", "method", "owner"]);
    let lane = "fn lane() {\n    // owner() runs plain git\n    let a = self.owner();\n    let b = worktree::owner();\n    let c = generic(1);\n}\n";
    assert_eq!(
        called(function(lane, "lane"), &helpers),
        ["generic", "owner"]
    );
    let method_only = "fn lane() {\n    // owner() runs plain git\n    let a = self.owner();\n}\n";
    assert!(called(function(method_only, "lane"), &helpers).is_empty());
    // KT-2278 round 8: a helper taken as a value reaches git when called later.
    let valued = "fn lane() {\n    let f: fn() = owner;\n    let b = xs.map(generic);\n}\n";
    assert_eq!(
        called(function(valued, "lane"), &helpers),
        ["generic", "owner"]
    );
    // A raw identifier is the same name, defined or called either way.
    let raw = "fn r#owner() {\n    let c = git_cmd();\n}\n";
    let raw_helpers = plain_git_helpers(raw);
    assert_eq!(raw_helpers, ["owner"]);
    let lane = "fn lane() {\n    owner();\n    r#owner();\n}\n";
    assert_eq!(called(function(lane, "lane"), &raw_helpers), ["owner"]);
    let method = "fn lane() {\n    self.r#owner();\n}\n";
    assert!(called(function(method, "lane"), &raw_helpers).is_empty());
    // KT-2278 round 9: a value in a list, a block's tail, a cast and a turbofish.
    for valued in [
        "let fs = [owner];",
        "let fs = vec![a, owner];",
        "let f = if c { owner } else { other };",
        "let f = owner as fn();",
        "let f = owner::<u8>;",
    ] {
        let text = format!("fn lane() {{\n    {valued}\n}}\n");
        assert_eq!(
            called(function(&text, "lane"), &helpers),
            ["owner"],
            "{text}"
        );
    }
    let named = "fn lane() {\n    owner::inner();\n    owner!(x);\n    let ownership = 1;\n    let owneras = 2;\n}\n";
    assert!(called(function(named, "lane"), &helpers).is_empty());
}

#[test]
fn the_guard_sees_the_agent_git_helpers() {
    for call in [
        "crate::core::cmd::agent_git_output(wt, &[\"status\"], &[])",
        "crate::core::cmd::agent_touched_git_cmd(wt)",
    ] {
        let sample = format!("fn lane(wt: &Path) {{\n    let out = {call};\n}}\n");
        assert_eq!(plain_git(function(&sample, "lane")).len(), 1, "{sample}");
        assert_eq!(plain_git_helpers(&sample), ["lane"], "{sample}");
    }
    let renamed = "use crate::core::cmd::agent_git_output as run;\nfn a() { run(); }\n";
    assert_eq!(hidden_git(renamed).len(), 1, "{:?}", hidden_git(renamed));
    let valued = "fn a() { let f = crate::core::cmd::agent_touched_git_cmd; }\n";
    assert_eq!(hidden_git(valued).len(), 1, "{:?}", hidden_git(valued));
}

/// KT-2278 review: a lane command handed on to a helper that takes a command
/// (`bounded_git_output(c, wt, &["-C", other], ..)`) is out of `unpinned_git`'s sight, so
/// both such helpers stay private to `cmd`; its lane entry points take a `LaneGit`.
#[test]
fn the_git_helpers_that_take_a_command_stay_private_to_cmd() {
    let code = blanked(&production(&source("core/cmd.rs")), true);
    for name in ["drivers_off", "bounded_git_output"] {
        let declared = definitions(&code, |declared| declared == name);
        let [(at, _)] = declared[..] else {
            panic!("{name}: {} definitions, one expected", declared.len());
        };
        let qualified = qualifiers(&code, at);
        assert!(
            !qualified
                .split_whitespace()
                .any(|word| word.starts_with("pub")),
            "`{name}` is visible outside cmd: {qualified}"
        );
    }
}

/// The parameters and the return type of the function whose name is at `code[name]`.
fn signature(code: &str, name: std::ops::Range<usize>) -> Option<(&str, &str)> {
    let mut angle = 0usize;
    let mut open = None;
    for (at, c) in code[name.end..].char_indices() {
        match c {
            '<' => angle += 1,
            '>' if !code[..name.end + at].ends_with('-') => angle = angle.saturating_sub(1),
            '(' if angle == 0 => {
                open = Some(name.end + at);
                break;
            }
            _ => {}
        }
    }
    let open = open?;
    let parameters = parenthesised(code, open)?;
    let after = &code[open + parameters.len() + 2..];
    let returned = &after[..after.find(['{', ';']).unwrap_or(after.len())];
    Some((
        parameters,
        returned.split("where").next().unwrap_or_default(),
    ))
}

/// The builders `text` (of `cmd.rs` or `lane_git.rs`) exports, a function returning a
/// command or an output, or named after git, that runs no command built elsewhere; then
/// those no list the guard reads names: one taking a `program` belongs in [`STARTS`], the
/// others in one of `lists`.
fn exported_builders(text: &str, lists: &[&[&str]]) -> (Vec<String>, Vec<String>) {
    let code = blanked(&production(text), true);
    let listed = |list: &[&str], name: &str| {
        list.iter().any(|entry| {
            let called = entry.split('(').next().unwrap_or(entry);
            called.rsplit("::").next() == Some(name)
        })
    };
    let (mut builders, mut unlisted) = (Vec::new(), Vec::new());
    for (at, name) in definitions(&code, |_| true) {
        let named = code[name.clone()].to_string();
        let Some((parameters, returned)) = signature(&code, name) else {
            continue;
        };
        let exported = qualifiers(&code, at)
            .split_whitespace()
            .any(|word| word.starts_with("pub"));
        let builds =
            returned.contains("Command") || returned.contains("Output") || named.contains("git");
        if !exported || !builds || parameters.contains("Command") {
            continue;
        }
        let in_a_list = if takes_program(parameters) {
            listed(&STARTS[..], &named)
        } else {
            lists.iter().any(|list| listed(list, &named))
        };
        if !in_a_list {
            unlisted.push(named.clone());
        }
        builders.push(named);
    }
    (builders, unlisted)
}

/// Whether a builder's `parameters` take the program it starts.
fn takes_program(parameters: &str) -> bool {
    parameters
        .split(',')
        .any(|parameter| parameter.trim_start().starts_with("program"))
}

/// What `cmd` exports that builds a command for one program no caller names: each a claim a
/// reviewer checks.
const FIXED_PROGRAM_BUILDERS: [&str; 1] = [
    // It starts the one program its body names, never git, and the guard reads that start in
    // cmd.rs.
    "taskkill_tree",
];

/// The entries of `list` that are no builder `text` exports, or name one taking a `program`
/// (that one belongs in [`STARTS`]) or one whose body starts git.
fn misfiled_fixed_programs<'a>(text: &str, list: &[&'a str]) -> Vec<&'a str> {
    let (builders, _) = exported_builders(text, &[]);
    let code = blanked(&production(text), true);
    list.iter()
        .copied()
        .filter(|entry| {
            if !builders.iter().any(|name| name == entry) {
                return true;
            }
            let takes_a_program = definitions(&code, |declared| declared == *entry)
                .into_iter()
                .filter_map(|(_, name)| signature(&code, name))
                .any(|(parameters, _)| takes_program(parameters));
            takes_a_program || !plain_git(function(text, entry)).is_empty()
        })
        .collect()
}

/// KT-2278 round 11: every builder `cmd` exports is in a list the guard reads; a new one,
/// planted in a copy, fails here until it is listed.
#[test]
fn every_builder_cmd_exports_is_in_a_guard_list() {
    let text = source("core/cmd.rs");
    let lists: [&[&str]; 3] = [&SPAWNS, &LANE_BUILDERS, &FIXED_PROGRAM_BUILDERS];
    let (builders, unlisted) = exported_builders(&text, &lists);
    for known in [
        "sync_cmd_planned",
        "discovery_cmd",
        "git_cmd",
        "lane_without_drivers",
    ] {
        assert!(
            builders.iter().any(|name| name == known),
            "{known} not read: {builders:?}"
        );
    }
    assert!(
        unlisted.is_empty(),
        "cmd exports builders no guard list names (a program's in STARTS, git's in SPAWNS or \
         LANE_BUILDERS, one fixed program's in FIXED_PROGRAM_BUILDERS): {unlisted:?}"
    );
    let misfiled = misfiled_fixed_programs(&text, &FIXED_PROGRAM_BUILDERS);
    assert!(
        misfiled.is_empty(),
        "FIXED_PROGRAM_BUILDERS names no builder cmd exports, one taking a program or one \
         starting git: {misfiled:?}"
    );
    let planted = format!(
        "{text}\npub fn low_cmd<S: AsRef<OsStr>>(program: S) -> std::process::Command {{\n    \
         sync_tool_cmd(program)\n}}\n\npub fn git_quiet() -> std::process::Command {{\n    \
         git_cmd()\n}}\n"
    );
    assert_eq!(
        exported_builders(&planted, &lists).1,
        ["low_cmd", "git_quiet"]
    );
    let fixed_git = format!(
        "{text}\npub fn git_stop() -> std::process::Command {{\n    sync_tool_cmd(\"git\")\n}}\n"
    );
    assert_eq!(
        misfiled_fixed_programs(
            &fixed_git,
            &["taskkill_tree", "gone_cmd", "sync_tool_cmd", "git_stop"]
        ),
        ["gone_cmd", "sync_tool_cmd", "git_stop"]
    );
}

/// What `lane_git` exports that its name or type reads as a builder, and is not one: each a
/// claim a reviewer checks.
const LANE_GIT_NOT_BUILDERS: [&str; 5] = [
    // Read a `gitdir:` line or vet a nested repository's files: no git runs.
    "registration_gitdir",
    "gitfile_module_dir",
    "vet_nested_dot_git",
    "vetted_nested_git_dir",
    // `LaneGit::command`: `LaneGit::resolve`, which the list names, is the way to its lane.
    "command",
];

/// KT-2278 round 12: every builder `lane_git` exports is in [`LANE_BUILDERS`]; a new one,
/// planted in a copy, fails here until it is listed.
#[test]
fn every_builder_lane_git_exports_is_a_lane_builder() {
    let text = source("core/lane_git.rs");
    let (builders, unlisted) = exported_builders(&text, &[&LANE_BUILDERS]);
    for known in ["git", "async_git", "git_or_refuse", "git_output"] {
        assert!(
            builders.iter().any(|name| name == known),
            "{known} not read: {builders:?}"
        );
    }
    assert_eq!(
        unlisted, LANE_GIT_NOT_BUILDERS,
        "lane_git exports builders `LANE_BUILDERS` does not name"
    );
    let planted = format!(
        "{text}\npub fn async_git_keeping_owner_hooks(\n    work_dir: &Path,\n) -> \
         Result<tokio::process::Command, String> {{\n    async_git(work_dir)\n}}\n"
    );
    let (_, mut unlisted) = exported_builders(&planted, &[&LANE_BUILDERS]);
    unlisted.retain(|name| !LANE_GIT_NOT_BUILDERS.contains(&name.as_str()));
    assert_eq!(unlisted, ["async_git_keeping_owner_hooks"]);
}

/// What the guard finds in `text`: plain git lines, hidden spawns, unpinned lane commands,
/// programs named at run time, shells started on a script.
fn findings(text: &str) -> [usize; 5] {
    [
        plain_git(text).len(),
        hidden_git(text).len(),
        unpinned_git(text).len(),
        run_time_programs(text),
        shell_scripts(text),
    ]
}

/// Each `(body, found)`, planted in a function of its own at the end of a copy of a
/// production file, adds `found` to what the guard finds there.
fn assert_planted_found(cases: &[(&str, [usize; 5])]) {
    let text = production(&source("core/commit_hooks.rs"));
    let before = findings(&text);
    for (body, found) in cases {
        let copy = format!(
            "{text}\nfn planted(wt: &Path, other: &Path) -> Result<(), String> {{\n    {body}\n    Ok(())\n}}\n"
        );
        let expected: [usize; 5] = std::array::from_fn(|at| before[at] + found[at]);
        assert_eq!(
            findings(&copy),
            expected,
            "[plain, hidden, unpinned, run-time, shell] of {body}"
        );
    }
}

/// KT-2278 round 11: each spawn form the guard missed, planted in a production file.
#[test]
fn every_spawn_form_planted_in_a_production_file_is_found() {
    assert_planted_found(&[
        (
            "crate::core::cmd::sync_cmd_with(\"git\", route, priority);",
            [1, 0, 0, 0, 0],
        ),
        (
            "crate::core::cmd::async_cmd_with(\"git\", route, priority);",
            [1, 0, 0, 0, 0],
        ),
        (
            "crate::core::cmd::sync_cmd_with(\n        \"git\",\n        route,\n        priority,\n    );",
            [1, 0, 0, 0, 0],
        ),
        (
            "crate::core::cmd::sync_cmd_planned(std::ffi::OsStr::new(\"git\"), route, plan);",
            [1, 0, 0, 1, 0],
        ),
        (
            "crate::core::cmd::async_cmd_planned(program, route, plan);",
            [0, 0, 0, 1, 0],
        ),
        ("std::process::Command::new(\"git.exe\");", [1, 0, 0, 0, 0]),
        ("std::process::Command::new(\"/usr/bin/git\");", [1, 0, 0, 0, 0]),
        (
            "crate::core::cmd::tool_cmd(\"C:\\\\Program Files\\\\Git\\\\cmd\\\\GIT.EXE\");",
            [1, 0, 0, 0, 0],
        ),
        (
            "let f = crate::core::cmd::sync_cmd_with;\n    f(\"git\", route, priority);",
            [0, 1, 0, 0, 0],
        ),
        (
            "crate::core::lane_git::git_output(wt, &[\"-C\", other, \"status\"]);",
            [0, 0, 1, 0, 0],
        ),
        (
            "let lane = crate::core::lane_git::LaneGit::resolve(wt)?;\n    lane.command().args([\"-C\", other]);",
            [0, 0, 1, 0, 0],
        ),
        (
            "crate::core::lane_git::LaneGit::resolve(wt)?.command().current_dir(other);",
            [0, 0, 1, 0, 0],
        ),
    ]);
}

/// KT-2278 round 12: a command bound from a lane resolved by hand then moved, and a shell
/// started by any builder, by path, with a flag of any case, or named in a field.
#[test]
fn a_lane_s_command_moved_and_every_shell_start_planted_are_found() {
    let bound = "let lane = crate::core::lane_git::LaneGit::resolve(wt)?;\n    \
                 let mut command = lane.command();\n    ";
    let moved = format!("{bound}command.current_dir(other);");
    let repointed = format!("{bound}command.args([\"-C\", \"x\"]);");
    // Round 13: a `let` inside a string of the binding's statement hides no binding.
    let quoted = "let lane = crate::core::lane_git::LaneGit::resolve(wt)?;\n    \
                  let mut command = lane.command().env(\"NOTE\", \"let it be = so\");\n    \
                  command.current_dir(other);";
    assert_planted_found(&[
        (moved.as_str(), [0, 0, 1, 0, 0]),
        (repointed.as_str(), [0, 0, 1, 0, 0]),
        (quoted, [0, 0, 1, 0, 0]),
        (
            "crate::core::cmd::sync_cmd_with(\"sh\", route, priority);",
            [0, 0, 0, 0, 1],
        ),
        ("crate::core::cmd::tool_cmd(\"/bin/sh\");", [0, 0, 0, 0, 1]),
        (
            "crate::core::cmd::sync_cmd(\"zsh\", route).arg(\"-lc\");",
            [0, 0, 0, 0, 1],
        ),
        (
            "std::process::Command::new(\"C:\\\\Windows\\\\System32\\\\CMD.EXE\").args([\"/c\", s]);",
            [0, 0, 0, 0, 1],
        ),
        (
            "std::process::Command::new(\"wsl.exe\").args([\"pwsh\", \"-Command\", s]);",
            [0, 0, 0, 0, 1],
        ),
        (
            "let probe = Probe {\n        program: \"/bin/dash\".to_string(),\n        \
             args: vec![\"-c\".to_string(), s],\n    };",
            [0, 0, 0, 0, 1],
        ),
    ]);
}

/// KT-2278 round 13: a builder inside a block the expression goes on past (`} else {`,
/// `}.current_dir(..)`), planted in a production file.
#[test]
fn a_builder_in_a_block_the_expression_goes_on_past_planted_is_found() {
    assert_planted_found(&[
        (
            "if c {\n        crate::core::lane_git::git(wt)?\n    } else {\n        \
             std::process::Command::new(\"true\")\n    }\n    .args([\"-C\", \"x\"]);",
            [0, 0, 1, 0, 0],
        ),
        (
            "match l {\n        Some(wt) => crate::core::lane_git::git_or_refuse(wt),\n        \
             None => return Ok(()),\n    }\n    .current_dir(other);",
            [0, 0, 1, 0, 0],
        ),
    ]);
}

/// KT-2278 round 11: an attached `-C<dir>`, a call spaced or commented before its `(`, and
/// a shell call rustfmt wraps, planted in a production file.
#[test]
fn a_glued_repoint_a_spaced_call_and_a_wrapped_shell_planted_are_found() {
    assert_planted_found(&[
        (
            "crate::core::lane_git::git_or_refuse(wt).args([\"-C/elsewhere\", \"status\"]);",
            [0, 0, 1, 0, 0],
        ),
        (
            "crate::core::lane_git::git_or_refuse(wt).arg(format!(\"-C{}\", other.display()));",
            [0, 0, 1, 0, 0],
        ),
        (
            "crate::core::lane_git::git_or_refuse (wt).args([\"-C\", \"x\"]);",
            [0, 0, 1, 0, 0],
        ),
        (
            "crate::core::lane_git::git_or_refuse /* pinned */ (wt).current_dir(other);",
            [0, 0, 1, 0, 0],
        ),
        (
            "std::process::Command::new(\n        \"bash\",\n    )\n    .args([\"-lc\", script]);",
            [0, 0, 0, 0, 1],
        ),
        (
            "crate::core::cmd::tool_cmd(\n        \"sh\",\n    );",
            [0, 0, 0, 0, 1],
        ),
    ]);
}
