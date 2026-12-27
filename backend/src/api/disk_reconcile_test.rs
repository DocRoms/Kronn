use super::*;
use crate::core::cmd::hostile_git::git;

struct Fixture {
    db: Database,
    repo: tempfile::TempDir,
}

/// A repository on `main` whose last commit is older than the grace period.
async fn fixture() -> Fixture {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("a.txt"), "one\n").unwrap();
    git(repo.path(), &["add", "a.txt"]);
    git(
        repo.path(),
        &["commit", "-q", "-m", "first", "--date=2020-01-01T00:00:00Z"],
    );
    Fixture {
        db: Database::open_in_memory().unwrap(),
        repo,
    }
}

/// `path` resolved, spelled as git records it.
fn plain(path: &Path) -> PathBuf {
    lane_git::without_verbatim_prefix(std::fs::canonicalize(path).unwrap())
}

impl Fixture {
    fn checkout(&self, name: &str, branch: &str) -> PathBuf {
        let path = plain(self.repo.path()).join(".kronn/worktrees").join(name);
        let shown = path.to_string_lossy().into_owned();
        git(
            self.repo.path(),
            &["worktree", "add", "-q", "-b", branch, &shown],
        );
        plain(&path)
    }

    async fn pass(&self, grace: Duration) -> Reconciled {
        let repo = std::fs::canonicalize(self.repo.path()).unwrap();
        reconcile(&self.db, &repo, grace).await
    }

    fn has_branch(&self, name: &str) -> bool {
        !git(self.repo.path(), &["branch", "--list", name]).is_empty()
    }
}

/// Only an empty checkout Kronn made and no record names goes, with its branch.
#[tokio::test]
async fn only_an_empty_ownerless_checkout_is_removed() {
    let fx = fixture().await;
    let empty = fx.checkout("empty", "kronn/task/kt-1-aaaaaaaa");
    let dirty = fx.checkout("dirty", "kronn/task/kt-2-bbbbbbbb");
    std::fs::write(dirty.join("note.txt"), "work\n").unwrap();
    let ahead = fx.checkout("ahead", "kronn/task/kt-3-cccccccc");
    std::fs::write(ahead.join("a.txt"), "two\n").unwrap();
    git(&ahead, &["commit", "-q", "-am", "work"]);
    let agents = fx.checkout("agents", "feat/mine");
    let ignoring = fx.checkout("ignoring", "kronn/task/kt-4-dddddddd");
    let exclude = fx.repo.path().join(".git/info/exclude");
    std::fs::write(exclude, ".kronn/\n.env\n").unwrap();
    std::fs::write(ignoring.join(".env"), "KEY=fictional\n").unwrap();
    let parent = fx.checkout("parent", "kronn/task/kt-5-eeeeeeee");
    let child = parent.join(".kronn/worktrees/child");
    let shown = child.to_string_lossy().into_owned();
    git(
        &parent,
        &["worktree", "add", "-q", "-b", "kronn/child", &shown],
    );
    let owned = fx.checkout("owned", "kronn/nightly/dddddddd");
    let shown = owned.to_string_lossy().into_owned();
    fx.db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, workspace_path, created_at, updated_at)
                 VALUES ('d1', 'Room', 'ClaudeCode', ?1, '2026-01-01', '2026-01-01')",
                [shown],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    // Used a moment ago: the grace period keeps all of them.
    assert!(fx.pass(GRACE).await.checkouts.is_empty());

    let done = fx.pass(Duration::ZERO).await;
    assert_eq!(done.checkouts, std::slice::from_ref(&empty));
    assert!(!empty.exists() && !fx.has_branch("kronn/task/kt-1-aaaaaaaa"));
    for kept in [&dirty, &ahead, &agents, &owned, &ignoring, &parent, &child] {
        assert!(kept.exists(), "{}", kept.display());
    }
    assert_eq!(done.branches, ["kronn/task/kt-1-aaaaaaaa"]);
}

/// Git records the resolved path of a checkout, whatever path the project has.
#[cfg(unix)] // creates a symlink through std::os::unix
#[tokio::test]
async fn a_project_opened_through_a_link_is_cleaned_too() {
    let fx = fixture().await;
    let empty = fx.checkout("empty", "kronn/task/kt-1-aaaaaaaa");
    let elsewhere = tempfile::tempdir().unwrap();
    let link = elsewhere.path().join("project");
    std::os::unix::fs::symlink(fx.repo.path(), &link).unwrap();
    let done = reconcile(&fx.db, &link, Duration::ZERO).await;
    assert_eq!(done.checkouts, std::slice::from_ref(&empty));
    assert!(!empty.exists());
}

/// A folder is recorded by its name anywhere in a path: another prefix, a
/// project inside it, a lease alone.
#[tokio::test]
async fn any_record_of_a_folder_keeps_it() {
    let fx = fixture().await;
    let names = ["prefixed", "project", "unknown"];
    for (at, name) in names.iter().enumerate() {
        fx.checkout(name, &format!("kronn/task/kt-{at}-aaaaaaaa"));
    }
    fx.db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, workspace_path, created_at, updated_at)
                 VALUES ('d1', 'Room', 'ClaudeCode', '/host/x/.kronn/worktrees/Prefixed/',
                         '2026-01-01', '2026-01-01')",
                [],
            )?;
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p1', 'Inner', '/x/.kronn/worktrees/project/app', '2026-01-01', '2026-01-01')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let done = fx.pass(Duration::ZERO).await;
    let taken: Vec<_> = done
        .checkouts
        .iter()
        .filter_map(|p| p.file_name())
        .collect();
    assert_eq!(taken, ["unknown"]);
}

/// A merged branch without a checkout goes; one with commits, one a room still
/// names, a user's own and every backup stay.
#[tokio::test]
async fn only_a_merged_kronn_branch_nobody_uses_is_deleted() {
    let fx = fixture().await;
    let repo = fx.repo.path();
    let room = "kronn/nightly/cccccccc";
    let own = "kronn/notes";
    for branch in ["kronn/task/kt-1-aaaaaaaa", room, own, "feat/mine"] {
        git(repo, &["branch", branch]);
    }
    let alias = "refs/heads/kronn/task/kt-9-99999999";
    git(repo, &["symbolic-ref", alias, "refs/heads/feat/mine"]);
    git(repo, &["update-ref", "refs/kronn-backup/kt-1", "HEAD"]);
    git(repo, &["checkout", "-q", "-b", "kronn/task/kt-2-bbbbbbbb"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    git(repo, &["commit", "-q", "-am", "work"]);
    git(repo, &["checkout", "-q", "main"]);
    fx.db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, worktree_branch, created_at, updated_at)
                 VALUES ('d1', 'Room', 'ClaudeCode', 'kronn/nightly/cccccccc', '2026-01-01', '2026-01-01')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    // Made today on an old commit: the grace period counts from the branch.
    assert_eq!(fx.pass(GRACE).await, Reconciled::default());
    // An age nobody can read is no age.
    let log = repo.join(".git/logs/refs/heads/kronn/task/kt-1-aaaaaaaa");
    let kept = std::fs::read(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    assert!(fx.pass(Duration::ZERO).await.branches.is_empty());
    std::fs::write(&log, kept).unwrap();

    let done = fx.pass(Duration::ZERO).await;
    assert_eq!(done.branches, ["kronn/task/kt-1-aaaaaaaa"]);
    for kept in ["kronn/task/kt-2-bbbbbbbb", room, own, "feat/mine"] {
        assert!(fx.has_branch(kept), "{kept}");
    }
    // Deleting through an alias takes the alias, not the branch behind it.
    let head = git(repo, &["rev-parse", "main"]);
    let _ = workspace::delete_branch_at(repo, "kronn/task/kt-9-99999999", head.trim()).await;
    assert!(fx.has_branch("feat/mine"));
    let refs = kronn_refs(repo).unwrap();
    let shown: Vec<_> = refs
        .iter()
        .map(|found| (found.name.as_str(), found.backup, found.merged))
        .collect();
    assert_eq!(
        shown,
        [
            (room, false, true),
            (own, false, true),
            ("kronn/task/kt-2-bbbbbbbb", false, false),
            ("refs/kronn-backup/kt-1", true, true),
        ]
    );
}

#[test]
fn only_the_names_kronn_writes_are_its_own() {
    for own in ["kronn/task/kt-12-0a1b2c3d", "kronn/nightly-build/0a1b2c3d"] {
        assert!(is_generated(own), "{own}");
    }
    for other in [
        "kronn/notes",
        "kronn/release/0.14.2-squashed",
        "kronn/task/kt-12-quickwin",
        "kronn/nightly/0a1b2c3d/more",
        "kronn/release/20261226",
        "kronn/task/my/notes-0a1b2c3d",
        "kronn/task/-0a1b2c3d",
        "feat/task/kt-1-0a1b2c3d",
    ] {
        assert!(!is_generated(other), "{other}");
    }
}
