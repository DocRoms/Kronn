use super::*;

#[test]
fn shortstat_reads_every_part_and_tolerates_missing_ones() {
    assert_eq!(
        shortstat(" 3 files changed, 10 insertions(+), 2 deletions(-)"),
        (3, 10, 2)
    );
    assert_eq!(shortstat(" 1 file changed, 1 insertion(+)"), (1, 1, 0));
    assert_eq!(shortstat(""), (0, 0, 0));
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = crate::core::cmd::git_cmd()
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository whose `docs/kt-1` branch is one commit ahead of `main`, and
/// its bare origin, which only has `main`.
fn repository_with_branch() -> (tempfile::TempDir, tempfile::TempDir) {
    let origin = tempfile::tempdir().unwrap();
    git(origin.path(), &["init", "--bare", "-q", "-b", "main"]);
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "kronn@example.invalid"]);
    git(dir, &["config", "user.name", "Kronn"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    std::fs::write(dir.join("README.md"), "# Docs\n").unwrap();
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "-q", "-m", "init"]);
    git(
        dir,
        &["remote", "add", "origin", origin.path().to_str().unwrap()],
    );
    git(dir, &["push", "-q", "origin", "main"]);
    git(dir, &["checkout", "-q", "-b", "docs/kt-1"]);
    std::fs::write(dir.join("README.md"), "# Docs\n\nThe endpoint.\n").unwrap();
    git(dir, &["commit", "-q", "-am", "document the endpoint"]);
    git(dir, &["checkout", "-q", "main"]);
    (repo, origin)
}

fn tip_of(repo: &std::path::Path, branch: &str) -> String {
    git_text(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .unwrap_or_default()
}

/// The room's one task, integrated at `branch`'s current tip.
fn group_of(repo: &std::path::Path, branch: &str, published_url: Option<String>) -> Group {
    Group {
        project_id: "proj-docs".into(),
        project_name: "docs".into(),
        repo: Some(repo.to_path_buf()),
        branch: branch.into(),
        tasks: vec![RoomAwaitingMerge {
            task_id: "task-1".into(),
            reference: "KT-1".into(),
            title: "Document the endpoint".into(),
            branch: branch.into(),
            sha: tip_of(repo, branch),
            project_id: Some("proj-docs".into()),
            published_url,
            published_sha: None,
        }],
        problem: None,
    }
}

#[test]
fn a_branch_ahead_is_described_and_a_missing_or_empty_one_is_refused() {
    let (repo, _origin) = repository_with_branch();
    let described = describe(&group_of(repo.path(), "docs/kt-1", None));
    assert_eq!(described.base.as_deref(), Some("main"));
    assert_eq!((described.commits_ahead, described.files_changed), (1, 1));
    assert_eq!(described.provider, "other");
    assert!(!described.pushed);
    assert_eq!(described.problem, None);

    let missing = describe(&group_of(repo.path(), "docs/gone", None));
    assert_eq!(missing.problem.as_deref(), Some("branch_missing"));
    let default = describe(&group_of(repo.path(), "main", None));
    assert_eq!(default.problem.as_deref(), Some("default_branch"));
}

#[test]
fn a_repository_without_origin_is_not_offered_for_publication() {
    let (repo, _origin) = repository_with_branch();
    let group = group_of(repo.path(), "docs/kt-1", None);
    git(repo.path(), &["remote", "rename", "origin", "upstream"]);
    let described = describe(&group);
    assert_eq!(described.problem.as_deref(), Some("no_origin"));
    assert_eq!((described.commits_ahead, described.files_changed), (1, 1));
    let refused = publish_one(&group, &described, "Room", false, &[]);
    assert_eq!(refused.outcome, "refused");
    assert_eq!(refused.detail, "no_origin");
    git(repo.path(), &["remote", "rename", "upstream", "origin"]);
    assert_eq!(describe(&group).problem, None);
}

#[test]
fn an_unsupported_forge_gets_the_branch_pushed_and_no_request() {
    let (repo, origin) = repository_with_branch();
    let group = group_of(repo.path(), "docs/kt-1", None);
    let described = describe(&group);
    let result = publish_one(&group, &described, "Room", false, &[]);
    assert_eq!(
        (result.outcome.as_str(), result.detail.as_str()),
        ("pushed_only", "unsupported_forge")
    );
    assert_eq!(result.request_url, None);
    // The remote's location never shows a credential, and the branch reached it.
    let pushed = crate::core::cmd::git_cmd()
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/docs/kt-1"])
        .current_dir(origin.path())
        .output()
        .unwrap();
    assert!(pushed.status.success());
    assert!(describe(&group).pushed);
}

#[test]
fn only_a_request_kronn_recorded_shows_and_the_forge_still_decides() {
    let (repo, _origin) = repository_with_branch();
    let url = "https://github.com/o/docs/pull/7".to_string();
    let group = group_of(repo.path(), "docs/kt-1", Some(url.clone()));
    let described = describe(&group);
    assert_eq!(described.request_url.as_deref(), Some(url.as_str()));
    // A recorded request never skips the forge: it says whether one is open.
    let result = publish_one(&group, &described, "Room", false, &[]);
    assert_eq!(result.outcome, "pushed_only");
    let odd = describe(&group_of(
        repo.path(),
        "docs/kt-1",
        Some("javascript:alert(1)//pull/7".into()),
    ));
    assert_eq!(odd.request_url, None);
}

#[test]
fn a_branch_that_moved_since_its_integration_is_not_pushed() {
    let (repo, origin) = repository_with_branch();
    let group = group_of(repo.path(), "docs/kt-1", None);
    git(repo.path(), &["checkout", "-q", "docs/kt-1"]);
    std::fs::write(repo.path().join("EXTRA.md"), "not delivered\n").unwrap();
    git(repo.path(), &["add", "EXTRA.md"]);
    git(
        repo.path(),
        &["commit", "-q", "-m", "added after the integration"],
    );
    git(repo.path(), &["checkout", "-q", "main"]);
    let described = describe(&group);
    assert_eq!(described.problem.as_deref(), Some("branch_moved"));
    assert_eq!(
        publish_one(&group, &described, "Room", false, &[]).outcome,
        "refused"
    );
    let pushed = crate::core::cmd::git_cmd()
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/docs/kt-1"])
        .current_dir(origin.path())
        .output()
        .unwrap();
    assert!(!pushed.status.success());
}

#[test]
fn command_text_reaches_the_room_without_credentials() {
    let env = vec![("GH_TOKEN".to_string(), "ghp_secretvalue123".to_string())];
    let text = crate::api::git_ops::scrub_command_text(
        "fatal: https://x-access-token:ghp_secretvalue123@github.com/o/r.git denied; token ghp_secretvalue123",
        &env,
    );
    assert!(!text.contains("ghp_secretvalue123"), "{text}");
}

#[test]
fn a_repository_with_a_problem_is_never_pushed() {
    let (repo, origin) = repository_with_branch();
    let group = group_of(repo.path(), "main", None);
    let described = describe(&group);
    let result = publish_one(&group, &described, "Room", false, &[]);
    assert_eq!(result.outcome, "refused");
    let log = crate::core::cmd::git_cmd()
        .args(["rev-list", "--count", "--all"])
        .current_dir(origin.path())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "1");
}

#[test]
fn no_agent_token_reaches_the_publication() {
    // Pushing and opening requests is the human's act: the card's routes stay
    // off the bridge, whatever the room's access.
    assert!(!crate::core::bridge_token::BRIDGE_ROUTES
        .iter()
        .any(|route| route.pattern.contains("/publication")));
}

#[test]
fn a_room_publishes_one_publication_at_a_time() {
    let first = PublishingRoom::take("room-lock").expect("free");
    assert!(PublishingRoom::take("room-lock").is_none());
    assert!(PublishingRoom::take("another-room").is_some());
    drop(first);
    assert!(PublishingRoom::take("room-lock").is_some());
}

#[test]
fn only_a_line_that_is_the_forge_s_own_request_address_counts() {
    use crate::api::git_ops::{request_url, url_host};
    assert_eq!(
        url_host("git@github.com:o/r.git").as_deref(),
        Some("github.com")
    );
    assert_eq!(
        url_host("https://x-access-token:t@GitHub.com:443/o/r").as_deref(),
        Some("github.com")
    );
    assert_eq!(
        request_url("\nhttps://github.com/o/r/pull/7\n", "github.com").as_deref(),
        Some("https://github.com/o/r/pull/7")
    );
    // glab echoes the title, which an agent may have written, before the address.
    let glab = "!12 Document https://gitlab.com/o/r/-/merge_requests/1\n\
                https://gitlab.com/o/r/-/merge_requests/12\n";
    assert_eq!(
        request_url(glab, "gitlab.com").as_deref(),
        Some("https://gitlab.com/o/r/-/merge_requests/12")
    );
    assert_eq!(
        request_url(
            "Creating: Doc https://gitlab.com/o/r/-/merge_requests/1",
            "gitlab.com"
        ),
        None
    );
    assert_eq!(
        request_url("https://attacker.example/pull/1", "github.com"),
        None
    );
}

#[test]
fn a_task_whose_commit_left_the_branch_stops_the_publication() {
    let (repo, _origin) = repository_with_branch();
    let mut group = group_of(repo.path(), "docs/kt-1", None);
    // A second task integrated at a commit the branch no longer holds.
    git(repo.path(), &["checkout", "-q", "-b", "elsewhere", "main"]);
    std::fs::write(repo.path().join("LOST.md"), "dropped\n").unwrap();
    git(repo.path(), &["add", "LOST.md"]);
    git(
        repo.path(),
        &["commit", "-q", "-m", "dropped from the branch"],
    );
    git(repo.path(), &["checkout", "-q", "main"]);
    let mut lost = group.tasks[0].clone();
    lost.task_id = "task-2".into();
    lost.sha = tip_of(repo.path(), "elsewhere");
    group.tasks.push(lost);
    assert_eq!(describe(&group).problem.as_deref(), Some("branch_moved"));
}

fn published(outcome: &str, request_url: Option<&str>, detail: &str) -> PublishResult {
    PublishResult {
        project_id: "project-1".into(),
        project_name: "docs-api".into(),
        branch: "docs/doc-42".into(),
        outcome: outcome.into(),
        request_url: request_url.map(str::to_owned),
        detail: detail.into(),
    }
}

#[test]
fn a_result_line_puts_a_space_before_its_colon_in_french_only() {
    let pushed = published("pushed_only", None, "unsupported_forge");
    assert_eq!(
        result_line(RoomLang::En, &pushed),
        "- **docs-api** `docs/doc-42`: branch pushed; the forge is neither GitHub nor GitLab, open the PR there"
    );
    assert_eq!(
        result_line(RoomLang::Fr, &pushed),
        "- **docs-api** `docs/doc-42` : branche poussée ; la forge n'est ni GitHub ni GitLab, ouvrez la PR sur cette forge"
    );
}

#[test]
fn a_french_room_reads_why_a_publication_failed_in_french() {
    let (repo, _origin) = repository_with_branch();
    let group = group_of(repo.path(), "docs/kt-1", None);
    let described = describe(&group);
    // Pushed, then no PR: the base is not a name Kronn passes to git.
    let mut unopened = described.clone();
    unopened.base = Some("main..x".into());
    // Never pushed: the tip is not a commit id.
    let mut unpushed = described.clone();
    unpushed.tip = Some("abc".into());
    for (described, code, fr, en) in [
        (
            &unopened,
            "forge_failed",
            "branche poussée, mais la PR n'a pas pu être ouverte",
            "branch pushed, but the PR could not be opened",
        ),
        (
            &unpushed,
            "push_failed",
            "échec : la branche n'a pas pu être poussée",
            "failed: the branch could not be pushed",
        ),
    ] {
        let failed = publish_one(&group, described, "Room", false, &[]);
        assert_eq!(
            (failed.outcome.as_str(), failed.detail.as_str()),
            ("failed", code)
        );
        let (in_fr, in_en) = (
            result_line(RoomLang::Fr, &failed),
            result_line(RoomLang::En, &failed),
        );
        assert!(
            in_fr.ends_with(fr) && in_en.ends_with(en),
            "{in_fr}\n{in_en}"
        );
    }
    // The remote turns the push down.
    let missing = repo.path().join("missing-origin");
    git(
        repo.path(),
        &["remote", "set-url", "origin", missing.to_str().unwrap()],
    );
    let refused = publish_one(&group, &described, "Room", false, &[]);
    assert_eq!(refused.detail, "push_refused");
    assert!(
        result_line(RoomLang::Fr, &refused)
            .ends_with("échec : le dépôt distant a refusé la branche, rien n'a été poussé"),
        "{}",
        result_line(RoomLang::Fr, &refused)
    );
}

#[test]
fn the_english_room_text_names_the_pr_as_the_card_does() {
    let url = Some("https://github.com/o/docs-api/pull/7");
    for outcome in ["opened", "already_open", "pushed_only", "refused", "failed"] {
        let line = result_line(RoomLang::En, &published(outcome, url, "main"));
        assert!(!line.to_lowercase().contains("request"), "{line}");
        assert!(!line.contains(" :"), "{line}");
    }
    assert_eq!(
        result_line(RoomLang::En, &published("opened", url, "main")),
        "- **docs-api** `docs/doc-42`: PR opened against `main` — https://github.com/o/docs-api/pull/7"
    );
    assert_eq!(
        card_heading(RoomLang::En),
        "Ready to publish: one PR per repository"
    );
    assert_eq!(
        card_heading(RoomLang::Fr),
        "Prêt à publier : une PR par dépôt"
    );
}

#[test]
fn a_spanish_and_a_chinese_room_read_the_publication_in_their_language() {
    // KT-2500: the line above the card and the result line, not English.
    assert_eq!(
        card_heading(RoomLang::Es),
        "Listo para publicar: una PR por repositorio"
    );
    assert_eq!(card_heading(RoomLang::Zh), "准备发布：每个仓库一个 PR");
    let url = Some("https://github.com/o/docs-api/pull/7");
    assert_eq!(
        result_line(RoomLang::Es, &published("opened", url, "main")),
        "- **docs-api** `docs/doc-42`: PR abierta hacia `main` — https://github.com/o/docs-api/pull/7"
    );
    assert_eq!(
        result_line(RoomLang::Zh, &published("pushed_only", None, "unsupported_forge")),
        "- **docs-api** `docs/doc-42`： 分支已推送；该代码托管平台既不是 GitHub 也不是 GitLab，请在该平台上创建 PR"
    );
    let english = result_line(RoomLang::En, &published("failed", None, "push_refused"));
    for lang in [RoomLang::Es, RoomLang::Zh] {
        let line = result_line(lang, &published("failed", None, "push_refused"));
        assert_ne!(line, english);
    }
}

/// `repository_with_branch`'s repository as a GitHub one: its origin reads as
/// github.com, on a host that never resolves, while its pushes still reach the
/// local bare repository.
fn on_github(repo: &std::path::Path, origin: &std::path::Path) {
    let github = "https://github.com.invalid/o/docs.git";
    git(repo, &["remote", "set-url", "origin", github]);
    let rewrite = format!("url.{}.pushInsteadOf", origin.display());
    git(repo, &["config", &rewrite, github]);
}

#[cfg(unix)]
fn publish_with_forge(
    group: &Group,
    described: &PublicationRepository,
    script: Option<&str>,
) -> PublishResult {
    let bin = tempfile::tempdir().unwrap();
    let gh: Vec<(&str, &str)> = script.map(|script| ("gh", script)).into_iter().collect();
    let path = crate::core::child_env::probe::path_with_git(bin.path(), &gh);
    let home = group.repo.as_ref().unwrap().display().to_string();
    crate::core::child_env::with_parent_env(&[("PATH", &path), ("HOME", &home)], || {
        publish_one(group, described, "Room", false, &[])
    })
}

#[cfg(unix)] // stands in a #!/bin/sh script for the gh CLI, made executable through unix mode bits
#[test]
fn a_room_reads_why_the_forge_opened_no_pr_in_its_language() {
    let (repo, origin) = repository_with_branch();
    on_github(repo.path(), origin.path());
    let group = group_of(repo.path(), "docs/kt-1", None);
    let described = describe(&group);
    assert_eq!(
        (described.provider.as_str(), described.problem.as_deref()),
        ("github", None)
    );
    let refused = "echo 'HTTP 403: Resource not accessible by integration' >&2; exit 1";
    let broken = "echo 'unexpected end of JSON input' >&2; exit 1";
    for (script, code, fr, en) in [
        (
            None,
            "forge_cli_missing",
            "gh (GitHub) ou glab (GitLab) n'est pas installé",
            "gh (GitHub) or glab (GitLab) is not installed",
        ),
        (
            Some(refused),
            "forge_refused",
            "la forge a refusé la PR",
            "the forge refused the PR",
        ),
        (
            Some(broken),
            "forge_failed",
            "la PR n'a pas pu être ouverte",
            "the PR could not be opened",
        ),
    ] {
        let result = publish_with_forge(&group, &described, script);
        assert_eq!(
            (result.outcome.as_str(), result.detail.as_str()),
            ("failed", code)
        );
        for (lang, sentence) in [(RoomLang::Fr, fr), (RoomLang::En, en)] {
            let line = result_line(lang, &result);
            assert!(line.contains(sentence), "{line}");
            for raw in ["Failed to run", "HTTP 403", "JSON", "could not open"] {
                assert!(!line.contains(raw), "{line}");
            }
        }
    }
}

#[test]
fn every_row_left_unpublished_reads_why_in_words() {
    let codes = [
        "unplaced",
        "project_missing",
        "worker_live",
        "branch_missing",
        "no_default_branch",
        "default_branch",
        "nothing_ahead",
        "branch_moved",
        "no_origin",
        "not_listed",
        "tip_changed",
    ];
    for lang in [RoomLang::Fr, RoomLang::En, RoomLang::Es, RoomLang::Zh] {
        let lines: HashSet<String> = codes
            .iter()
            .map(|code| {
                let line = result_line(lang, &published("refused", None, code));
                assert!(!line.contains(code), "{line}");
                line
            })
            .collect();
        // One sentence per code, never a shared fallback.
        assert_eq!(lines.len(), codes.len(), "{lines:?}");
    }
    // A repository the publication no longer lists has no name to show.
    let mut unnamed = published("refused", None, "not_listed");
    unnamed.project_name.clear();
    for (lang, name) in [
        (RoomLang::Fr, "dépôt introuvable"),
        (RoomLang::En, "repository not found"),
    ] {
        let line = result_line(lang, &unnamed);
        assert!(line.starts_with(&format!("- **{name}**")), "{line}");
    }
}
