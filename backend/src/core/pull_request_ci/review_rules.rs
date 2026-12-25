//! Project review suggestions for linked pull requests (KT-2595).
use std::collections::BTreeSet;
use std::path::Path;

const CONFIG: &str = ".github/kronn-reviews.json";

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Revision {
    pub tree: Option<String>,
    pub fork: Option<String>,
    pub scopes: BTreeSet<String>,
    pub unknown: bool,
    pub configured: bool,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    scope: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    symbols: Vec<String>,
}

pub(super) fn slug(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
pub(super) fn oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes().all(|b| b.is_ascii_hexdigit())
        && s.bytes().any(|b| b != b'0')
}

// No worktree content, Git replacement objects, lazy fetch, filters or hooks.
// Compare the PR's changes since the fork point, including deleted paths.
fn read(repo: &Path, args: &[&str]) -> Option<Vec<u8>> {
    crate::core::lane_git::git_output_without_drivers(repo, args, &[])
}
fn tree(repo: &Path, sha: &str) -> Option<String> {
    if !oid(sha) {
        return None;
    }
    let bytes = read(repo, &["rev-parse", "--verify", &format!("{sha}^{{tree}}")])?;
    let value = std::str::from_utf8(&bytes).ok()?.trim();
    oid(value).then(|| value.to_owned())
}
fn matches(repo: &Path, base: &str, head: &str) -> Option<BTreeSet<String>> {
    let mut matched = BTreeSet::new();
    if !oid(base) {
        return None;
    }
    let meta = read(repo, &["ls-tree", "-l", base, "--", CONFIG])?;
    if meta.is_empty() {
        return Some(matched);
    }
    let mut parts = std::str::from_utf8(&meta).ok()?.split_ascii_whitespace();
    if !matches!(parts.next()?, "100644" | "100755") || parts.next()? != "blob" {
        return None;
    }
    let blob = parts.next()?;
    if !oid(blob) || parts.next()?.parse::<usize>().ok()? > 32 * 1024 || !oid(head) {
        return None;
    }
    let rules: Vec<Rule> =
        serde_json::from_slice(&read(repo, &["cat-file", "blob", blob])?).ok()?;
    if rules.len() > 32 {
        return None;
    }
    let range = format!("{base}...{head}");
    let paths = |pattern: Option<&str>| {
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=none",
            "--name-only",
            "-z",
        ];
        if let Some(p) = pattern {
            args.extend(["-G", p]);
        }
        args.extend([&range, "--"]);
        read(repo, &args)
    };
    let changed = paths(None)?;
    let names: std::collections::HashSet<_> = changed.split(|&b| b == 0).collect();
    for rule in rules {
        if !slug(&rule.scope)
            || (rule.files.is_empty() && rule.symbols.is_empty())
            || rule.files.iter().any(|f| f.is_empty() || f.contains('\0'))
            || rule.symbols.iter().any(|s| {
                s.is_empty()
                    || s.len() > 100
                    || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
        {
            return None;
        }
        if rule.files.iter().any(|f| names.contains(f.as_bytes()))
            || (!rule.symbols.is_empty()
                && !paths(Some(&format!(
                    "(^|[^[:alnum:]_])({})([^[:alnum:]_]|$)",
                    rule.symbols.join("|")
                )))?
                .is_empty())
        {
            matched.insert(rule.scope);
        }
    }
    Some(matched)
}

// A local default branch can tell us that a project uses rules. Its rules
// must never be evaluated in place of the PR's actual base.
fn configured(repo: &Path, base: &str) -> bool {
    let present = |reference: &str| {
        read(repo, &["ls-tree", reference, "--", CONFIG]).is_some_and(|meta| !meta.is_empty())
    };
    (oid(base) && present(base))
        || crate::core::lane_git::default_branch_refs(repo)
            .iter()
            .any(|reference| present(reference))
}

fn inspect(repo: &Path, base: &str, head: &str) -> Revision {
    if !repo.is_dir() {
        return Revision {
            unknown: true,
            ..Revision::default()
        };
    }
    let tree = tree(repo, head);
    let fork = if oid(base) && oid(head) {
        read(repo, &["merge-base", base, head])
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| oid(s))
    } else {
        None
    };
    let scopes = matches(repo, base, head);
    let unknown = scopes.is_none() || tree.is_none() || fork.is_none();
    Revision {
        tree,
        fork,
        unknown,
        configured: unknown && configured(repo, base),
        scopes: scopes.unwrap_or_default(),
    }
}

pub(super) async fn revision(repo: std::path::PathBuf, base: String, head: String) -> Revision {
    // A missing object or a slow checkout must not hold back the CI verdict.
    let task = tokio::task::spawn_blocking({
        let repo = repo.clone();
        let base = base.clone();
        move || inspect(&repo, &base, &head)
    });
    match tokio::time::timeout(std::time::Duration::from_secs(3), task).await {
        Ok(Ok(revision)) => revision,
        _ => Revision {
            unknown: true,
            configured: tokio::time::timeout(
                std::time::Duration::from_millis(500),
                tokio::task::spawn_blocking(move || configured(&repo, &base)),
            )
            .await
            .is_ok_and(|value| value.unwrap_or(false)),
            ..Revision::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git(repo: &Path, args: &[&str]) -> String {
        let out = crate::core::cmd::git_cmd()
            .current_dir(repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().into()
    }
    fn commit(repo: &Path, name: &str) -> String {
        git(repo, &["add", "-A"]);
        git(repo, &["commit", "--allow-empty", "-qm", name]);
        git(repo, &["rev-parse", "HEAD"])
    }
    #[test]
    fn a_local_default_branch_only_signals_whether_a_lagging_clone_uses_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q", "-b", "main"]);
        let plain = commit(repo, "no rules");
        let missing = "a".repeat(40);
        let result = inspect(repo, &missing, &plain);
        assert!(result.unknown && !result.configured);
        fs::create_dir(repo.join(".github")).unwrap();
        fs::write(repo.join(CONFIG), "[]").unwrap();
        commit(repo, "local rules");
        git(repo, &["checkout", "-q", &plain]);
        let result = inspect(repo, &missing, &plain);
        assert!(result.unknown && result.configured && result.scopes.is_empty());
        assert!(!inspect(repo, &plain, &plain).unknown);
    }

    #[test]
    fn project_rules_match_the_five_lot_two_scopes_and_keep_style_quiet() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        git(repo, &["init", "-q"]);
        fs::create_dir(repo.join(".github")).unwrap();
        fs::write(
            repo.join(CONFIG),
            include_bytes!("../../../../.github/kronn-reviews.json"),
        )
        .unwrap();
        let base = commit(repo, "trusted project rules");
        fs::write(repo.join("theme.css"), "p { color: red }").unwrap();
        let style = commit(repo, "style");
        let quiet = inspect(repo, &base, &style);
        assert!(quiet.scopes.is_empty() && !quiet.unknown);
        // KT-1960, KT-2487, KT-2126, KT-1975 and KT-1971. The change cannot
        // opt itself out by substituting the rules or changing the checkout.
        for path in [
            "workflows/shadow_merge.rs",
            "core/child_env.rs",
            "core/export_secrets.rs",
            "agents/tool_trace.rs",
            "api/discussion_scope.rs",
            "agents/room_reach.rs",
        ] {
            let file = repo.join("backend/src").join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "changed").unwrap();
        }
        fs::write(repo.join(CONFIG), "[]").unwrap();
        let head = commit(repo, "sensitive files");
        let same = commit(repo, "same tree");
        git(repo, &["checkout", "-q", &base]);
        let result = inspect(repo, &base, &head);
        assert!(!result.unknown);
        assert_eq!(
            result.scopes.into_iter().collect::<Vec<_>>(),
            [
                "credentials",
                "human-only",
                "masking",
                "path-confinement",
                "sandboxing"
            ]
        );
        assert_eq!(result.fork.as_ref(), Some(&base));
        assert!(result.tree.is_some());
        assert_eq!(result.tree, inspect(repo, &base, &same).tree);
        assert_ne!(result.tree, quiet.tree);
        fs::write(repo.join("other.rs"), "redact_secrets_now();").unwrap();
        let other = commit(repo, "longer name");
        assert!(inspect(repo, &base, &other).scopes.is_empty());
        fs::write(repo.join("other.rs"), "redact_secrets();").unwrap();
        let hit = commit(repo, "symbol");
        assert_eq!(
            inspect(repo, &base, &hit)
                .scopes
                .into_iter()
                .collect::<Vec<_>>(),
            ["masking"]
        );
        assert!(inspect(repo, &base, &"a".repeat(40)).unknown);
        assert!(inspect(repo, &base, "--help").unknown);
    }
}
