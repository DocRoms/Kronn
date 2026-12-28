use super::*;

fn project() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap().join("shop");
    std::fs::create_dir_all(root.join("docs/tech-debt")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    (temp, root)
}

#[test]
fn the_folder_is_pinned_only_when_it_is_a_plain_folder_of_the_project() {
    let (_temp, root) = project();
    std::fs::create_dir_all(root.join("notes/ai")).unwrap();
    std::fs::create_dir_all(root.join(".claude/docs")).unwrap();
    std::fs::write(root.join("file"), "x").unwrap();
    for rel in ["docs", "notes/ai", "missing/ai"] {
        let docs = AuditDocs::pin(&root, rel).unwrap();
        assert_eq!(docs.dir(), root.join(rel));
    }
    for rel in [
        "",
        ".",
        "..",
        "src/../docs",
        "file",
        "file/docs",
        ".claude/docs",
    ] {
        assert_eq!(
            AuditDocs::pin(&root, rel).unwrap_err(),
            Refusal::NotAPlainFolder,
            "{rel}"
        );
    }
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_linked_folder_is_refused_before_and_during_the_run() {
    let (_temp, root) = project();
    std::os::unix::fs::symlink(root.join("src"), root.join("linked")).unwrap();
    std::os::unix::fs::symlink(&root, root.join("up")).unwrap();
    for rel in ["linked", "linked/new", "up/docs"] {
        assert_eq!(
            AuditDocs::pin(&root, rel).unwrap_err(),
            Refusal::NotAPlainFolder,
            "{rel}"
        );
    }
    assert!(!root.join("src/new").exists());
    let docs = AuditDocs::pin(&root, "docs").unwrap();
    docs.roots(&[]).unwrap();
    std::fs::rename(root.join("docs"), root.join("old")).unwrap();
    std::os::unix::fs::symlink(root.join("src"), root.join("docs")).unwrap();
    assert_eq!(docs.roots(&[]).unwrap_err(), Refusal::Replaced);
    // Another ordinary folder under the same name is not the one pinned either.
    std::fs::remove_file(root.join("docs")).unwrap();
    std::fs::create_dir(root.join("docs")).unwrap();
    assert_eq!(docs.roots(&[]).unwrap_err(), Refusal::Replaced);
}

#[test]
fn what_a_later_program_loads_and_the_other_projects_stay_closed() {
    let (_temp, root) = project();
    let dir = root.join("docs");
    for name in ["site/.git", "site/.Claude", "nested", "tech-debt/deep"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    std::fs::write(dir.join("AGENTS.md"), "index").unwrap();
    let docs = AuditDocs::pin(&root, "docs").unwrap();
    let roots = docs.roots(&[root.clone(), dir.join("nested")]).unwrap();
    assert_eq!(roots.dir, dir);
    for closed in [
        "site/.git",
        "site/.Claude",
        "nested",
        ".kronn.json",
        ".kronn-audit-run.json",
        "provenance.json",
    ] {
        assert!(roots.closed.contains(&dir.join(closed)), "{closed}");
    }
    for open in ["AGENTS.md", "tech-debt", "tech-debt/deep", "site"] {
        assert!(!roots.closed.contains(&dir.join(open)), "{open}");
    }
    // The folder of another project is not this one's to open.
    assert_eq!(
        docs.roots(std::slice::from_ref(&dir)).unwrap_err(),
        Refusal::OtherProject
    );
}

#[test]
fn every_refusal_is_told_in_each_language() {
    for refusal in [
        Refusal::NotAPlainFolder,
        Refusal::Replaced,
        Refusal::OtherProject,
        Refusal::TooLarge,
        Refusal::Unreadable,
        Refusal::NotClosable,
        Refusal::NotHeld,
    ] {
        let told: std::collections::BTreeSet<String> = ["en", "fr", "es", "zh"]
            .into_iter()
            .map(|language| refusal.message_in(language))
            .collect();
        assert_eq!(told.len(), 4, "{refusal:?}");
    }
}
