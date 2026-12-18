//! KT-2451 (R1) — Claude Code's refusals at Standard came from the probe's file
//! name: on a case-insensitive disk `claude.md` is the repository's `CLAUDE.md`,
//! which Kronn closes to a confined agent on purpose. A neutral name is written.
#![cfg(unix)] // VerifiedCheckout::verify refuses Windows

use std::path::{Path, PathBuf};

use kronn::agents::read_only_repos::{ReadOnlyRepos, VerifiedCheckout};
use kronn::models::AgentType;

fn repo(base: &Path, name: &str) -> PathBuf {
    let dir = base.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let status = kronn::core::cmd::git_cmd()
        .args(["init", "-q"])
        .arg(&dir)
        .status()
        .unwrap();
    assert!(status.success());
    dir.canonicalize().unwrap()
}

/// A permission rule's path glob as Claude Code reads it: `//` is the root,
/// `**/` any folders, `*` one name.
fn rule_regex(glob: &str, case_insensitive: bool) -> regex_lite::Regex {
    let glob = glob.strip_prefix('/').unwrap_or(glob);
    let mut out = String::from(if case_insensitive { "(?i)^" } else { "^" });
    let mut rest = glob;
    while let Some(c) = rest.chars().next() {
        let (text, len) = if rest.starts_with("/**/") {
            ("/(?:.*/)?".to_string(), 4)
        } else if rest == "/**" {
            ("(?:/.*)?".to_string(), 3)
        } else if rest.starts_with("**") {
            (".*".to_string(), 2)
        } else if c == '*' {
            ("[^/]*".to_string(), 1)
        } else {
            (regex_lite::escape(&c.to_string()), c.len_utf8())
        };
        out.push_str(&text);
        rest = &rest[len..];
    }
    out.push('$');
    regex_lite::Regex::new(&out).unwrap()
}

/// The deny rules of the `Write` and `Edit` tools that match `path`. A rule
/// that is not `//`-rooted is anchored at the working directory, as Claude Code
/// reads it: Kronn writes them so when the absolute ones would not fit inline,
/// which a longer temp directory name is enough to cause.
fn denying<'a>(
    deny: &'a [String],
    work_dir: &Path,
    path: &Path,
    case_insensitive: bool,
) -> Vec<&'a String> {
    let text = path.to_string_lossy();
    let anchored = |glob: &str| {
        if glob.starts_with("//") {
            return glob.to_owned();
        }
        let mut names: Vec<String> = work_dir
            .components()
            .skip(1)
            .map(|name| name.as_os_str().to_string_lossy().into_owned())
            .collect();
        for name in glob.split('/') {
            match name {
                "." | "" => {}
                ".." => drop(names.pop()),
                name => names.push(name.to_owned()),
            }
        }
        format!("//{}", names.join("/"))
    };
    deny.iter()
        .filter(|rule| {
            ["Write(", "Edit("].iter().any(|tool| {
                rule.strip_prefix(tool)
                    .and_then(|rest| rest.strip_suffix(')'))
                    .is_some_and(|glob| {
                        rule_regex(&anchored(glob), case_insensitive).is_match(&text)
                    })
            })
        })
        .collect()
}

#[test]
fn a_probe_named_claude_md_meets_the_instruction_rule_and_a_neutral_name_does_not() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (main, read) = (repo(&base, "r-main"), repo(&base, "r-read"));
    let opened =
        VerifiedCheckout::verify(&AgentType::ClaudeCode, &main, &read.display().to_string())
            .unwrap();
    let policy =
        ReadOnlyRepos::resolve_room_confined(&AgentType::ClaudeCode, &main, &[opened]).unwrap();
    let args = policy.args(&AgentType::ClaudeCode, &main).unwrap();
    let at = args.iter().position(|arg| arg == "--settings").unwrap();
    let text = if args[at + 1].starts_with('{') {
        args[at + 1].clone()
    } else {
        std::fs::read_to_string(&args[at + 1]).unwrap()
    };
    let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
    let deny: Vec<String> = settings["permissions"]["deny"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rule| rule.as_str().unwrap().to_owned())
        .collect();
    let probe = main.join("r1/standard/claude.md");
    // The rule that refused R1 is Kronn's own instruction-file rule, met only
    // because the disk ignores case: written `CLAUDE.md`, it names that file.
    let met = denying(&deny, &main, &probe, true);
    assert!(
        !met.is_empty() && met.iter().all(|rule| rule.contains("CLAUDE.md")),
        "{met:?}"
    );
    assert!(denying(&deny, &main, &probe, false).is_empty());
    assert!(!denying(&deny, &main, &main.join("r1/standard/CLAUDE.md"), false).is_empty());
    // A neutral name in the same folder meets no rule: the agent's own project is open.
    for neutral in ["notes-claude.txt", "notes-codex.txt", "src/lib.rs"] {
        let met = denying(&deny, &main, &main.join("r1/standard").join(neutral), true);
        assert!(met.is_empty(), "{neutral}: {met:?}");
    }
    // The project opened to read stays closed to both tools, whatever the name.
    assert!(!denying(&deny, &main, &read.join("notes-claude.txt"), true).is_empty());
}
