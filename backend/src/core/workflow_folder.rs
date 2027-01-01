//! A workflow as files a person can review (KT-2522): `workflow.json` for its steps, each
//! inline script in `scripts/` and each prompt in `prompts/`. [`unpack`] gives back exactly
//! what [`pack`] was given, so what reads the definition never sees the difference.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};

use super::page_files::{clean_path, path_key};
use super::repository_resources::ascii_slug;

pub const DEFINITION: &str = "workflow.json";

/// Path to text.
pub type Files = BTreeMap<String, String>;

/// The extension of the code `program` runs from its arguments, the letters of the options
/// that hold it, and those of the options that take the argument after them.
fn interpreter(program: &str) -> Option<(&'static str, &'static [char], &'static [char])> {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    Some(
        match name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
            "python" | "pypy" => ("py", &['c'], &['W', 'X']),
            "node" | "nodejs" | "bun" | "deno" => ("js", &['e', 'p'], &['r', 'C']),
            "sh" | "bash" | "zsh" | "dash" | "ksh" | "fish" => ("sh", &['c'], &['o', 'O']),
            "ruby" => ("rb", &['e'], &['r', 'I', 'C']),
            "perl" => ("pl", &['e', 'E'], &['I']),
            "php" => ("php", &['r'], &['d', 'c']),
            _ => return None,
        },
    )
}

/// The argument after the option that announces code: `python3 -u -c <code>`,
/// `bash -euo pipefail -c <code>`, `node --eval <code>`.
pub fn script_argument(program: &str, arguments: &[Value]) -> Option<(usize, &'static str)> {
    let (extension, letters, valued) = interpreter(program)?;
    let mut found = None;
    let mut takes_value = false;
    for (at, argument) in arguments.iter().enumerate() {
        let Some(option) = argument.as_str()?.strip_prefix('-') else {
            // Anything else names a script file: what follows are its own arguments.
            if !takes_value {
                return None;
            }
            takes_value = false;
            continue;
        };
        if matches!(option, "-eval" | "-command")
            || (!option.starts_with('-') && option.ends_with(letters))
        {
            found = Some(at);
            break;
        }
        takes_value = matches!(option, "-require" | "-import" | "-rcfile" | "-init-file")
            || (!option.starts_with('-') && option.ends_with(valued));
    }
    let at = found?;
    arguments
        .get(at + 1)?
        .as_str()
        .filter(|code| !code.is_empty())?;
    Some((at + 1, extension))
}

/// `label` as the name of a file or a folder on any system.
pub fn file_stem(label: &str) -> String {
    let mut name = ascii_slug(label);
    name.truncate(60);
    let name = name.trim_end_matches('-');
    if clean_path(name).is_ok() {
        return name.to_string();
    }
    // No letter left, or a name Windows keeps for itself.
    format!("step-{name}").trim_end_matches('-').to_string()
}

struct Packed {
    files: Files,
    taken: BTreeSet<String>,
}

impl Packed {
    /// Moves the text of `value` to a file of `folder` and leaves its path behind.
    fn take(&mut self, value: &mut Value, folder: &str, name: &str, extension: &str) {
        let Value::String(text) = value else { return };
        let mut path = format!("{folder}/{name}.{extension}");
        for number in 2.. {
            if self.taken.insert(path_key(&path)) {
                break;
            }
            path = format!("{folder}/{name}-{number}.{extension}");
        }
        self.files.insert(path.clone(), std::mem::take(text));
        *value = json!({ "file": path });
    }

    fn step(&mut self, step: &mut Map<String, Value>) {
        let label = step.get("name").and_then(Value::as_str).unwrap_or_default();
        let name = file_stem(label);
        for (command, arguments, suffix) in [
            ("exec_command", "exec_args", ""),
            ("exec_setup_command", "exec_setup_args", "-setup"),
        ] {
            let program = step
                .get(command)
                .and_then(Value::as_str)
                .map(str::to_string);
            let Some(Value::Array(arguments)) = step.get_mut(arguments) else {
                continue;
            };
            if let Some((at, extension)) =
                program.and_then(|program| script_argument(&program, arguments))
            {
                let name = format!("{name}{suffix}");
                self.take(&mut arguments[at], "scripts", &name, extension);
            }
        }
        if let Some(prompt) = step.get_mut("prompt_template") {
            if prompt.as_str().is_some_and(|text| !text.is_empty()) {
                self.take(prompt, "prompts", &name, "md");
            }
        }
    }
}

fn steps_of(definition: &mut Value) -> impl Iterator<Item = &mut Map<String, Value>> {
    definition
        .as_object_mut()
        .into_iter()
        .flat_map(|fields| fields.iter_mut())
        .filter(|(name, _)| *name == "steps" || *name == "on_failure")
        .filter_map(|(_, steps)| steps.as_array_mut())
        .flatten()
        .filter_map(Value::as_object_mut)
}

/// The files of a workflow definition, `workflow.json` included.
pub fn pack(mut definition: Value) -> Result<Files> {
    let mut packed = Packed {
        files: Files::new(),
        taken: BTreeSet::new(),
    };
    for step in steps_of(&mut definition) {
        packed.step(step);
    }
    let mut text = serde_json::to_string_pretty(&definition)?;
    text.push('\n');
    packed.files.insert(DEFINITION.to_string(), text);
    Ok(packed.files)
}

/// Three times the largest import: each file is read, copied and put back once.
const MOST_READ: usize = 192 * 1024 * 1024;

/// The files an export names, and how much was read from them: a small export that names one
/// large file many times would fill the memory.
#[derive(Default)]
pub struct Named {
    pub paths: BTreeSet<String>,
    bytes: usize,
}

impl Named {
    pub fn read(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MOST_READ {
            bail!("This export names the same files too many times");
        }
        Ok(())
    }
}

/// Puts back the text a `{"file": path}` stands for.
fn restore(value: &mut Value, files: &Files, named: &mut Named) -> Result<()> {
    let Some(fields) = value.as_object() else {
        return Ok(());
    };
    let path = fields
        .get("file")
        .and_then(Value::as_str)
        .filter(|_| fields.len() == 1)
        .ok_or_else(|| {
            anyhow!("{DEFINITION} holds an object where a text or a file is expected")
        })?;
    let text = files
        .get(path)
        .ok_or_else(|| anyhow!("{DEFINITION} names '{path}', which is not in the folder"))?;
    named.read(text.len())?;
    named.paths.insert(path.to_string());
    *value = Value::String(text.clone());
    Ok(())
}

/// The definition [`pack`] was given. A file `workflow.json` does not name is ignored.
pub fn unpack(files: &Files) -> Result<Value> {
    unpack_named(files, &mut Named::default())
}

/// [`unpack`]; the files `workflow.json` names join `named`.
pub fn unpack_named(files: &Files, named: &mut Named) -> Result<Value> {
    let text = files
        .get(DEFINITION)
        .ok_or_else(|| anyhow!("{DEFINITION} is missing"))?;
    let mut definition: Value =
        serde_json::from_str(text).with_context(|| format!("{DEFINITION} is not valid JSON"))?;
    if !definition.is_object() {
        bail!("{DEFINITION} is not an object");
    }
    for step in steps_of(&mut definition) {
        for arguments in ["exec_args", "exec_setup_args"] {
            if let Some(Value::Array(arguments)) = step.get_mut(arguments) {
                for argument in arguments {
                    restore(argument, files, named)?;
                }
            }
        }
        if let Some(prompt) = step.get_mut("prompt_template") {
            restore(prompt, files, named)?;
        }
    }
    Ok(definition)
}
