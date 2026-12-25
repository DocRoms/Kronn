//! KT-1727 — what a lane's warm-up builds, derived from the execution's validations.
//!
//! The validations are what the delivery is checked with, so the seed and the
//! lane's first build compile exactly what they will: a
//! `cargo test --manifest-path backend/Cargo.toml --lib X` validation warms
//! `cargo test --manifest-path backend/Cargo.toml --lib --no-run --locked --offline`
//! from the repository root, as the validation runs. A Rust root no validation
//! builds is neither aligned nor warmed; a validation that may build in a way
//! this cannot read (`make`, a script, any shell syntax) leaves the plan unknown
//! and the warm-up as it was. A cargo command that builds in a form the plan does
//! not reproduce (`clippy`, `nextest`, an unknown flag) keeps the default warm-up
//! of its root. Generic: nothing names a project.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::core::project_toolchains::RustRoot;
use crate::core::task_worker_warm_skip;

/// One build of the warm-up: run from the repository root, as a validation is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedBuild {
    /// The Rust root it builds (`.` for the repository root).
    pub root: String,
    /// Cargo's arguments, the subcommand first.
    pub args: Vec<String>,
}

/// What the validations say to warm.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmPlan {
    pub builds: Vec<PlannedBuild>,
    /// Roots a validation builds in a form the plan cannot reproduce: they keep
    /// the default warm-up, besides their planned builds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_roots: Vec<String>,
    /// Validations read but not warmed as they are, and why.
    pub notes: Vec<String>,
}

impl WarmPlan {
    /// The roots the plan builds, in order, without repeats.
    pub fn roots(&self) -> Vec<String> {
        let mut roots: Vec<String> = Vec::new();
        for root in self
            .builds
            .iter()
            .map(|build| &build.root)
            .chain(&self.default_roots)
        {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
        roots
    }

    /// Whether `root` keeps the default warm-up.
    pub(crate) fn keeps_default(&self, root: &str) -> bool {
        self.default_roots.iter().any(|kept| kept == root)
    }

    pub(crate) fn builds_of<'a>(
        &'a self,
        root: &'a str,
    ) -> impl Iterator<Item = &'a PlannedBuild> + 'a {
        self.builds.iter().filter(move |build| build.root == root)
    }
}

/// Flags kept as they are, alone.
const KEPT_FLAGS: &[&str] = &[
    "--lib",
    "--bins",
    "--tests",
    "--examples",
    "--benches",
    "--all-targets",
    "--all-features",
    "--no-default-features",
    "--workspace",
    "--all",
    "--release",
];
/// Flags kept with their value.
const KEPT_VALUE_FLAGS: &[&str] = &[
    "--manifest-path",
    "--features",
    "-F",
    "--package",
    "-p",
    "--exclude",
    "--bin",
    "--test",
    "--example",
    "--bench",
    "--profile",
    "--target",
];
/// Flags that change only how the build talks or how hard it works.
const DROPPED_FLAGS: &[&str] = &[
    "--locked",
    "--offline",
    "--frozen",
    "--no-fail-fast",
    "--quiet",
    "-q",
    "--verbose",
    "-v",
    "-vv",
    "--no-run",
];
const DROPPED_VALUE_FLAGS: &[&str] = &["--color", "--message-format", "--jobs", "-j"];

/// The plan of `validations` for the Rust `roots` of the checkout at `repo`, or
/// `None` when it cannot be known: no validation, or one that may build in a way
/// this does not read (the warm-up then keeps its default).
pub fn derive(validations: &[String], repo: &Path, roots: &[RustRoot]) -> Option<WarmPlan> {
    if validations.is_empty() {
        return None;
    }
    // Quotes, operators, redirections, substitutions: not read word by word.
    if validations
        .iter()
        .any(|command| command.contains(SHELL_SYNTAX))
    {
        return None;
    }
    let build_binaries = task_worker_warm_skip::build_binaries(None);
    let mut plan = WarmPlan::default();
    for command in validations {
        let words = task_worker_warm_skip::unwrapped(command.split_whitespace().collect());
        let is_cargo = words
            .first()
            .is_some_and(|first| task_worker_warm_skip::base_name(first) == "cargo");
        if !is_cargo {
            if task_worker_warm_skip::warm_reason(command, &build_binaries).is_some() {
                return None;
            }
            continue;
        }
        match derive_cargo(&words[1..], repo, roots) {
            Ok(Some(build)) => {
                if !plan.builds.contains(&build) {
                    plan.builds.push(build);
                }
            }
            Ok(None) => {}
            Err(why) => {
                // It builds: its root keeps the default warm-up, or nothing is known.
                let root = root_of(manifest_of(&words[1..]).as_deref(), repo, roots)?;
                plan.notes.push(format!(
                    "`{}` is warmed with the default build of `{root}`: {why}",
                    command.trim()
                ));
                if !plan.default_roots.contains(&root) {
                    plan.default_roots.push(root);
                }
            }
        }
    }
    Some(plan)
}

/// What a validation may hold that only a shell reads.
const SHELL_SYNTAX: &[char] = &[
    '&', '|', ';', '<', '>', '(', ')', '$', '`', '"', '\'', '\\', '\n',
];

/// The `--manifest-path` of a cargo invocation's words, if any.
fn manifest_of(words: &[&str]) -> Option<String> {
    words.iter().enumerate().find_map(|(index, word)| {
        if let Some(value) = word.strip_prefix("--manifest-path=") {
            return Some(value.to_string());
        }
        (*word == "--manifest-path")
            .then(|| words.get(index + 1).map(|value| value.to_string()))
            .flatten()
    })
}

/// The warm build of one `cargo` invocation (its words after `cargo`): `Ok(None)`
/// when it builds nothing (`cargo fmt`), `Err` when it builds in a form the
/// warm-up does not reproduce.
fn derive_cargo(
    words: &[&str],
    repo: &Path,
    roots: &[RustRoot],
) -> Result<Option<PlannedBuild>, String> {
    let mut rest = words.iter().copied().peekable();
    // The toolchain is kept: the warm-up compiles with the validation's compiler.
    let mut toolchain: Vec<String> = Vec::new();
    while let Some(word) = rest.next_if(|word| word.starts_with('+')) {
        toolchain.push(word.to_string());
    }
    let mut leading: Vec<&str> = Vec::new();
    let subcommand = loop {
        match rest.next() {
            None => return Ok(None),
            Some(word) if word.starts_with('-') => leading.push(word),
            Some(word) => break word,
        }
    };
    let (kind, tail): (&str, &[&str]) = match subcommand {
        "test" | "t" => ("test", &["--no-run", "--locked", "--offline"]),
        "build" | "b" => ("build", &["--locked", "--offline"]),
        "fmt" => return Ok(None),
        other => {
            return Err(format!(
                "`cargo {other}` is not a build the warm-up reproduces"
            ))
        }
    };
    let mut args = toolchain;
    args.push(kind.to_string());
    let mut manifest: Option<String> = None;
    let mut positional = 0;
    let words: Vec<&str> = leading.into_iter().chain(rest).collect();
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        index += 1;
        if word == "--" {
            break;
        }
        let (flag, inline) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (word, None),
        };
        if KEPT_FLAGS.contains(&flag) && inline.is_none() {
            args.push(flag.to_string());
        } else if KEPT_VALUE_FLAGS.contains(&flag) || DROPPED_VALUE_FLAGS.contains(&flag) {
            let value = match inline {
                Some(value) => value.to_string(),
                None => {
                    let Some(value) = words.get(index) else {
                        return Err(format!("`{flag}` has no value"));
                    };
                    index += 1;
                    value.to_string()
                }
            };
            if flag == "--manifest-path" {
                manifest = Some(value.clone());
            }
            if KEPT_VALUE_FLAGS.contains(&flag) {
                args.push(flag.to_string());
                args.push(value);
            }
        } else if DROPPED_FLAGS.contains(&flag) {
        } else if flag.starts_with('-') {
            return Err(format!(
                "its flag `{flag}` is not one the warm-up reproduces"
            ));
        } else if kind == "test" && positional == 0 {
            // The test filter: it selects tests to run, not what is built.
            positional += 1;
        } else {
            return Err(format!(
                "its argument `{word}` is not one the warm-up reproduces"
            ));
        }
    }
    args.extend(tail.iter().map(|flag| flag.to_string()));
    let root = root_of(manifest.as_deref(), repo, roots).ok_or_else(|| match &manifest {
        Some(path) => format!("`{path}` is not in a Rust root of the repository"),
        None => "the repository root has no Cargo.toml".to_string(),
    })?;
    Ok(Some(PlannedBuild { root, args }))
}

/// The root holding `manifest` (relative to the repository; the root's own
/// `Cargo.toml` when `None`): the deepest root that contains it.
fn root_of(manifest: Option<&str>, repo: &Path, roots: &[RustRoot]) -> Option<String> {
    let dir = match manifest {
        None => repo.to_path_buf(),
        Some(path) => {
            let path = Path::new(path);
            if path.is_absolute() || path.components().any(|c| c.as_os_str() == "..") {
                return None;
            }
            repo.join(path).parent()?.to_path_buf()
        }
    };
    roots
        .iter()
        .filter(|root| dir.starts_with(&root.manifest_dir))
        .max_by_key(|root| root.manifest_dir.components().count())
        .map(RustRoot::label)
}

#[cfg(test)]
#[path = "task_worker_warm_plan_test.rs"]
mod tests;
