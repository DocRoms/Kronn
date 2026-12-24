use super::*;

fn put(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn git(root: &Path, args: &[&str]) {
    let status = crate::core::cmd::git_cmd()
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository whose history is `subjects`, oldest first.
fn repo(subjects: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    for subject in subjects {
        git(
            dir.path(),
            &["commit", "-q", "--allow-empty", "-m", subject],
        );
    }
    dir
}

fn repeated(subject: &'static str, times: usize) -> Vec<&'static str> {
    std::iter::repeat_n(subject, times).collect()
}

fn log(subjects: &[&str]) -> String {
    subjects
        .iter()
        .enumerate()
        .map(|(i, s)| format!("\u{1e}sha{i:04}\u{1f}{s}\u{1f}\u{1f}\n"))
        .collect()
}

#[test]
fn subjects_are_read_by_shape() {
    let cases = [
        (
            "feat(seo) ajoute le sitemap",
            Form::ScopedPlain,
            Some("feat"),
            Some("seo"),
        ),
        (
            "fix(a11y): corrige le focus",
            Form::ScopedColon,
            Some("fix"),
            Some("a11y"),
        ),
        ("docs: update readme", Form::BareColon, Some("docs"), None),
        ("update readme", Form::Free, None, None),
        ("Fix the thing", Form::Free, None, None),
        (
            "feat(x)!: drop v1",
            Form::ScopedColon,
            Some("feat"),
            Some("x"),
        ),
        ("wip", Form::Free, None, None),
    ];
    for (subject, form, kind, scope) in cases {
        let parsed = parse_subject(subject);
        assert_eq!(parsed.form, form, "{subject}");
        assert_eq!(parsed.kind.as_deref(), kind, "{subject}");
        assert_eq!(parsed.scope.as_deref(), scope, "{subject}");
    }
}

#[test]
fn ticket_keys_are_found_leading_or_after_the_type() {
    let leading = parse_subject("EW-1234 feat(cms) add a block");
    assert_eq!(leading.ticket, Some(("EW".into(), true)));
    assert_eq!(leading.form, Form::ScopedPlain);
    let bracketed = parse_subject("[DD-77] fix: crash");
    assert_eq!(bracketed.ticket, Some(("DD".into(), true)));
    let after = parse_subject("feat(Cms):EW-1234 add a block");
    assert_eq!(after.ticket, Some(("EW".into(), false)));
    assert_eq!(after.form, Form::ScopedColon);
    assert_eq!(parse_subject("fix: no ticket here").ticket, None);
    assert_eq!(parse_subject("UTF-8 handling").ticket, None);
}

#[test]
fn a_french_history_without_colons_is_reported_as_such() {
    // docroms: the history uses `type(scope) subject`, French, no colon; the
    // agent wrote Conventional Commits with the colon.
    let mut subjects = repeated("feat(seo) ajoute le sitemap de la page", 8);
    subjects.extend(repeated("fix(a11y) corrige le focus du menu", 6));
    subjects.push("fix(a11y): corrige un lien");
    subjects.push("Merge branch 'main' into feature");
    let facts = CommitFacts::from_log(&log(&subjects));
    assert_eq!(facts.scoped_plain, 14);
    assert_eq!(facts.scoped_colon, 1);
    assert_eq!(facts.merges, 1);
    assert_eq!(facts.analysed(), 15);
    assert_eq!(facts.dominant_form(), Some(Form::ScopedPlain));
    assert_eq!(facts.types[0], ("feat".to_string(), 8));
    assert_eq!(facts.scopes[0], ("seo".to_string(), 8));
    let block = facts.render_block("docs/workflow/commits.md");
    assert!(
        block.contains("`type(scope) subject` — NO colon: 14 of 15 (93%)"),
        "{block}"
    );
    assert!(
        block.contains("`type(scope): subject` — with colon: 1 of 15 (6%)"),
        "{block}"
    );
    assert!(
        block.contains("written in 1 subject(s), absent in 14"),
        "{block}"
    );
    assert!(block.contains("mostly French"), "{block}");
    assert!(block.contains("[src: commit: sha0000]"), "{block}");
    assert!(block.contains("Ticket keys: none seen"), "{block}");
    assert!(
        block.contains("Rules for `docs/workflow/commits.md`"),
        "{block}"
    );
}

#[test]
fn ticket_prefixes_and_their_place_are_counted() {
    let mut subjects = repeated("feat(Cms):EW-1234 add a block", 7);
    subjects.extend(repeated("fix(Api):DD-9 handle the timeout", 4));
    let facts = CommitFacts::from_log(&log(&subjects));
    assert_eq!(facts.tickets.len(), 2);
    assert_eq!(facts.tickets[0].prefix, "EW");
    assert_eq!(facts.tickets[0].after_type, 7);
    let block = facts.render_block("docs/workflow/commits.md");
    assert!(
        block.contains("`EW-<number>` on 7 (after the type)"),
        "{block}"
    );
    assert!(
        block.contains("`DD-<number>` on 4 (after the type)"),
        "{block}"
    );
    assert!(block.contains("mostly English"), "{block}");
}

#[test]
fn a_short_history_establishes_no_pattern() {
    let facts = CommitFacts::from_log(&log(&["feat: a", "fix: b"]));
    let block = facts.render_block("docs/workflow/commits.md");
    assert!(block.contains("no pattern can be observed"), "{block}");
    assert!(
        block.contains("Not formalized — ask before assuming."),
        "{block}"
    );
    assert!(!block.contains("Subject shape observed"), "{block}");
}

#[test]
fn an_opt_in_commit_target_is_not_enforcement() {
    // Node service: `make commit` -> nicommitizen.sh, with Commitizen in package.json;
    // nothing forces it, yet the doc said it enforces every commit.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "Makefile",
        "test:\n\tphpunit\n\ncommit:\n\t@./nicommitizen.sh\n",
    );
    put(dir.path(), "nicommitizen.sh", "#!/bin/sh\necho types\n");
    put(
        dir.path(),
        "package.json",
        "{\n  \"devDependencies\": {\n    \"commitizen\": \"4\"\n  }\n}\n",
    );
    let tools = detect_tooling(dir.path());
    let cz = tools.iter().find(|t| t.name == "commitizen").unwrap();
    assert_eq!(cz.enforcement, Enforcement::OptIn);
    assert_eq!(cz.evidence, vec!["package.json:3".to_string()]);
    let make = tools
        .iter()
        .find(|t| t.name.starts_with("Makefile target"))
        .unwrap();
    assert_eq!(make.enforcement, Enforcement::OptIn);
    assert!(make.name.contains("make commit"));
    assert!(make.evidence.contains(&"Makefile:4".to_string()));
    assert!(make.evidence.contains(&"nicommitizen.sh:1".to_string()));
    assert!(!tools
        .iter()
        .any(|t| matches!(t.enforcement, Enforcement::Enforced(_))));

    let mut facts = CommitFacts::from_log(&log(&["feat(a) x"; 12]));
    facts.tooling = tools;
    let block = facts.render_block("docs/workflow/commits.md");
    assert!(
        block.contains("opt-in, run by hand — nothing enforces it"),
        "{block}"
    );
    assert!(!block.contains("ENFORCED —"), "{block}");
    assert!(block.contains("[src: file: nicommitizen.sh:1]"), "{block}");
    assert!(
        block.contains("Read every tool file listed above"),
        "{block}"
    );
}

#[test]
fn a_commit_msg_hook_running_commitlint_is_a_local_hook_never_enforcement() {
    // KT-1387 round 6: a hook of the repository runs only where a developer
    // installed it, whatever its script says.
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "commitlint.config.js", "module.exports = {};\n");
    put(
        dir.path(),
        ".husky/commit-msg",
        "#!/bin/sh\nnpx --no -- commitlint --edit \"$1\"\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].name, "commitlint");
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
    assert!(
        tools[0]
            .note
            .as_deref()
            .is_some_and(|n| n.contains("local hook (not enforced)")),
        "{tools:?}"
    );
    assert!(tools[0]
        .evidence
        .contains(&".husky/commit-msg:2".to_string()));
    let facts = CommitFacts {
        tooling: tools,
        ..CommitFacts::default()
    };
    let block = facts.render_block("c.md");
    assert!(!block.contains("ENFORCED —"), "{block}");
    assert!(block.contains("local hook (not enforced)"), "{block}");
    assert!(block.contains("checked in CI"), "{block}");
}

#[test]
fn a_config_nothing_runs_is_not_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), ".commitlintrc.json", "{}\n");
    // An empty hook enforces nothing.
    put(dir.path(), ".husky/commit-msg", "#!/bin/sh\n# todo\n");
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
    let facts = CommitFacts {
        tooling: tools,
        ..CommitFacts::default()
    };
    assert!(facts.render_block("c.md").contains("not enforced"));
}

#[test]
fn a_commit_checker_action_is_enforcement_and_an_unrecognised_hook_is_only_configured() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/pr.yml",
        "name: pr\njobs:\n  lint:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: wagoid/commitlint-github-action@v6\n",
    );
    put(
        dir.path(),
        ".githooks/commit-msg",
        "#!/bin/sh\ngrep -qE '^(feat|fix)' \"$1\"\n",
    );
    let tools = detect_tooling(dir.path());
    // The dedicated commit-message action names the tool and enforces it.
    assert_eq!(enforced(dir.path()), vec!["commitlint".to_string()]);
    let ci = tools.iter().find(|t| t.name == "commitlint").unwrap();
    assert_eq!(
        ci.enforcement,
        Enforcement::Enforced(".github/workflows/pr.yml:6".into())
    );
    // A hook is listed as a local hook, never called enforcement.
    let hook = tools.iter().find(|t| t.name == "commit-msg hook").unwrap();
    assert_eq!(hook.enforcement, Enforcement::ConfiguredOnly);
    assert_eq!(hook.evidence, vec![".githooks/commit-msg:2".to_string()]);
    assert!(hook
        .note
        .as_deref()
        .is_some_and(|n| n.contains("local hook (not enforced)")));
}

#[test]
fn a_tool_named_only_in_a_ci_comment_is_not_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/ci.yml",
        "name: CI\n# TODO: add commitlint in a future iteration\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo tests\n",
    );
    assert!(detect_tooling(dir.path()).is_empty());

    // Neither a trailing comment, a label nor an echo runs it.
    put(
        dir.path(),
        ".github/workflows/lint.yml",
        "name: commitlint reminder\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - name: Run commitlint\n        run: make lint # commitlint comes later\n      - run: echo \"commitlint is not wired yet\"\n",
    );
    assert!(detect_tooling(dir.path()).is_empty());

    // With the same config file present, the tool is configured, not enforced.
    put(dir.path(), "commitlint.config.js", "module.exports = {};\n");
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
}

#[test]
fn an_install_step_or_an_env_key_does_not_run_the_checker() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "commitlint.config.js", "module.exports = {};\n");
    for (body, why) in [
        (
            "jobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npm install --save-dev @commitlint/cli\n",
            "install",
        ),
        ("steps:\n  - run: yarn add -D @commitlint/cli\n", "yarn add"),
        ("steps:\n  - run: pip install commitizen gitlint\n", "pip"),
        (
            "jobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make lint\n        env:\n          COMMITLINT_DISABLED: true\n",
            "env key",
        ),
        ("steps:\n  - run: npm ci && echo commitlint\n", "echo"),
        (
            "steps:\n  - uses: actions/checkout@v4\n    with:\n      commitlint-config: commitlint.config.js\n",
            "action input",
        ),
        (
            "steps:\n  - run: gitlint install-hook\n",
            "gitlint install-hook",
        ),
        ("steps:\n  - run: cz commit\n", "cz commit"),
    ] {
        put(dir.path(), ".github/workflows/ci.yml", body);
        let tools = detect_tooling(dir.path());
        assert_eq!(tools.len(), 1, "{why}: {tools:?}");
        assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly, "{why}");
    }
    // A hook that only installs the tool checks nothing either.
    let hooked = tempfile::tempdir().unwrap();
    put(
        hooked.path(),
        ".husky/commit-msg",
        "#!/bin/sh\nnpm install --save-dev @commitlint/cli\n",
    );
    assert!(detect_tooling(hooked.path()).is_empty());
}

/// Whether a shell text, run by a shell that stops at the first failing command
/// (a CI `run:` step), runs a checker, with the given scripts.
fn runs(command: &str, scripts: &[(&str, &str)]) -> Option<Option<&'static str>> {
    runs_with(command, scripts, true)
}

/// The same, for a shell without errexit (`sh -c`, an `npm run` script).
fn runs_plain(command: &str) -> Option<Option<&'static str>> {
    runs_with(command, &[], false)
}

fn runs_with(
    command: &str,
    scripts: &[(&str, &str)],
    errexit: bool,
) -> Option<Option<&'static str>> {
    let scripts: Scripts = scripts
        .iter()
        .map(|(name, body)| (name.to_string(), body.to_string()))
        .collect();
    script_checker(&shell_commands(command, 1), &scripts, 0, errexit)
}

#[test]
fn a_live_line_that_runs_the_checker_is_enforcement_in_every_form() {
    for (command, tool) in [
        ("npx commitlint --edit $1", "commitlint"),
        ("npx --no -- commitlint --edit \"$1\"", "commitlint"),
        ("yarn commitlint --from origin/main", "commitlint"),
        ("pnpm exec commitlint --edit", "commitlint"),
        ("npm exec -- commitlint --edit", "commitlint"),
        ("node_modules/.bin/commitlint --edit", "commitlint"),
        ("npm ci && npx commitlint --from main", "commitlint"),
        ("CI=1 commitlint --last", "commitlint"),
        ("cz check --rev-range origin/main..HEAD", "commitizen"),
        (
            "python -m commitizen check --commit-msg-file $1",
            "commitizen",
        ),
        ("gitlint --commits origin/main..HEAD", "gitlint"),
        ("sh -c 'npx commitlint --edit'", "commitlint"),
        ("echo checking; npx commitlint --from HEAD~1", "commitlint"),
        ("npx commitlint --edit \"$1\" 2>&1", "commitlint"),
        ("npx commitlint --edit \"$1\" &> /dev/null", "commitlint"),
        (
            "npm ci && npx commitlint --edit \"$1\" && echo ok",
            "commitlint",
        ),
    ] {
        assert_eq!(runs(command, &[]), Some(Some(tool)), "{command}");
    }
    for command in [
        "npm install --save-dev @commitlint/cli",
        "npm run build",
        "echo commitlint",
        "COMMITLINT_DISABLED: true",
        "cz commit",
        "pip install gitlint",
        "make lint",
        // KT-1387 round 3: only the executed program counts.
        "echo 'example; commitlint --edit message'",
        "echo \"npx commitlint\" && true",
        "printf 'commitlint --edit' > note",
        "npx commitlint --help",
        "commitlint --version",
        "npx commitlint --print-config",
        "command -v commitlint",
        "which commitlint",
        "cat commitlint.config.js",
        "rm node_modules/.bin/commitlint",
        "x=$(npx commitlint --edit)",
        "echo `npx commitlint`",
        "npm run commitlint",
    ] {
        assert_eq!(runs(command, &[]), None, "{command}");
    }
}

#[test]
fn a_package_script_counts_only_when_its_own_command_runs_the_checker() {
    let real = [("commitlint", "commitlint --from HEAD~1")];
    let echoes = [("commitlint", "echo checker is not configured")];
    for command in [
        "npm run commitlint",
        "npm run-script commitlint",
        "yarn commitlint",
        "yarn run commitlint",
        "pnpm run commitlint",
    ] {
        assert_eq!(runs(command, &real), Some(Some("commitlint")), "{command}");
        assert_eq!(runs(command, &echoes), None, "{command}");
    }
    // A script under another name, calling the tool, counts as well.
    assert_eq!(
        runs(
            "npm run lint:commit",
            &[("lint:commit", "npx commitlint --edit")]
        ),
        Some(Some("commitlint"))
    );
    // One level only: a script that calls another script is not followed.
    assert_eq!(
        runs(
            "npm run a",
            &[("a", "npm run commitlint"), ("commitlint", "commitlint")]
        ),
        None
    );
    // A script the package does not define cannot be resolved.
    assert_eq!(runs("npm run commitlint", &[("test", "jest")]), None);
    assert_eq!(runs("npm run commitlint", &[]), None);
    // A script that only echoes a command in a string.
    assert_eq!(
        runs("npm run c", &[("c", "echo 'commitlint --edit'")]),
        None
    );
}

fn ci_tool(body: &str, package: Option<&str>) -> Vec<Tool> {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), ".github/workflows/ci.yml", body);
    if let Some(package) = package {
        put(dir.path(), "package.json", package);
    }
    detect_tooling(dir.path())
}

#[test]
fn the_reviewers_adversarial_ci_and_hook_cases_are_never_enforced() {
    for (why, body) in [
        (
            "quoted semicolon echo",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo 'example; commitlint --edit message'\n",
        ),
        (
            "--help",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --help\n",
        ),
        (
            "env block example",
            "env:\n  DOCUMENTATION_EXAMPLE: |\n    npx commitlint --edit message\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo tests\n",
        ),
        (
            "env entry",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    env:\n      HOOK: npx commitlint\n    steps:\n      - run: make lint\n",
        ),
        (
            "run example inside an env block scalar",
            "env:\n  EXAMPLE: |\n    run: npx commitlint --edit\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make lint\n",
        ),
        (
            "name label",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - name: npx commitlint --edit\n        run: make lint\n",
        ),
        (
            "heredoc body",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          cat <<EOF\n          npx commitlint --edit\n          EOF\n",
        ),
    ] {
        let tools = ci_tool(body, None);
        assert!(tools.is_empty(), "{why}: {tools:?}");
    }

    // The same words with the checker configured: configured, never enforced.
    let configured = tempfile::tempdir().unwrap();
    put(
        configured.path(),
        "commitlint.config.js",
        "module.exports = {};\n",
    );
    put(
        configured.path(),
        ".github/workflows/ci.yml",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo 'example; commitlint --edit message'\n      - run: npx commitlint --help\n",
    );
    put(
        configured.path(),
        ".husky/commit-msg",
        "#!/bin/sh\necho 'example; commitlint --edit message'\n",
    );
    let tools = detect_tooling(configured.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
}

#[test]
fn an_npm_script_that_only_echoes_is_configured_and_one_that_runs_is_enforced() {
    let ci =
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npm run commitlint\n";
    let echoes = ci_tool(
        ci,
        Some(r#"{"scripts":{"commitlint":"echo checker is not configured"}}"#),
    );
    // Named in package.json, run by nothing real: configured, not enforced.
    assert_eq!(echoes.len(), 1, "{echoes:?}");
    assert_eq!(echoes[0].enforcement, Enforcement::ConfiguredOnly);
    let runs = ci_tool(
        ci,
        Some(
            r#"{"scripts":{"commitlint":"commitlint --from HEAD~1"},"devDependencies":{"@commitlint/cli":"^19"}}"#,
        ),
    );
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(
        runs[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:5".into())
    );
}

#[test]
fn real_multi_line_and_list_ci_commands_are_enforcement_at_their_line() {
    // GitHub block scalar: the line of the command itself.
    let block = ci_tool(
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          echo Checking\n          npx commitlint --from HEAD~1\n",
        None,
    );
    assert_eq!(
        block[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:7".into())
    );
    // GitLab list under `script:`, indented or at the key's own column: found
    // at its line, but a CI system other than GitHub Actions is never proof.
    for list in [
        "lint:\n  script:\n    - echo go\n    - npx commitlint --from HEAD~1\n",
        "lint:\n  script:\n  - echo go\n  - npx commitlint --from HEAD~1\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".gitlab-ci.yml", list);
        let tools = detect_tooling(dir.path());
        assert_eq!(tools.len(), 1, "{list}: {tools:?}");
        assert_eq!(tools[0].name, "CI commit-message check");
        assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
        assert_eq!(tools[0].evidence, vec![".gitlab-ci.yml:4".to_string()]);
    }
    // Jenkins `sh` steps, single and triple quoted, are found at their line but
    // sit inside Groovy (`try`, `catchError`, `returnStatus`) that is not read:
    // listed, never proof.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "Jenkinsfile",
        "pipeline {\n  stages {\n    stage('x') {\n      steps {\n        // sh 'npx commitlint'\n        sh 'echo hi'\n        sh \"\"\"\n          npx commitlint --from HEAD~1\n        \"\"\"\n      }\n    }\n  }\n}\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].name, "CI commit-message check");
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
    assert_eq!(tools[0].evidence, vec!["Jenkinsfile:8".to_string()]);
}

#[test]
fn a_shell_text_is_split_like_a_shell_would() {
    let cmds = shell_commands(
        "#!/bin/sh\ncat <<'EOF'\nnpx commitlint\nEOF\necho \"a\\\nb\" ; ls \\\n -l\nx=$(date; npx commitlint)\nnpx commitlint\n",
        1,
    );
    let words: Vec<(usize, Vec<&str>)> = cmds
        .iter()
        .map(|c| (c.line, c.words.iter().map(String::as_str).collect()))
        .collect();
    assert_eq!(words[0], (2, vec!["cat"]));
    assert_eq!(words[1], (5, vec!["echo", "ab"]));
    assert_eq!(words[2], (6, vec!["ls", "-l"]));
    assert!(words.iter().any(|(_, w)| w[0] == "ls"), "{words:?}");
    // The substitution is one doubtful command; the last line is its own.
    assert!(cmds.iter().any(|c| c.doubtful));
    let last = cmds.last().unwrap();
    assert_eq!(last.words, ["npx", "commitlint"]);
    assert_eq!(last.line, 9, "{words:?}");
}

#[test]
fn a_ci_action_for_commit_messages_is_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/ci.yml",
        "steps:\n  - uses: wagoid/commitlint-github-action@v6\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].name, "commitlint");
    assert_eq!(
        tools[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:2".into())
    );
}

#[test]
fn a_ci_step_that_runs_commitlint_is_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/ci.yml",
        "name: CI\njobs:\n  lint:\n    runs-on: ubuntu-latest\n    steps:\n      # commit messages\n      - run: npx commitlint --from origin/main\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].name, "commitlint");
    assert_eq!(
        tools[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:7".into())
    );
}

#[test]
fn a_hook_that_only_mentions_the_tool_is_not_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".husky/commit-msg",
        "#!/bin/sh\n# commitlint is not installed; this hook only reminds us\necho Please review your commit message\n",
    );
    assert!(detect_tooling(dir.path()).is_empty());

    // The husky v8 loader line alone checks nothing either.
    put(
        dir.path(),
        ".husky/commit-msg",
        "#!/bin/sh\n. \"$(dirname \"$0\")/_/husky.sh\"\n",
    );
    assert!(detect_tooling(dir.path()).is_empty());

    // Behind the loader, a real run names the tool and points at its line, as a
    // local hook: configured, not enforced.
    put(
        dir.path(),
        ".husky/commit-msg",
        "#!/bin/sh\n. \"$(dirname \"$0\")/_/husky.sh\"\n\nnpx --no-install commitlint --edit \"$1\"\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].name, "commitlint");
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
    assert!(tools[0]
        .evidence
        .contains(&".husky/commit-msg:4".to_string()));
}

#[test]
fn a_lefthook_or_pre_commit_comment_is_not_enforcement() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "lefthook.yml",
        "commit-msg:\n  # commands:\n  #   lint: commitlint --edit\n",
    );
    put(
        dir.path(),
        ".pre-commit-config.yaml",
        "# add gitlint at the commit-msg stage someday\nrepos: []\n",
    );
    assert!(detect_tooling(dir.path()).is_empty());
}

#[test]
fn lefthook_and_pre_commit_commit_msg_stages_are_hooks() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "lefthook.yml",
        "pre-commit:\n  commands:\n    lint:\n      run: make lint\ncommit-msg:\n  commands:\n    lint:\n      run: npx commitlint --edit {1}\n",
    );
    let tools = detect_tooling(dir.path());
    let commitlint = tools.iter().find(|t| t.name == "commitlint").unwrap();
    assert_eq!(commitlint.enforcement, Enforcement::ConfiguredOnly);
    assert!(commitlint.evidence.contains(&"lefthook.yml:5".to_string()));
    assert!(commitlint
        .note
        .as_deref()
        .is_some_and(|n| n.contains("local hook (not enforced)")));
    // A lefthook with no commit-msg block enforces nothing.
    let none = tempfile::tempdir().unwrap();
    put(
        none.path(),
        "lefthook.yml",
        "pre-commit:\n  commands:\n    x:\n      run: commitlint\n",
    );
    assert!(detect_tooling(none.path()).is_empty());
}

#[test]
fn no_tooling_is_said_so() {
    let dir = tempfile::tempdir().unwrap();
    assert!(detect_tooling(dir.path()).is_empty());
    let block = CommitFacts::default().render_block("docs/workflow/commits.md");
    assert!(block.contains("- none (no commitizen"), "{block}");
}

#[test]
fn the_facts_come_from_the_real_git_history() {
    let mut subjects: Vec<String> = (0..11)
        .map(|i| format!("feat(web) ajoute la page {i}"))
        .collect();
    subjects.push("fix(web): corrige la page".into());
    let refs: Vec<&str> = subjects.iter().map(String::as_str).collect();
    let dir = repo(&refs);
    git(
        dir.path(),
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-s",
            "-m",
            "feat(web) ajoute la signature",
        ],
    );
    put(dir.path(), "Makefile", "commit:\n\t./cz.sh\n");
    let facts = CommitFacts::detect(dir.path());
    assert_eq!(facts.scoped_plain, 12);
    assert_eq!(facts.scoped_colon, 1);
    assert_eq!(facts.signed_off, 1);
    assert_eq!(facts.co_authored, 0);
    assert_eq!(facts.examples.len(), 3);
    assert!(facts.examples.iter().all(|(sha, _)| !sha.is_empty()));
    assert_eq!(facts.tooling.len(), 1);
    let block = facts.render_block("docs/workflow/commits.md");
    assert!(block.contains("`Signed-off-by` on 1 of 13"), "{block}");
    assert!(block.contains("`Co-authored-by` on 0 of 13"), "{block}");
}

#[test]
fn a_directory_that_is_not_a_repository_has_no_history() {
    // git looks for a repository in every parent folder, and a lane's temp folder lies
    // inside the project's own checkout (`target/<lane>/.kronn-tmp`), where a plain temp
    // folder is a sub-folder of that checkout. So the folder is put inside a repository
    // with history on purpose, and a `.git` that names no repository makes it no
    // repository, wherever the temp folder is.
    let scratch = repo(&["feat: a commit the folder must never see"]);
    let dir = scratch.path().join("no-repository");
    std::fs::create_dir(&dir).unwrap();
    let gone = scratch.path().join("gone");
    std::fs::write(dir.join(".git"), format!("gitdir: {}\n", gone.display())).unwrap();
    let facts = CommitFacts::detect(&dir);
    assert_eq!(facts.analysed(), 0);
    assert!(facts
        .render_block("docs/workflow/commits.md")
        .contains("no pattern can be observed"));
}

/// The tools reported as ENFORCED, by name.
fn enforced(dir: &Path) -> Vec<String> {
    detect_tooling(dir)
        .into_iter()
        .filter(|t| matches!(t.enforcement, Enforcement::Enforced(_)))
        .map(|t| t.name)
        .collect()
}

#[test]
fn a_hook_that_runs_no_checker_is_configured_never_enforced() {
    // The reviewer's context fixtures: `--help`, a wrapped echo, a `cat`.
    for body in [
        "#!/bin/sh\nnpx commitlint --help\n",
        "#!/bin/sh\nsh -c 'echo Reminder only'\n",
        "#!/bin/sh\ncat README.md\n",
        "#!/bin/sh\n./scripts/notify.sh \"$1\"\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "README.md", "Reminder only.\n");
        put(dir.path(), ".husky/commit-msg", body);
        assert!(enforced(dir.path()).is_empty(), "{body}");
        let facts = CommitFacts {
            tooling: detect_tooling(dir.path()),
            ..CommitFacts::default()
        };
        let block = facts.render_block("c.md");
        assert!(!block.contains("ENFORCED —"), "{body}\n{block}");
    }
    // A lefthook `commit-msg` command that runs no checker.
    let lefthook = tempfile::tempdir().unwrap();
    put(
        lefthook.path(),
        "lefthook.yml",
        "commit-msg:\n  commands:\n    notify:\n      run: ./scripts/notify.sh {1}\n    help:\n      run: npx commitlint --help\n",
    );
    assert!(enforced(lefthook.path()).is_empty());
    // A hook that really runs the checker is still only a local hook.
    for body in [
        "#!/bin/sh\nnpx commitlint --edit message\n",
        "#!/bin/sh\n. \"$(dirname \"$0\")/_/husky.sh\"\nnpx --no -- commitlint --edit \"$1\"\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".husky/commit-msg", body);
        assert!(enforced(dir.path()).is_empty(), "{body}");
        let tools = detect_tooling(dir.path());
        assert_eq!(tools.len(), 1, "{body}: {tools:?}");
        assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly, "{body}");
    }
}

#[test]
fn a_command_key_under_env_with_or_variables_is_not_a_command() {
    let cases = [
        // The reviewer's fixture: `run` is an environment variable.
        "name: CI\non: push\nenv:\n  run: npx commitlint --edit message\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo tests\n",
        "jobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n        env:\n          run: npx commitlint --edit message\n        run: echo tests\n",
        "jobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n        with:\n          script: npx commitlint --edit message\n",
        "variables:\n  script: npx commitlint --edit message\nbuild:\n  script:\n    - make build\n",
        "jobs:\n  test:\n    runs-on: ubuntu-latest\n    env:\n      script:\n        - npx commitlint --edit message\n    steps:\n      - run: make test\n",
        "jobs:\n  test:\n    runs-on: ubuntu-latest\n    env:\n      run: |\n        npx commitlint --edit message\n    steps:\n      - run: make test\n",
    ];
    for (index, body) in cases.iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".github/workflows/ci.yml", body);
        assert!(enforced(dir.path()).is_empty(), "case {index}:\n{body}");
        assert!(detect_tooling(dir.path()).is_empty(), "case {index}");
    }
    // The same command under a real step is enforcement.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/ci.yml",
        "env:\n  CI: true\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - name: lint\n        env:\n          FORCE_COLOR: 1\n        run: npx commitlint --from HEAD~1\n",
    );
    assert_eq!(
        detect_tooling(dir.path())[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:10".into())
    );
}

#[test]
fn a_step_switched_off_is_not_enforcement() {
    for body in [
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - if: false\n        run: npx commitlint --from HEAD~1\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - if: ${{ false }}\n        run: npx commitlint --from HEAD~1\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        if: \"false\"\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - name: x\n        if: false # temporarily\n        run: |\n          npx commitlint --from HEAD~1\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    if: false\n    steps:\n      - run: npx commitlint --from HEAD~1\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - if: false\n        uses: wagoid/commitlint-github-action@v6\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".github/workflows/ci.yml", body);
        assert!(enforced(dir.path()).is_empty(), "{body}");
    }
    // A condition that can be true, or a neighbour step switched off, changes
    // nothing for a live step.
    for body in [
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - if: github.event_name == 'pull_request'\n        run: npx commitlint --from HEAD~1\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - if: false\n        run: echo skipped\n      - run: npx commitlint --from HEAD~1\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n      - if: false\n        run: echo skipped\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".github/workflows/ci.yml", body);
        assert_eq!(enforced(dir.path()), vec!["commitlint".to_string()], "{body}");
    }
    // A lefthook command that is skipped.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "lefthook.yml",
        "commit-msg:\n  commands:\n    lint:\n      skip: true\n      run: npx commitlint --edit {1}\n",
    );
    assert!(enforced(dir.path()).is_empty());
}

/// A project directory next to an `outside` one holding what must never be read.
fn jailed_project() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let outer = tempfile::tempdir().unwrap();
    let project = outer.path().join("project");
    let outside = outer.path().join("outside");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(&outside).unwrap();
    (outer, project, outside)
}

#[cfg(unix)] // creates symlinks through std::os::unix; makes hard links and reads unix inode metadata
#[test]
fn a_makefile_that_links_out_of_the_project_puts_nothing_in_the_facts() {
    use std::os::unix::fs::symlink;
    let (_outer, project, outside) = jailed_project();
    let body = "commit:\n\techo OUTSIDE_RECIPE_REVIEW_SENTINEL\n";
    fs::write(outside.join("outside.mk"), body).unwrap();
    symlink(outside.join("outside.mk"), project.join("Makefile")).unwrap();
    let facts = CommitFacts::detect(&project);
    assert!(facts.tooling.is_empty(), "{:?}", facts.tooling);
    assert!(!facts
        .render_block("c.md")
        .contains("OUTSIDE_RECIPE_REVIEW_SENTINEL"));

    // The same file as a hard link, in the root and one level down.
    let (_outer2, project2, outside2) = jailed_project();
    fs::write(outside2.join("outside.mk"), body).unwrap();
    fs::create_dir_all(project2.join("sub")).unwrap();
    for name in ["Makefile", "sub/Makefile"] {
        if fs::hard_link(outside2.join("outside.mk"), project2.join(name)).is_err() {
            return;
        }
    }
    let facts = CommitFacts::detect(&project2);
    assert!(facts.tooling.is_empty(), "{:?}", facts.tooling);
    assert!(!facts
        .render_block("c.md")
        .contains("OUTSIDE_RECIPE_REVIEW_SENTINEL"));
}

#[cfg(unix)] // creates symlinks through std::os::unix; makes hard links and reads unix inode metadata
#[test]
fn no_file_read_by_the_facts_follows_a_link_out_of_the_project() {
    use std::os::unix::fs::symlink;
    let (_outer, project, outside) = jailed_project();
    let hook = "#!/bin/sh\nnpx commitlint --edit \"$1\"\n";
    let ci = "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n";
    let lefthook = "commit-msg:\n  commands:\n    l:\n      run: npx commitlint --edit {1}\n";
    for (name, body) in [
        ("hook", hook),
        ("ci.yml", ci),
        ("lefthook.yml", lefthook),
        (
            "package.json",
            "{\"devDependencies\": {\"commitizen\": \"1\"}}",
        ),
        (
            "pre-commit.yaml",
            "repos:\n  - hooks:\n      - id: gitlint\n        stages: [commit-msg]\n",
        ),
        ("pyproject.toml", "[tool.commitizen]\n"),
        ("Jenkinsfile", "sh 'npx commitlint --edit'\n"),
        ("commitlint.config.js", "module.exports = {};\n"),
    ] {
        fs::write(outside.join(name), body).unwrap();
    }
    fs::create_dir_all(project.join(".husky")).unwrap();
    fs::create_dir_all(project.join(".github")).unwrap();
    symlink(outside.join("hook"), project.join(".husky/commit-msg")).unwrap();
    symlink(outside.join("lefthook.yml"), project.join("lefthook.yml")).unwrap();
    symlink(outside.join("package.json"), project.join("package.json")).unwrap();
    symlink(
        outside.join("pre-commit.yaml"),
        project.join(".pre-commit-config.yaml"),
    )
    .unwrap();
    symlink(
        outside.join("pyproject.toml"),
        project.join("pyproject.toml"),
    )
    .unwrap();
    symlink(outside.join("Jenkinsfile"), project.join("Jenkinsfile")).unwrap();
    symlink(
        outside.join("commitlint.config.js"),
        project.join("commitlint.config.js"),
    )
    .unwrap();
    // A workflows directory that is itself a link out.
    fs::create_dir_all(outside.join("workflows")).unwrap();
    fs::write(outside.join("workflows/ci.yml"), ci).unwrap();
    symlink(outside.join("workflows"), project.join(".github/workflows")).unwrap();
    assert!(
        detect_tooling(&project).is_empty(),
        "{:?}",
        detect_tooling(&project)
    );

    // Hard links to the same outside files.
    let (_outer2, project2, outside2) = jailed_project();
    fs::create_dir_all(project2.join(".husky")).unwrap();
    fs::create_dir_all(project2.join(".github/workflows")).unwrap();
    fs::write(outside2.join("hook"), hook).unwrap();
    fs::write(outside2.join("ci.yml"), ci).unwrap();
    fs::write(outside2.join("lefthook.yml"), lefthook).unwrap();
    for (from, to) in [
        ("hook", ".husky/commit-msg"),
        ("ci.yml", ".github/workflows/ci.yml"),
        ("lefthook.yml", "lefthook.yml"),
    ] {
        if fs::hard_link(outside2.join(from), project2.join(to)).is_err() {
            return;
        }
    }
    assert!(
        detect_tooling(&project2).is_empty(),
        "{:?}",
        detect_tooling(&project2)
    );
}

#[test]
fn a_makefile_commit_target_names_the_tool_and_the_line_never_the_recipe() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "Makefile",
        "commit:\n\t@echo RECIPE_TEXT_SENTINEL && ./nicommitizen.sh\n",
    );
    put(dir.path(), "nicommitizen.sh", "#!/bin/sh\n");
    let facts = CommitFacts::detect(dir.path());
    assert_eq!(facts.tooling.len(), 1, "{:?}", facts.tooling);
    let tool = &facts.tooling[0];
    assert_eq!(tool.name, "Makefile target `make commit`");
    assert_eq!(
        tool.evidence,
        vec!["Makefile:1".to_string(), "nicommitizen.sh:1".to_string()]
    );
    assert_eq!(tool.enforcement, Enforcement::OptIn);
    let block = facts.render_block("c.md");
    assert!(!block.contains("RECIPE_TEXT_SENTINEL"), "{block}");
    // A target whose name is not a plain identifier is not reported.
    put(
        dir.path(),
        "Makefile",
        "git-commit-$(shell echo X):\n\techo hi\n",
    );
    assert!(CommitFacts::detect(dir.path()).tooling.is_empty());
}

#[test]
fn a_script_evidence_outside_the_project_is_never_cited() {
    let (_outer, project, outside) = jailed_project();
    fs::write(outside.join("evil.sh"), "#!/bin/sh\n").unwrap();
    put(&project, "Makefile", "commit:\n\t../outside/evil.sh\n");
    let tools = detect_tooling(&project);
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(tools[0].evidence, vec!["Makefile:1".to_string()]);
}

#[test]
fn a_checker_behind_or_inside_control_flow_is_never_enforced() {
    // KT-1387 round 5: Kronn does not interpret shell, so a script where
    // control flow precedes or wraps the checker abstains.
    for command in [
        "exit 0\nnpx commitlint --edit",
        "exit 0; npx commitlint --edit \"$1\"",
        "true || npx commitlint --edit",
        "false || npx commitlint --edit",
        ": || npx commitlint --edit",
        "[ -n \"$SKIP\" ] && exit 0\nnpx commitlint --edit",
        "[ -f .commitlintrc ] && npx commitlint --edit",
        "grep -q x file && npx commitlint --edit",
        "return 0\nnpx commitlint --edit",
        "set +e\nnpx commitlint --edit \"$1\"",
        "if ! npx commitlint --edit \"$1\"; then exit 1; fi",
        "if [ -n \"$CI\" ]; then npx commitlint --edit; fi",
        "case \"$1\" in *) npx commitlint --edit ;; esac",
        "for f in a b; do npx commitlint --edit \"$f\"; done",
        "while false; do npx commitlint --edit; done",
        "check() (\n  npx commitlint --edit\n)",
        "check() ( npx commitlint --edit )\ncheck",
        "(npx commitlint --edit)",
        "npx commitlint --edit || true",
        "npx commitlint --edit || exit 1",
        "npx commitlint --edit | tee out.log",
        "echo \"$1\" | npx commitlint",
        "npx commitlint --edit &",
        "npx commitlint --edit; true",
        "npx commitlint --edit; exit 0",
        "trap 'exit 0' EXIT\nnpx commitlint --edit",
        "eval \"$SKIP\"\nnpx commitlint --edit",
        "exec ./other-hook\nnpx commitlint --edit",
        ". ./local.env\nnpx commitlint --edit",
        "npm run build\nnpx commitlint --edit",
    ] {
        assert_eq!(runs(command, &[]), None, "{command:?}");
    }
    // Redirections are not operators, and the straight-line forms stay enforced.
    for command in [
        "npx commitlint --edit \"$1\" 2>&1",
        "npx commitlint --edit \"$1\" >/dev/null 2>&1",
        "echo start\nnpx commitlint --edit \"$1\"\necho done",
        "set -e\nnpx commitlint --edit \"$1\"",
        "cd app && npx commitlint --edit \"$1\"",
        "export CI=1\nnpx commitlint --edit \"$1\"",
        "exec npx commitlint --edit \"$1\"",
        "#!/bin/sh\n. \"$(dirname \"$0\")/_/husky.sh\"\n\nnpx --no -- commitlint --edit \"$1\"",
    ] {
        assert_eq!(runs(command, &[]), Some(Some("commitlint")), "{command:?}");
    }
    // The same rule applies to the script an `npm run` resolves to, and to `sh -c`.
    assert_eq!(
        runs("npm run c", &[("c", "exit 0; commitlint --edit")]),
        None
    );
    assert_eq!(runs("npm run c", &[("c", "true || commitlint")]), None);
    assert_eq!(runs("sh -c 'exit 0; npx commitlint --edit'", &[]), None);
}

#[test]
fn an_unreachable_checker_in_a_hook_or_ci_is_configured_not_enforced() {
    for (why, hook) in [
        (
            "exit 0 first",
            "#!/bin/sh\nexit 0\nnpx commitlint --edit \"$1\"\n",
        ),
        (
            "true ||",
            "#!/bin/sh\ntrue || npx commitlint --edit \"$1\"\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "commitlint.config.js", "module.exports = {};\n");
        put(dir.path(), ".husky/commit-msg", hook);
        let tools = detect_tooling(dir.path());
        assert!(!tools.is_empty(), "{why}");
        for tool in tools {
            assert!(
                !matches!(tool.enforcement, Enforcement::Enforced(_)),
                "{why}: {tool:?}"
            );
        }
    }
    for (why, run) in [
        (
            "exit 0 first",
            "|\n          exit 0\n          npx commitlint --edit",
        ),
        ("true ||", "|\n          true || npx commitlint --edit"),
        ("inline true ||", "true || npx commitlint --edit"),
    ] {
        let tools = ci_tool(
            &format!("jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: {run}\n"),
            None,
        );
        assert!(
            tools
                .iter()
                .all(|t| !matches!(t.enforcement, Enforcement::Enforced(_))),
            "{why}: {tools:?}"
        );
    }
    // The direct CI control stays enforced; the same line in a hook never is.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".husky/commit-msg",
        "#!/bin/sh\nnpx commitlint --edit \"$1\"\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly);
    let tools = ci_tool(
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --edit\n",
        None,
    );
    assert!(
        matches!(tools[0].enforcement, Enforcement::Enforced(_)),
        "{tools:?}"
    );
}

// ─── KT-1387 round 6: local hooks never enforce, CI does under errexit ──────

#[test]
fn no_form_of_local_hook_is_ever_enforced() {
    // The reviewer's six exit-status fixtures, as hooks: the checker's status
    // may or may not reach git, and a hook only runs where it is installed, so
    // none of them is enforcement.
    for body in [
        "npx commitlint --edit message\necho done\n",
        "npx commitlint --edit message; printf done\n",
        "npx commitlint --edit message\n",
        "set -e\nnpx commitlint --edit message\necho done\n",
        "exec npx commitlint --edit message\n",
        "npx commitlint --edit message && echo done\n",
        "#!/bin/sh\n. \"$(dirname \"$0\")/_/husky.sh\"\nnpx --no -- commitlint --edit \"$1\"\n",
    ] {
        for hook in [
            ".husky/commit-msg",
            ".githooks/commit-msg",
            ".git-hooks/commit-msg",
        ] {
            let dir = tempfile::tempdir().unwrap();
            put(dir.path(), hook, body);
            let tools = detect_tooling(dir.path());
            assert_eq!(tools.len(), 1, "{hook} {body}: {tools:?}");
            assert_eq!(
                tools[0].enforcement,
                Enforcement::ConfiguredOnly,
                "{hook} {body}"
            );
            assert!(
                tools[0]
                    .note
                    .as_deref()
                    .is_some_and(|n| n.contains("local hook (not enforced)")),
                "{hook} {body}: {tools:?}"
            );
        }
    }
    // Lefthook and pre-commit, whatever they run.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "lefthook.yml",
        "commit-msg:\n  commands:\n    lint:\n      run: npx commitlint --edit {1}\n",
    );
    put(
        dir.path(),
        ".pre-commit-config.yaml",
        "repos:\n  - repo: https://github.com/jorisroovers/gitlint\n    hooks:\n      - id: gitlint\n        stages: [commit-msg]\n",
    );
    assert!(enforced(dir.path()).is_empty());
    assert!(!detect_tooling(dir.path()).is_empty());

    // The same checker in a CI step IS enforcement: CI runs for everyone.
    let tools = ci_tool(
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --edit message\n",
        None,
    );
    assert_eq!(
        tools[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:5".into())
    );
    let facts = CommitFacts {
        tooling: tools,
        ..CommitFacts::default()
    };
    assert!(facts
        .render_block("c.md")
        .contains("ENFORCED — checked in CI by .github/workflows/ci.yml:5"));
}

#[test]
fn a_hook_and_a_ci_step_on_the_same_tool_report_the_ci_step() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".husky/commit-msg",
        "#!/bin/sh\nnpx commitlint --edit \"$1\"\n",
    );
    put(
        dir.path(),
        ".github/workflows/ci.yml",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from origin/main\n",
    );
    let tools = detect_tooling(dir.path());
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert_eq!(
        tools[0].enforcement,
        Enforcement::Enforced(".github/workflows/ci.yml:5".into())
    );
}

#[test]
fn a_ci_step_runs_with_errexit_so_what_follows_the_checker_cannot_hide_it() {
    // GitHub Actions starts `bash -e {0}`: a failing checker fails the step.
    for run in [
        "npx commitlint --edit message\n          echo done",
        "npx commitlint --edit message; printf done",
        "set -e\n          npx commitlint --edit message\n          echo done",
        "exec npx commitlint --edit message",
        "npx commitlint --edit message && echo done",
        "npx commitlint --edit message",
        "echo start\n          npx commitlint --edit message\n          echo done",
    ] {
        let tools = ci_tool(
            &format!("jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          {run}\n"),
            None,
        );
        assert_eq!(tools.len(), 1, "{run}: {tools:?}");
        assert!(
            matches!(tools[0].enforcement, Enforcement::Enforced(_)),
            "{run}: {tools:?}"
        );
    }
    // Anything that can hide the checker's status abstains.
    for run in [
        "npx commitlint --edit message || true",
        "npx commitlint --edit message; exit 0",
        "set +e\n          npx commitlint --edit message",
        "set +e; npx commitlint --edit message; echo done",
        "npx commitlint --edit message && make build; echo done",
        "npx commitlint --edit message | tee out.log",
        "npx commitlint --edit message &",
        "if npx commitlint --edit message; then echo ok; fi",
        "exit 0\n          npx commitlint --edit message",
    ] {
        let tools = ci_tool(
            &format!("jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: |\n          {run}\n"),
            None,
        );
        assert!(
            tools
                .iter()
                .all(|t| t.enforcement == Enforcement::ConfiguredOnly),
            "{run}: {tools:?}"
        );
    }
}

#[test]
fn a_ci_step_whose_failure_is_masked_is_not_enforcement() {
    for (why, body) in [
        (
            "continue-on-error step",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        continue-on-error: true\n",
        ),
        (
            "continue-on-error before run",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - continue-on-error: true\n        run: npx commitlint --from HEAD~1\n",
        ),
        (
            "continue-on-error job",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    continue-on-error: true\n    steps:\n      - run: npx commitlint --from HEAD~1\n",
        ),
        (
            "continue-on-error expression",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        continue-on-error: ${{ matrix.experimental }}\n",
        ),
        (
            "custom shell",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        shell: pwsh\n",
        ),
        (
            "custom shell template",
            "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        shell: bash {0}\n",
        ),
        (
            "default shell of every step",
            "defaults:\n  run:\n    shell: pwsh\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n",
        ),
        (
            "gitlab allow_failure",
            "lint:\n  allow_failure: true\n  script:\n    - npx commitlint --from HEAD~1\n",
        ),
        (
            "gitlab allow_failure exit codes",
            "lint:\n  allow_failure:\n    exit_codes: 1\n  script:\n    - npx commitlint --from HEAD~1\n",
        ),
        (
            "azure continueOnError",
            "steps:\n  - script: npx commitlint --from HEAD~1\n    continueOnError: true\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = if body.starts_with("lint:") {
            ".gitlab-ci.yml"
        } else if body.starts_with("steps:") {
            "azure-pipelines.yml"
        } else {
            ".github/workflows/ci.yml"
        };
        put(dir.path(), file, body);
        assert!(enforced(dir.path()).is_empty(), "{why}:\n{body}");
    }
    // The explicit defaults are not masking.
    for body in [
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        shell: bash\n",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n        continue-on-error: false\n",
        "defaults:\n  run:\n    shell: bash\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".github/workflows/ci.yml", body);
        assert_eq!(enforced(dir.path()), vec!["commitlint".to_string()], "{body}");
    }
}

#[test]
fn only_github_actions_is_proof_every_other_ci_system_is_configured() {
    // The same plain checker step, in every CI file other than a GitHub
    // workflow: found and cited, never ENFORCED, even as the last command.
    let gitlab = "lint:\n  script:\n    - npx commitlint --from HEAD~1\n";
    let circle = "jobs:\n  lint:\n    runs-on: ubuntu-latest\n    steps:\n      - run:\n          command: npx commitlint --from HEAD~1\n";
    let azure = "steps:\n  - script: |\n      echo start\n      npx commitlint --from HEAD~1\n";
    let bitbucket = "pipelines:\n  default:\n    - step:\n        script:\n          - npx commitlint --from HEAD~1\n";
    let drone = "steps:\n  - name: lint\n    commands:\n      - npx commitlint --from HEAD~1\n";
    let jenkins = "pipeline {\n  stages {\n    stage('x') {\n      steps {\n        sh 'npx commitlint --from HEAD~1'\n      }\n    }\n  }\n}\n";
    for (file, body) in [
        (".gitlab-ci.yml", gitlab),
        (".circleci/config.yml", circle),
        ("azure-pipelines.yml", azure),
        ("bitbucket-pipelines.yml", bitbucket),
        (".drone.yml", drone),
        ("Jenkinsfile", jenkins),
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), file, body);
        assert!(enforced(dir.path()).is_empty(), "{file}");
        let tools = detect_tooling(dir.path());
        assert_eq!(tools.len(), 1, "{file}: {tools:?}");
        assert_eq!(tools[0].enforcement, Enforcement::ConfiguredOnly, "{file}");
        assert_eq!(tools[0].name, "CI commit-message check", "{file}");
        assert!(tools[0].evidence[0].starts_with(file), "{file}: {tools:?}");
    }
    // A `uses:` line outside a GitHub workflow names no tool and proves nothing.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".drone.yml",
        "steps:\n  - uses: wagoid/commitlint-github-action@v5\n",
    );
    assert!(enforced(dir.path()).is_empty());
    // The same checker in a GitHub workflow, and a dedicated commit-check
    // action there, are the positive controls.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/ci.yml",
        github_checker_step(),
    );
    assert_eq!(enforced(dir.path()), vec!["commitlint".to_string()]);
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/pr.yml",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: wagoid/commitlint-github-action@v6\n",
    );
    assert_eq!(enforced(dir.path()), vec!["commitlint".to_string()]);
}

#[test]
fn a_pr_title_action_is_configured_never_a_commit_check() {
    // `amannn/action-semantic-pull-request` checks the PR TITLE; the title
    // becomes the commit message only through a separate squash/merge setting.
    for action in [
        "amannn/action-semantic-pull-request@v5",
        "\"amannn/action-semantic-pull-request@v5\"",
        "someone/commitlint-pr-title@v1",
        "someone/pull-request-commitlint@v1",
    ] {
        let dir = tempfile::tempdir().unwrap();
        put(
            dir.path(),
            ".github/workflows/pr.yml",
            &format!(
                "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: {action}\n"
            ),
        );
        assert!(enforced(dir.path()).is_empty(), "{action}");
        let tools = detect_tooling(dir.path());
        assert_eq!(tools.len(), 1, "{action}: {tools:?}");
        assert_eq!(tools[0].name, "PR title check (CI)", "{action}");
        assert_eq!(
            tools[0].enforcement,
            Enforcement::ConfiguredOnly,
            "{action}"
        );
        assert_eq!(
            tools[0].evidence,
            vec![".github/workflows/pr.yml:5".to_string()],
            "{action}"
        );
        assert!(
            tools[0]
                .note
                .as_deref()
                .is_some_and(|n| n.contains("pull-request title, not each commit message")),
            "{action}: {tools:?}"
        );
        let facts = CommitFacts {
            tooling: tools,
            ..CommitFacts::default()
        };
        let block = facts.render_block("c.md");
        assert!(block.contains("PR title check (CI)"), "{block}");
        assert!(!block.contains("ENFORCED — checked"), "{action}: {block}");
    }
    // Beside a real commit-checker action, only that one is the commit fact.
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        ".github/workflows/pr.yml",
        "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: amannn/action-semantic-pull-request@v5\n      - uses: wagoid/commitlint-github-action@v6\n",
    );
    assert_eq!(enforced(dir.path()), vec!["commitlint".to_string()]);
    let tools = detect_tooling(dir.path());
    assert!(tools
        .iter()
        .any(|t| t.name == "PR title check (CI)" && t.enforcement == Enforcement::ConfiguredOnly));
}

fn github_checker_step() -> &'static str {
    "jobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n"
}

#[test]
fn a_nested_script_without_errexit_needs_its_checker_last() {
    // `sh -c` and an `npm run` script end on their LAST command's status.
    assert_eq!(runs("sh -c 'npx commitlint --edit; echo done'", &[]), None);
    assert_eq!(
        runs("sh -c 'npx commitlint --edit'", &[]),
        Some(Some("commitlint"))
    );
    assert_eq!(
        runs("sh -c 'npx commitlint --edit && echo ok'", &[]),
        Some(Some("commitlint"))
    );
    assert_eq!(
        runs("npm run c", &[("c", "commitlint --edit; echo done")]),
        None
    );
    assert_eq!(
        runs("npm run c", &[("c", "commitlint --edit")]),
        Some(Some("commitlint"))
    );
    // And the shell-level helper itself.
    assert_eq!(runs_plain("npx commitlint --edit; echo done"), None);
    assert_eq!(
        runs_plain("npx commitlint --edit"),
        Some(Some("commitlint"))
    );
    assert_eq!(
        runs_plain("npx commitlint --edit && echo ok"),
        Some(Some("commitlint"))
    );
    assert_eq!(
        runs_plain("npx commitlint --edit && make build; echo done"),
        None
    );
}

/// A one-job GitHub workflow around `job_head` (the lines before `steps:`) and
/// the checker step the reviewer used: a linter, then another command.
fn github_job(header: &str, job_head: &str, step_tail: &str) -> String {
    format!(
        "name: CI\n{header}jobs:\n  t:\n{job_head}    steps:\n      - run: |\n          gitlint --commits HEAD~1..HEAD\n          git --version\n{step_tail}"
    )
}

fn ci_enforced(body: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), ".github/workflows/ci.yml", body);
    enforced(dir.path())
}

#[test]
fn a_github_step_is_enforced_only_when_its_shell_is_established_as_bash_or_sh() {
    // KT-1387 round 8. Linux/macOS implicit shell: `bash -e`.
    for runs_on in [
        "ubuntu-latest",
        "ubuntu-22.04",
        "\"ubuntu-24.04\"",
        "macos-latest",
        "macos-14 # arm",
        "[self-hosted, linux, x64]",
        "[ubuntu-latest]",
    ] {
        let body = github_job("", &format!("    runs-on: {runs_on}\n"), "");
        assert_eq!(ci_enforced(&body), vec!["gitlint".to_string()], "{runs_on}");
    }
    // A Windows runner, a matrix or expression, an unknown or non-literal
    // runner: the implicit shell is pwsh or unknown, a failing linter can be
    // masked, so the step proves nothing.
    for (why, head) in [
        ("windows implicit", "    runs-on: windows-latest\n"),
        ("windows 2022", "    runs-on: windows-2022\n"),
        ("windows list", "    runs-on: [self-hosted, windows, x64]\n"),
        (
            "mixed list",
            "    runs-on: [windows-latest, ubuntu-latest]\n",
        ),
        ("matrix", "    runs-on: ${{ matrix.os }}\n"),
        ("variable", "    runs-on: ${{ vars.RUNNER }}\n"),
        ("no runs-on", ""),
        ("self-hosted alone", "    runs-on: self-hosted\n"),
        (
            "group mapping",
            "    runs-on:\n      group: ci\n      labels: windows\n",
        ),
        ("block list", "    runs-on:\n      - ubuntu-latest\n"),
    ] {
        let body = github_job("", head, "");
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), ".github/workflows/ci.yml", &body);
        let tools = detect_tooling(dir.path());
        assert!(enforced(dir.path()).is_empty(), "{why}: {tools:?}");
        assert!(
            tools
                .iter()
                .any(|t| t.enforcement == Enforcement::ConfiguredOnly),
            "{why} is still reported as configured: {tools:?}"
        );
    }
}

#[test]
fn an_explicit_bash_or_sh_shell_is_established_whatever_the_runner() {
    // Step level, on a Windows runner.
    for shell in ["bash", "sh"] {
        let body = github_job(
            "",
            "    runs-on: windows-latest\n",
            &format!("        shell: {shell}\n"),
        );
        assert_eq!(
            ci_enforced(&body),
            vec!["gitlint".to_string()],
            "step {shell}"
        );
    }
    // Job level `defaults.run.shell`.
    let job = github_job(
        "",
        "    runs-on: windows-latest\n    defaults:\n      run:\n        shell: bash\n",
        "",
    );
    assert_eq!(
        ci_enforced(&job),
        vec!["gitlint".to_string()],
        "job defaults"
    );
    // Workflow level `defaults.run.shell`, with a Windows runner, a matrix one
    // and none.
    for head in [
        "    runs-on: windows-latest\n",
        "    runs-on: ${{ matrix.os }}\n",
        "",
    ] {
        let body = github_job("defaults:\n  run:\n    shell: bash\n", head, "");
        assert_eq!(ci_enforced(&body), vec!["gitlint".to_string()], "{head}");
    }
    // The step's own shell wins: bash at the workflow does not rescue a step
    // that sets pwsh itself.
    let step_pwsh = github_job(
        "defaults:\n  run:\n    shell: bash\n",
        "    runs-on: ubuntu-latest\n",
        "        shell: pwsh\n",
    );
    assert!(ci_enforced(&step_pwsh).is_empty());
}

#[test]
fn kt1393_a_local_shell_overrides_the_non_bash_default_only_in_its_scope() {
    let global = "defaults:\n  run:\n    shell: pwsh\n";
    let job = "    runs-on: windows-latest\n    defaults:\n      run:\n        shell: sh\n";
    let other = "  other:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n";
    for body in [
        github_job(global, job, ""),
        github_job(
            global,
            "    runs-on: windows-latest\n",
            "        shell: bash\n",
        ),
        github_job(
            "",
            "    defaults:\n      run:\n        shell: pwsh\n",
            "        shell: sh\n",
        ),
    ] {
        assert_eq!(ci_enforced(&body), vec!["gitlint"], "{body}");
    }
    let mixed = github_job(global, job, "") + other;
    assert_eq!(ci_enforced(&mixed), vec!["gitlint"]);
    let disabled = github_job(global, job, "        continue-on-error: true\n");
    assert!(ci_enforced(&disabled).is_empty());
}

#[test]
fn kt1393_only_explicit_errexit_templates_establish_a_custom_shell() {
    for shell in ["bash -e {0}", "sh -e {0}", "'sh -e {0}' # explicit"] {
        let body = github_job("", "", &format!("        shell: {shell}\n"));
        assert_eq!(ci_enforced(&body), vec!["gitlint"], "{shell}");
    }
    for shell in [
        "bash {0}",
        "sh {0}",
        "bash -E {0}",
        "bash -e {0} || true",
        "pwsh -e {0}",
    ] {
        let body = github_job(
            "",
            "    runs-on: ubuntu-latest\n",
            &format!("        shell: {shell}\n"),
        );
        assert!(ci_enforced(&body).is_empty(), "{shell}");
    }
}

#[test]
fn kt1393_only_the_innermost_explicit_shell_can_override_the_runner() {
    let shells = [
        ("", None),
        ("bash", Some(true)),
        ("sh -e {0}", Some(true)),
        ("bash -e {0}", Some(true)),
        ("pwsh", Some(false)),
        ("bash {0}", Some(false)),
        ("${{ matrix.shell }}", Some(false)),
    ];
    for (runner, implicit) in [
        ("ubuntu-latest", true),
        ("windows-latest", false),
        ("${{ matrix.os }}", false),
    ] {
        for (global, g) in shells {
            for (job, j) in shells {
                for (step, s) in shells {
                    let mut head = String::new();
                    let mut settings = format!("    runs-on: {runner}\n");
                    let mut tail = String::new();
                    if g.is_some() {
                        head = format!("defaults:\n  run:\n    shell: {global}\n");
                    }
                    if j.is_some() {
                        settings.push_str(&format!(
                            "    defaults:\n      run:\n        shell: {job}\n"
                        ));
                    }
                    if s.is_some() {
                        tail = format!("        shell: {step}\n");
                    }
                    let body = github_job(&head, &settings, &tail);
                    let established = yaml_steps_shell(&body).iter().any(|(_, known)| *known);
                    assert_eq!(established, s.or(j).or(g).unwrap_or(implicit), "{body}");
                }
            }
        }
    }
}

#[test]
fn a_non_bash_shell_is_never_established_on_any_runner() {
    for shell in [
        "pwsh",
        "powershell",
        "cmd",
        "python",
        "bash {0}",
        "${{ matrix.shell }}",
    ] {
        for runner in ["ubuntu-latest", "windows-latest"] {
            let step = github_job(
                "",
                &format!("    runs-on: {runner}\n"),
                &format!("        shell: {shell}\n"),
            );
            assert!(ci_enforced(&step).is_empty(), "step {shell} on {runner}");
            let job = github_job(
                "",
                &format!(
                    "    runs-on: {runner}\n    defaults:\n      run:\n        shell: {shell}\n"
                ),
                "",
            );
            assert!(ci_enforced(&job).is_empty(), "job {shell} on {runner}");
            let workflow = github_job(
                &format!("defaults:\n  run:\n    shell: {shell}\n"),
                &format!("    runs-on: {runner}\n"),
                "",
            );
            assert!(
                ci_enforced(&workflow).is_empty(),
                "workflow {shell} on {runner}"
            );
        }
    }
}

#[test]
fn a_dedicated_commit_action_is_unchanged_by_the_runner() {
    for runner in ["windows-latest", "${{ matrix.os }}", "ubuntu-latest"] {
        let body = format!(
            "jobs:\n  t:\n    runs-on: {runner}\n    steps:\n      - uses: wagoid/commitlint-github-action@v6\n"
        );
        assert_eq!(
            ci_enforced(&body),
            vec!["commitlint".to_string()],
            "{runner}"
        );
        let title = format!(
            "jobs:\n  t:\n    runs-on: {runner}\n    steps:\n      - uses: amannn/action-semantic-pull-request@v5\n"
        );
        assert!(ci_enforced(&title).is_empty(), "{runner}");
    }
}

#[test]
fn the_runner_of_one_job_does_not_leak_into_another() {
    // Job `a` is a Windows job, job `b` a Linux one: only `b` proves it.
    let body = "jobs:\n  a:\n    runs-on: windows-latest\n    steps:\n      - run: gitlint --commits HEAD~1..HEAD\n  b:\n    runs-on: ubuntu-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n";
    assert_eq!(ci_enforced(body), vec!["commitlint".to_string()]);
    let reverse = "jobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: gitlint --commits HEAD~1..HEAD\n  b:\n    runs-on: windows-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n";
    assert_eq!(ci_enforced(reverse), vec!["gitlint".to_string()]);
    // A job-level `shell: bash` default does not extend to the next job.
    let scoped = "jobs:\n  a:\n    runs-on: windows-latest\n    defaults:\n      run:\n        shell: bash\n    steps:\n      - run: gitlint --commits HEAD~1..HEAD\n  b:\n    runs-on: windows-latest\n    steps:\n      - run: npx commitlint --from HEAD~1\n";
    assert_eq!(ci_enforced(scoped), vec!["gitlint".to_string()]);
}

#[test]
fn the_brief_line_states_the_observed_shape_the_ticket_key_and_an_example() {
    let mut subjects = repeated("KT-12 feat(api): add the thing", 12);
    subjects.push("Merge branch 'x'");
    let facts = CommitFacts::from_log(&log(&subjects));

    let line = facts.brief_line(RoomLang::En).unwrap();

    assert!(line.contains("the history writes"), "{line}");
    assert!(
        line.contains("e.g. `KT-12 feat(api): add the thing`"),
        "{line}"
    );
}

#[test]
fn a_short_history_has_no_brief_line() {
    let facts = CommitFacts::from_log(&log(&repeated("feat(api): add the thing", 3)));

    assert_eq!(facts.brief_line(RoomLang::En), None);
}
