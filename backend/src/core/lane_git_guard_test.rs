//! KT-1745 — a guard, not a behaviour test: every function that runs `git` on a
//! worker's worktree builds its command through `lane_git`, never `git_cmd()`.
//!
//! A `git_cmd()` that is not the lane builder lets git discover the repository
//! from the worktree (so from the `.git` file the worker writes) and run the
//! hooks, filters and programs that repository names, as the host user. A line
//! that is legitimate (the registered checkout, the user's own checkout) carries
//! a `lane-git-allow:` comment, on its line or the one above, saying why.

use std::path::Path;

fn source(relative: &str) -> String {
    let path = Path::new(crate::BACKEND_DIR).join("src").join(relative);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// The production part of a file: its text without the test modules (a
/// `#[cfg(..test..)]` line directly followed by `mod`, to the closing brace at
/// the start of a line; a `#[cfg(test)]` on a constant or a statement is kept).
/// A module behind `test-support` is one: helpers for the tests of other crates.
fn production(text: &str) -> String {
    let mut kept = String::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let is_test_cfg = line.starts_with("#[cfg(") && line.contains("test");
        // `#[cfg(test)]` then `mod`, with a `#[path = ".."]` line allowed between.
        let next_is_mod = lines.peek().is_some_and(|next| {
            next.starts_with("mod ") || next.starts_with("pub mod ") || next.starts_with("#[path")
        });
        if !(is_test_cfg && next_is_mod) {
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        let mut declaration = lines.next().unwrap_or_default();
        if declaration.starts_with("#[path") {
            declaration = lines.next().unwrap_or_default();
        }
        if declaration.trim_end().ends_with('{') {
            for inner in lines.by_ref() {
                if inner == "}" {
                    break;
                }
            }
        }
    }
    kept
}

/// The text of function `name`, from its signature to the closing brace at the
/// start of a line.
fn function<'a>(text: &'a str, name: &str) -> &'a str {
    let start = [
        "pub fn ",
        "pub fn ",
        "pub(super) fn ",
        "fn ",
        "async fn ",
        "pub async fn ",
    ]
    .iter()
    .flat_map(|prefix| {
        let signature = format!("{prefix}{name}(");
        text.match_indices(&signature)
            .filter(|(at, _)| *at == 0 || text.as_bytes()[at - 1] == b'\n')
            .map(|(at, _)| at)
            .collect::<Vec<_>>()
    })
    .min()
    .unwrap_or_else(|| panic!("function `{name}` not found: the guard list is stale"));
    let rest = &text[start..];
    let end = rest.find("\n}\n").map_or(rest.len(), |end| end + 3);
    &rest[..end]
}

/// What starts a git process that is not the lane builder.
const SPAWNS: [&str; 6] = [
    "git_cmd()",
    "async_git_cmd()",
    "project_git_cmd()",
    // Open: `Command::new("git".to_string())` is one too.
    "Command::new(\"git\"",
    "sync_cmd(\"git\"",
    "async_cmd(\"git\"",
];

/// The lines of `text` that start a plain git command without saying why.
fn plain_git(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        let spawns = SPAWNS.iter().any(|spawn| code.contains(spawn));
        if !spawns || code.starts_with("pub fn ") || code.starts_with("fn ") {
            continue;
        }
        let allowed = line.contains("lane-git-allow:")
            || (index > 0 && lines[index - 1].contains("lane-git-allow:"));
        if !allowed {
            found.push(format!("{}: {}", index + 1, code));
        }
    }
    found
}

/// How many spawn lines of `text` carry a `lane-git-allow:` explanation.
fn explained_git(text: &str) -> usize {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .iter()
        .enumerate()
        .filter(|(index, line)| {
            let code = line.trim_start();
            !code.starts_with("//")
                && SPAWNS.iter().any(|spawn| code.contains(spawn))
                && !code.starts_with("pub fn ")
                && !code.starts_with("fn ")
                && (line.contains("lane-git-allow:")
                    || (*index > 0 && lines[index - 1].contains("lane-git-allow:")))
        })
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

/// Spawns the line count cannot see (KT-2100): a call split over lines, a builder renamed
/// by `use … as`, or a builder taken as a value instead of called.
fn hidden_git(text: &str) -> Vec<String> {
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
    const BUILDERS: [&str; 5] = [
        "git_cmd",
        "async_git_cmd",
        "project_git_cmd",
        "sync_cmd",
        "async_cmd",
    ];
    // A rename spread over lines, or spaced out, read on the text with its spacing folded.
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for name in BUILDERS.iter().chain(&["Command"]) {
        let pattern = format!("{name} as ");
        let on_lines: usize = text
            .lines()
            .map(|line| line.matches(&pattern).count())
            .sum();
        if folded.matches(&pattern).count() > on_lines {
            found.push(format!("`{name}` renamed over lines"));
        }
    }
    let mut in_use = false;
    for (index, line) in text.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        // A `use` over several lines names builders without taking them as values.
        let use_line = in_use || code.starts_with("use ") || code.starts_with("pub use ");
        in_use = use_line && !code.contains(';');
        for name in BUILDERS.iter().chain(&["Command"]) {
            if code.contains(&format!("{name} as ")) {
                found.push(format!("{}: `{name}` renamed: {code}", index + 1));
            }
        }
        if use_line {
            continue;
        }
        for name in BUILDERS.iter().chain(&["Command::new"]) {
            for (at, _) in code.match_indices(name) {
                let after = &code[at + name.len()..];
                let defined = code[..at].ends_with("fn ");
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
    found
}

/// The lane builders, which pin git to the repository registered for the directory given.
const LANE_BUILDERS: [&str; 4] = [
    "git(",
    "async_git(",
    "git_or_refuse(",
    "git_keeping_owner_hooks(",
];

/// Whether the file imports `lane_git::git`, so that a bare `git(` is the lane builder.
fn imports_lane_git(text: &str) -> bool {
    let folded = text.split_whitespace().collect::<Vec<_>>().join(" ");
    folded.split("use ").skip(1).any(|statement| {
        let statement = &statement[..statement.find(';').unwrap_or(statement.len())];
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

/// The statements after the one ending at `text[from]` that act on the binding `name`, up
/// to the end of the block they are in.
fn later_uses<'a>(text: &'a str, from: usize, name: &str) -> Vec<&'a str> {
    let rest = &text[from..];
    let mut depth = 0i64;
    let mut end = rest.len();
    for (at, c) in rest.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    end = at;
                    break;
                }
            }
            _ => {}
        }
    }
    rest[..end]
        .split(';')
        .filter(|statement| {
            let squeezed: String = statement.split_whitespace().collect();
            squeezed.starts_with(&format!("{name}."))
        })
        .collect()
}

/// What re-points a git command at another repository or tree than its builder's.
const REPOINTS: [&str; 9] = [
    "\"-C\"",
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
    let squeeze = |part: &str| -> String {
        part.chars()
            .filter(|c| !c.is_whitespace() && *c != '&' && *c != '?')
            .collect()
    };
    let mut found = Vec::new();
    let imported = imports_lane_git(text);
    for builder in LANE_BUILDERS {
        for (at, _) in text.match_indices(builder) {
            let before = &text[..at];
            let qualified = before.ends_with("lane_git::")
                || builder != "git("
                || imported && !before.ends_with("::") && !before.ends_with('.');
            if !qualified || !starts_identifier(text, at) || before.ends_with("fn ") {
                continue;
            }
            let open = at + builder.len() - 1;
            let Some(pinned) = parenthesised(text, open) else {
                continue;
            };
            let end = text[at..].find(';').map_or(text.len(), |end| at + end);
            let mut statements = vec![&text[at..end]];
            // `let mut command = git(wt)?;` then `command.current_dir(..)`: the binding's
            // later statements are the command's too.
            let line_start = before.rfind('\n').map_or(0, |start| start + 1);
            let binding = before[line_start..].trim_start().strip_prefix("let ");
            if let Some(name) = binding.and_then(|binding| {
                let binding = binding.strip_prefix("mut ").unwrap_or(binding);
                let name: String = binding
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                (!name.is_empty()).then_some(name)
            }) {
                statements.extend(later_uses(text, end, &name));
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
    const STARTS: [&str; 5] = [
        "Command::new(",
        "sync_cmd(",
        "async_cmd(",
        "sync_cmd_with(",
        "async_cmd_with(",
    ];
    let lines: Vec<&str> = text.lines().collect();
    let mut count = 0;
    for (index, line) in lines.iter().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") || code.contains("fn ") {
            continue;
        }
        for start in STARTS {
            for (at, _) in code.match_indices(start) {
                if !starts_identifier(code, at) && !code[..at].ends_with("::") {
                    continue;
                }
                let after = code[at + start.len()..].trim_start();
                let after = if after.is_empty() {
                    lines.get(index + 1).map_or("", |next| next.trim_start())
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

/// Lines that start a shell on a script (`bash -lc "git …"` hides git from every count).
fn shell_scripts(text: &str) -> usize {
    const SHELLS: [&str; 9] = [
        "\"bash\", \"-lc\"",
        "\"bash\", \"-c\"",
        "\"sh\", \"-c\"",
        "\"zsh\", \"-c\"",
        "\"cmd\", \"/C\"",
        "Command::new(\"sh\")",
        "Command::new(\"bash\")",
        "_cmd(\"sh\"",
        "_cmd(\"bash\"",
    ];
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .filter(|line| SHELLS.iter().any(|shell| line.contains(shell)))
        .count()
}

/// Per file: spawns of a program named at run time, and shells started on a script. Each is
/// a claim a reviewer checks (it is not git, or its git is pinned): a new one moves this list.
const RUN_TIME_PROGRAMS_ALLOWED: &[(&str, usize, usize)] = &[
    ("acp.rs", 2, 0),
    ("agents/mod.rs", 0, 4),
    ("agents/runner.rs", 3, 3),
    ("api/git_ops.rs", 2, 0),
    ("api/mcps.rs", 1, 0),
    ("api/orchestration.rs", 1, 0),
    ("core/child_env.rs", 1, 0),
    ("core/dependency_updates.rs", 1, 0),
    ("core/quick_exec.rs", 1, 0),
    ("core/task_worker_env.rs", 1, 0),
    ("core/task_worker_lane_warm.rs", 1, 0),
    ("core/task_worker_sandbox.rs", 3, 0),
    ("core/trust_sandbox.rs", 1, 0),
    ("core/usage.rs", 1, 0),
    ("workflows/api_call_executor.rs", 1, 0),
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
    ("api/workflows.rs", 1),
    ("core/commit_hooks.rs", 2),
    ("core/docs_write_filter.rs", 1),
    ("core/git_global_config.rs", 5),
    ("core/integration_seed.rs", 1),
    ("core/lane_git.rs", 8),
    ("core/lane_git_snapshot.rs", 4),
    ("core/repository_bundles.rs", 2),
    ("core/worktree.rs", 2),
    ("workflows/gate_checkpoint.rs", 1),
    ("workflows/workspace.rs", 1),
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

#[test]
fn the_guard_sees_split_renamed_valued_and_unpinned_commands() {
    let split = "fn a() {\n    let c = crate::core::cmd::git_cmd(\n    );\n    Command::new(\n        \"git\",\n    );\n}\n";
    assert_eq!(hidden_git(split).len(), 2, "{:?}", hidden_git(split));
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
    let lists: [(&str, &[&str]); 6] = [
        // KT-2280 — the project's place in its repository is read in the worktree.
        (
            "core/docs_write_filter.rs",
            &["document_paths", "project_prefix"],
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

/// The name a function signature line declares (`pub(crate)`, `async`, generic or indented).
fn declared_name(line: &str) -> Option<&str> {
    let mut rest = line.trim_start();
    if let Some(scoped) = rest.strip_prefix("pub(") {
        rest = scoped.split_once(") ")?.1;
    } else if let Some(public) = rest.strip_prefix("pub ") {
        rest = public;
    }
    for qualifier in ["const ", "async ", "unsafe "] {
        rest = rest.strip_prefix(qualifier).unwrap_or(rest);
    }
    let rest = rest.strip_prefix("fn ")?;
    let name = &rest[..rest.find(['(', '<'])?];
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(name)
}

/// The functions of `text` that start a plain git command, explained or not.
fn plain_git_helpers(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let Some(name) = declared_name(line) else {
            continue;
        };
        // Its text, to the closing brace at its own indentation; a one-line body or a
        // declaration is that line.
        let indent = &line[..line.len() - line.trim_start().len()];
        let rest = &text[start..];
        let end = if line.trim_end().ends_with([';', '}']) {
            line.len()
        } else {
            let close = format!("\n{indent}}}\n");
            rest.find(&close)
                .map_or(rest.len(), |end| end + close.len())
        };
        let body = &rest[..end];
        if !plain_git(body).is_empty() || explained_git(body) > 0 {
            names.push(name);
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}

/// The `helpers` that the code of `body` (its comments left out) calls.
fn called<'a>(body: &str, helpers: &[&'a str]) -> Vec<&'a str> {
    let code: String = body
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    helpers
        .iter()
        .copied()
        .filter(|name| {
            code.match_indices(&format!("{name}(")).any(|(at, _)| {
                let before = &code[..at];
                starts_identifier(&code, at) && !before.ends_with('.') && !before.ends_with("fn ")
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
}
