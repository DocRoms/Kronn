//! KT-2126 — the lines of a `python -c` script that are plainly code.
//!
//! `pin = json.load(f)` names its variable like a secret and holds no literal.
//! The export reads such a line without the variable's name; its value is still
//! read by every rule, and every other line is read as written.
//!
//! KT-2126 — a script that does hold a value is not lost whole: [`is_script`]
//! says which argument is one, [`stands_alone`] whether masking the values
//! leaves nothing of them behind.

use std::sync::LazyLock;

use regex_lite::Regex;
use serde_json::Value;

/// The only keys a line may quote. Any other text can be a value, letters-only
/// passphrases included.
const FIELDS: &str =
    "id|key|name|number|path|ref|sha|url|headRefName|headRefOid|baseRefName|baseRefOid";

/// `name = None`, or `name = call(…)`, alone on its line. The arguments are
/// names, `x['id']` ([`FIELDS`]) or a separator (`'@'`): no other text and no number.
static CODE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    let name = "[A-Za-z_][A-Za-z0-9_]*";
    let path = format!(r"{name}(?:\.{name})*");
    let key = format!(r#"\[(?:'(?:{FIELDS})'|"(?:{FIELDS})")\]"#);
    let separator = r#"'[@:,;./|\-_ ]{1,3}'|"[@:,;./|\-_ ]{1,3}""#;
    let argument = format!(r"(?:{name}[ \t]*=[ \t]*)?(?:{path}(?:{key})*|{separator})");
    let arguments = format!(r"[ \t]*(?:{argument}(?:[ \t]*,[ \t]*{argument})*)?[ \t]*");
    Regex::new(&format!(
        r"(?m)^([ \t]*){name}([ \t]*=[ \t]*(?:None|True|False|{path}\({arguments}\))[ \t]*)$"
    ))
    .expect("a valid pattern")
});

fn runs_python(command: &str) -> bool {
    let program = command.rsplit('/').next().unwrap_or(command);
    program
        .strip_prefix("python")
        .is_some_and(|version| version.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// Where the script of `python [-I …] -c <script>` is, options before it only.
fn script_index(args: &[Value]) -> Option<usize> {
    let at = args.iter().position(|arg| {
        !arg.as_str()
            .is_some_and(|arg| arg.starts_with('-') && arg != "-c")
    })?;
    (args[at].as_str() == Some("-c") && at + 1 < args.len()).then_some(at + 1)
}

/// A script as written and as the readers get it.
pub(crate) struct Script {
    pointer: String,
    written: String,
    read: String,
}

/// Rewrites each python script under `value` for the readers.
pub(crate) fn hide_code_names(value: &mut Value) -> Vec<Script> {
    let mut scripts = Vec::new();
    walk(value, &mut String::new(), &mut scripts);
    scripts
}

/// Puts back each script the readers left as they got it.
pub(crate) fn restore(value: &mut Value, scripts: Vec<Script>) {
    for script in scripts {
        if let Some(Value::String(text)) = value.pointer_mut(&script.pointer) {
            if *text == script.read {
                *text = script.written;
            }
        }
    }
}

fn walk(value: &mut Value, pointer: &mut String, scripts: &mut Vec<Script>) {
    let mut under = |token: &str, value: &mut Value| {
        let length = pointer.len();
        pointer.push('/');
        pointer.push_str(&token.replace('~', "~0").replace('/', "~1"));
        walk(value, pointer, scripts);
        pointer.truncate(length);
    };
    match value {
        Value::Object(map) => map.iter_mut().for_each(|(key, value)| under(key, value)),
        Value::Array(items) => items
            .iter_mut()
            .enumerate()
            .for_each(|(index, value)| under(&index.to_string(), value)),
        _ => {}
    }
    let Value::Object(map) = value else { return };
    // A step of a workflow, or a Quick Exec: nothing else runs its arguments.
    let step = pointer.rsplit_once('/').is_some_and(|(list, index)| {
        matches!(list, "/steps" | "/on_failure") && index.bytes().all(|b| b.is_ascii_digit())
    });
    let run = [
        (step, "exec_command", "exec_args"),
        (pointer.is_empty(), "command", "args"),
    ];
    for (_, command, args) in run.into_iter().filter(|(here, _, _)| *here) {
        if !map
            .get(command)
            .and_then(Value::as_str)
            .is_some_and(runs_python)
        {
            continue;
        }
        let Some(Value::Array(list)) = map.get_mut(args) else {
            continue;
        };
        let Some(index) = script_index(list) else {
            continue;
        };
        let Value::String(written) = &mut list[index] else {
            continue;
        };
        // A line inside a long text is no code: which ones are is not judged here.
        if written.contains("\"\"\"") || written.contains("'''") {
            continue;
        }
        let read = CODE_LINE.replace_all(written, "${1}_${2}").into_owned();
        if read != *written {
            scripts.push(Script {
                pointer: format!("{pointer}/{args}/{index}"),
                written: std::mem::replace(written, read.clone()),
                read,
            });
        }
    }
}

/// Whether `pointer` is a script of several lines given to `-c` or `-e` in the
/// arguments of a step or a Quick Exec.
pub(crate) fn is_script(resource: &Value, pointer: &str) -> bool {
    let Some((list, index)) = pointer.rsplit_once('/') else {
        return false;
    };
    let (Some(Value::Array(args)), Ok(index)) = (resource.pointer(list), index.parse::<usize>())
    else {
        return false;
    };
    let option = index
        .checked_sub(1)
        .and_then(|before| args[before].as_str());
    (list == "/args" || list.ends_with("/exec_args"))
        && option.is_some_and(|option| {
            option.strip_prefix('-').is_some_and(|flags| {
                flags.ends_with(['c', 'e']) && flags.bytes().all(|b| b.is_ascii_alphabetic())
            })
        })
        && args
            .get(index)
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains('\n'))
}

/// `masked` with each quoted text that holds `marker` replaced from quote to quote.
pub(crate) fn whole_texts(masked: &str, marker: &str) -> String {
    let marker = regex_lite::escape(marker);
    ['"', '\''].iter().fold(masked.to_owned(), |text, quote| {
        let inside = format!(r"[^{quote}\\\n]*");
        Regex::new(&format!("{quote}{inside}({marker}){inside}{quote}"))
            .expect("a valid pattern")
            .replace_all(&text, format!("{quote}${{1}}{quote}"))
            .into_owned()
    })
}

/// Whether each `marker` of `masked` is the end of one quoted text that is a
/// whole value: nothing is joined to it on either side, and what it replaced in
/// `written` is nowhere else in the script. Any doubt is a no.
pub(crate) fn stands_alone(written: &str, masked: &str, marker: &str) -> bool {
    let parts: Vec<&str> = masked.split(marker).collect();
    let mut rest = written;
    for (index, pair) in parts.windows(2).enumerate() {
        let (before, after) = (pair[0], pair[1]);
        let Some(value) = rest.strip_prefix(before) else {
            return false;
        };
        // The text up to the next marker says where this value ends.
        let end = if index + 2 == parts.len() {
            value.strip_suffix(after).map(str::len)
        } else {
            value.find(after).filter(|_| !after.is_empty())
        };
        let Some(end) = end else { return false };
        let (value, left) = value.split_at(end);
        if value.contains(['\n', '\'', '"', '\\'])
            || told_elsewhere(&parts, value, before)
            || !closes(after)
            || !opens(before, after)
        {
            return false;
        }
        rest = left;
    }
    parts.len() > 1
}

/// Whether what is left of the script shows `value`, in any form. A dictionary
/// label that only repeats its own key (`'pass': 'pass'`, `'pass': 'passe'`) says
/// nothing more than it, and the script needs that key.
fn told_elsewhere(parts: &[&str], value: &str, before: &str) -> bool {
    let quote = |text: &str| text.chars().next_back().filter(|c| matches!(c, '"' | '\''));
    let key = quote(before)
        .and_then(|open| before.strip_suffix(open))
        .and_then(|rest| rest.trim_end_matches([' ', '\t']).strip_suffix(':'))
        .and_then(|rest| rest.strip_suffix(quote(rest)?)?.rsplit(quote(rest)?).next());
    let repeats_its_key = key.is_some_and(|key| {
        key.len() >= 4
            && value.len() <= key.len() + 1
            && value.starts_with(key)
            && value.bytes().all(|b| b.is_ascii_lowercase())
    });
    value.is_empty() || (!repeats_its_key && parts.iter().any(|part| part.contains(value)))
}

/// The quote right after the value, then the end of what holds it.
fn closes(after: &str) -> bool {
    let Some(rest) = after.strip_prefix(['"', '\'']) else {
        return false;
    };
    let rest = rest.trim_start_matches([' ', '\t', ')']);
    if rest.is_empty() || rest.starts_with([',', '}', ']', ';']) {
        return true;
    }
    // At the end of the line, the next one must not go on with the value.
    let next = match rest.strip_prefix('\n') {
        Some(next) => next,
        None if rest.starts_with('#') => rest.split_once('\n').map_or("", |(_, next)| next),
        None => return false,
    };
    let word = next.trim_start();
    !word.starts_with(['"', '\'', '`', '+', '%', '.', '*', '|', '&', '#', '\\', '$'])
        && !word
            .trim_start_matches(|c: char| "rbfuRBFU".contains(c))
            .starts_with(['"', '\''])
}

/// The same quote opens the text on the value's line, right after `=`, `:`, `,`
/// or a bracket.
fn opens(before: &str, after: &str) -> bool {
    let line = before.rsplit('\n').next().unwrap_or_default();
    let quote = after.chars().next().unwrap_or_default();
    let Some((head, text)) = line.rsplit_once(quote) else {
        return false;
    };
    let head = head.trim_end_matches(|c: char| "rbuRBU".contains(c));
    !text.contains(['"', '\'', '\\'])
        && line.matches(quote).count() % 2 == 1
        && head
            .trim_end_matches([' ', '\t', '('])
            .ends_with(['=', ':', ',', '[', '{'])
}
