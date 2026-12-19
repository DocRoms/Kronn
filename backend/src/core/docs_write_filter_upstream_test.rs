//! The upstream lines of the document audit, read through its public API.
use super::*;
use std::path::Path;

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// A repo on `work` holding `docs/api` (a file) and `docs/b.md`, and the tip
/// `up` where `docs/api` is a directory, `docs/a.md` is `big` and `docs/b.md`
/// holds the sensitive line. The repository is its own "mirror".
fn rebased_onto(root: &Path, big: &str) -> (UpstreamTips, SensitiveSubstrings) {
    git(root, &["init", "-q", "-b", "work"]);
    std::fs::create_dir(root.join("docs")).unwrap();
    std::fs::write(root.join("docs/api"), "# Api\n").unwrap();
    std::fs::write(root.join("docs/b.md"), "# B\n").unwrap();
    git(root, &["add", "docs"]);
    git(root, &["commit", "-q", "-m", "base"]);
    git(root, &["checkout", "-q", "-b", "up"]);
    git(root, &["rm", "-q", "docs/api"]);
    std::fs::create_dir(root.join("docs/api")).unwrap();
    std::fs::write(root.join("docs/api/x.md"), "# X\n").unwrap();
    std::fs::write(root.join("docs/a.md"), big).unwrap();
    std::fs::write(
        root.join("docs/b.md"),
        "# B\nCopy: some-long-sensitive-value\n",
    )
    .unwrap();
    git(root, &["add", "docs"]);
    git(root, &["commit", "-q", "-m", "upstream"]);
    let tip = git(root, &["rev-parse", "HEAD"]);
    git(root, &["checkout", "-q", "work"]);
    let mut sensitive = SensitiveSubstrings::new();
    sensitive.add("some-long-sensitive-value", "application/.env");
    let mirror = root.join(".git");
    (
        UpstreamTips {
            mirror,
            tips: vec![tip],
            project: "fixture-project".to_string(),
        },
        sensitive,
    )
}

/// The step rebases: the checkout takes the tip's documents.
async fn rebase_flags_nothing(big: &str) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (tips, sensitive) = rebased_onto(root, big);
    let mut before = snapshot_docs(root).await.unwrap();
    assert!(before.has_documents());
    before.read_upstream(root, &tips).await.unwrap();
    git(root, &["checkout", "-q", "up"]);
    let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
    assert!(audit.rejections.is_empty(), "{:?}", audit.rejections);
}

// `docs/api` is a directory at the tip: `cat-file --batch` answers `tree` with a
// body that must be read, or `docs/b.md` is credited with the lines of `docs/api/x.md`.
#[tokio::test]
async fn a_directory_at_the_tip_does_not_shift_the_lines_credited_to_the_next_document() {
    rebase_flags_nothing("# A\n").await;
}

// A document above the audit buffer is skipped whole, body included.
#[tokio::test]
async fn a_document_above_the_audit_buffer_does_not_shift_the_lines_after_it() {
    rebase_flags_nothing(&"x\n".repeat(8 * 1024 * 1024 + 1)).await;
}

#[tokio::test]
async fn a_snapshot_without_a_document_has_nothing_to_compare() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!snapshot_docs(dir.path()).await.unwrap().has_documents());
}

// The 16 MiB cap bounds what is read of a body that comes from the remote: a
// document above it credits no line, so a copy of its secret is still flagged.
#[tokio::test]
async fn a_document_above_the_audit_buffer_at_the_tip_credits_no_line() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let big = format!(
        "# A\nCopy: some-long-sensitive-value\n{}",
        "x\n".repeat(8 * 1024 * 1024)
    );
    let (tips, sensitive) = rebased_onto(root, &big);
    let mut before = snapshot_docs(root).await.unwrap();
    before.read_upstream(root, &tips).await.unwrap();
    std::fs::write(
        root.join("docs/a.md"),
        "# A\nCopy: some-long-sensitive-value\n",
    )
    .unwrap();
    let audit = audit_docs_writes(root, &sensitive, &before).await.unwrap();
    assert!(!audit.rejections.is_empty());
}
