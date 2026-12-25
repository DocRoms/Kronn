//! KT-2126 — the lines of a `python -c` script that are plainly code.
//!
//! `pin = json.load(f)` names its variable like a secret and holds no literal.
//! The export reads such a line without the variable's name; its value is still
//! read by every rule, and every other line is read as written.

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
