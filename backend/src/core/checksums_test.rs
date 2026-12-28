use super::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "kronn_checksums_test_{}_{}",
        name,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn compute_sha256_known_content() {
    let dir = temp_dir("sha256_known");
    let file = dir.join("hello.txt");
    fs::write(&file, "hello").unwrap();

    let hash = compute_sha256(&file).unwrap();
    // SHA-256 of "hello" (no newline)
    assert_eq!(
        hash,
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compute_sha256_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let result = compute_sha256(&dir.path().join("missing.txt"));
    assert!(result.is_none());
}

#[test]
fn write_and_read_roundtrip() {
    let dir = temp_dir("roundtrip");

    let mut checksums = BTreeMap::new();
    checksums.insert("file_a.rs".to_string(), "abc123".to_string());
    checksums.insert("file_b.rs".to_string(), "def456".to_string());

    let mappings = vec![ChecksumMapping {
        ai_file: "ai/audit.md".to_string(),
        audit_step: 1,
        sources: vec!["src/*.rs".to_string()],
        checksums,
    }];

    write_checksums_file(&dir, &mappings, &[]).unwrap();

    let read_back = read_checksums_file(&dir).expect("should read back checksums file");
    assert_eq!(read_back.mappings.len(), 1);
    assert_eq!(read_back.mappings[0].ai_file, "ai/audit.md");
    assert_eq!(read_back.mappings[0].audit_step, 1);
    assert_eq!(read_back.mappings[0].checksums.len(), 2);
    assert_eq!(
        read_back.mappings[0].checksums.get("file_a.rs").unwrap(),
        "abc123"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_drift_no_checksums_file() {
    let dir = temp_dir("no_checksums");

    let result = check_drift(&dir);
    assert!(result.audit_date.is_none());
    assert!(result.stale_sections.is_empty());
    assert!(result.fresh_sections.is_empty());
    assert_eq!(result.total_sections, 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_drift_all_fresh() {
    let dir = temp_dir("all_fresh");

    // Create a source file
    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("main.rs"), "fn main() {}").unwrap();

    // Generate checksums for that file
    let checksums = compute_step_checksums(&dir, &["src/main.rs"]);

    let mappings = vec![ChecksumMapping {
        ai_file: "ai/audit.md".to_string(),
        audit_step: 1,
        sources: vec!["src/main.rs".to_string()],
        checksums,
    }];

    write_checksums_file(&dir, &mappings, &[]).unwrap();

    // Check drift — file hasn't changed
    let result = check_drift(&dir);
    assert!(result.audit_date.is_some());
    assert!(result.stale_sections.is_empty());
    assert_eq!(result.fresh_sections.len(), 1);
    assert_eq!(result.total_sections, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_drift_detects_change() {
    let dir = temp_dir("detects_change");

    // Create a source file
    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("main.rs"), "fn main() {}").unwrap();

    // Generate and write checksums
    let checksums = compute_step_checksums(&dir, &["src/main.rs"]);
    let mappings = vec![ChecksumMapping {
        ai_file: "ai/audit.md".to_string(),
        audit_step: 1,
        sources: vec!["src/main.rs".to_string()],
        checksums,
    }];
    write_checksums_file(&dir, &mappings, &[]).unwrap();

    // Modify the source file
    fs::write(
        src_dir.join("main.rs"),
        "fn main() { println!(\"changed\"); }",
    )
    .unwrap();

    // Check drift — should detect the change
    let result = check_drift(&dir);
    assert!(result.audit_date.is_some());
    assert_eq!(result.stale_sections.len(), 1);
    assert_eq!(result.stale_sections[0].ai_file, "ai/audit.md");
    assert!(result.stale_sections[0]
        .changed_sources
        .iter()
        .any(|s| s.contains("src/main.rs")));
    assert!(result.fresh_sections.is_empty());
    assert_eq!(result.total_sections, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_drift_detects_new_file() {
    let dir = temp_dir("detects_new");

    // Create directory but no file yet
    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();

    // Generate checksums when file doesn't exist (will be empty)
    let checksums = compute_step_checksums(&dir, &["src/lib.rs"]);
    assert!(checksums.is_empty());

    let mappings = vec![ChecksumMapping {
        ai_file: "ai/audit.md".to_string(),
        audit_step: 2,
        sources: vec!["src/lib.rs".to_string()],
        checksums,
    }];
    write_checksums_file(&dir, &mappings, &[]).unwrap();

    // Now create the file
    fs::write(src_dir.join("lib.rs"), "pub fn lib() {}").unwrap();

    // Check drift — should detect the new file
    let result = check_drift(&dir);
    assert!(result.audit_date.is_some());
    assert_eq!(result.stale_sections.len(), 1);
    assert_eq!(result.stale_sections[0].audit_step, 2);
    assert!(result.stale_sections[0]
        .changed_sources
        .iter()
        .any(|s| s.contains("(new)")));
    assert_eq!(result.total_sections, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_drift_detects_deleted_file() {
    let dir = temp_dir("detects_deleted");

    // Create a source file and generate checksums
    let src_dir = dir.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("to_delete.rs"), "fn delete_me() {}").unwrap();

    let checksums = compute_step_checksums(&dir, &["src/to_delete.rs"]);
    assert!(!checksums.is_empty(), "should have a checksum for the file");

    let mappings = vec![ChecksumMapping {
        ai_file: "ai/audit.md".to_string(),
        audit_step: 1,
        sources: vec!["src/to_delete.rs".to_string()],
        checksums,
    }];
    write_checksums_file(&dir, &mappings, &[]).unwrap();

    // Delete the file
    fs::remove_file(src_dir.join("to_delete.rs")).unwrap();

    // Check drift — deleted file should make the section stale
    let result = check_drift(&dir);
    assert!(result.audit_date.is_some());
    assert_eq!(
        result.stale_sections.len(),
        1,
        "deleted file should trigger stale"
    );
    assert_eq!(result.total_sections, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compute_step_checksums_ignores_missing_files() {
    let dir = temp_dir("missing_files");
    fs::create_dir_all(&dir).unwrap();

    // Call with patterns for files that don't exist
    let checksums = compute_step_checksums(&dir, &["nonexistent/*.rs", "also_missing.txt"]);
    assert!(
        checksums.is_empty(),
        "missing files should produce empty checksums"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compute_step_checksums_handles_git_head() {
    // Use the Kronn repo root (works both locally and in CI)
    let kronn_root = PathBuf::from(crate::BACKEND_DIR)
        .parent()
        .unwrap()
        .to_path_buf();
    let checksums = compute_step_checksums(&kronn_root, &["__GIT_HEAD__"]);
    assert!(
        checksums.contains_key("__GIT_HEAD__"),
        "should contain __GIT_HEAD__ key, got: {:?}",
        checksums.keys().collect::<Vec<_>>()
    );
    let hash = checksums.get("__GIT_HEAD__").unwrap();
    assert!(!hash.is_empty(), "git HEAD checksum should not be empty");
}

#[test]
fn compute_step_checksums_handles_git_ls_files() {
    let kronn_root = PathBuf::from(crate::BACKEND_DIR)
        .parent()
        .unwrap()
        .to_path_buf();
    let checksums = compute_step_checksums(&kronn_root, &["__GIT_LS_FILES__"]);
    assert!(
        !checksums.is_empty(),
        "git ls-files should produce at least one checksum entry"
    );
}

#[test]
fn is_kronn_generated_path_is_tight() {
    // F27 — only the DETECTED docs dir and .kronn state are generated
    // wholesale. Root agent files are NOT excluded here (they get normalized
    // hashing so user rules count), and a project whose docs live in `docs/`
    // keeps a real `ai/` source dir counted.
    for kronn in [
        "docs/AGENTS.md",
        "docs/checksums.json",
        "docs/tech-debt/TD-1.md",
        ".kronn.json",
        ".kronn.lock",
        ".kronn/state",
        ".claude/agents/architect.kronn-6f1c2a3e-9d0b-4c8e-a7f5-1b2c3d4e5f60.tmp",
        ".CLAUDE.md.kronn.tmp",
        ".github/.copilot-instructions.md.kronn.tmp",
    ] {
        assert!(
            is_kronn_generated_path(kronn, "docs"),
            "{kronn} must be excluded"
        );
    }
    for source in [
        "src/main.rs",
        "package.json",
        "Dockerfile",
        ".github/workflows/ci.yml",
        "docsite/index.html",
        "README.md",
        "src/docs.rs",
        "ai/model.py", // real source when docs dir = docs/
        "CLAUDE.md",
        "AGENTS.md", // normalized elsewhere, not excluded
        ".github/copilot-instructions.md",
        "sub/checksums.json", // someone else's file, not ours
        "build/cache.kronn-latest.tmp",
        "notes.tmp",
        "build.kronn.tmp",
        "src/.CLAUDE.md.kronn.tmp",
    ] {
        assert!(
            !is_kronn_generated_path(source, "docs"),
            "{source} must stay counted"
        );
    }
    // Legacy layout: ai/ IS the detected docs dir → excluded there.
    assert!(is_kronn_generated_path("ai/AGENTS.md", "ai"));
    assert!(
        !is_kronn_generated_path("docsx/file.md", "docs"),
        "prefix must not over-match"
    );
}

// KT-1590 — only the names Kronn's writers give their temps are excluded: a
// user file that merely ends like one is source.
#[test]
fn only_kronn_write_temps_are_excluded_by_name() {
    for user in [
        "build.kronn.tmp",
        "docs/x.kronn.tmp",
        "src/.notes.kronn.tmp",
    ] {
        assert!(!is_kronn_write_temp(user), "{user} must stay counted");
    }
    assert!(is_kronn_write_temp(".AGENTS.md.kronn.tmp"));
}

#[test]
fn strip_kronn_regions_removes_managed_blocks_keeps_user_content() {
    let content = format!(
        "{}\nkronn pointer\n{}\n# My rules\nnever use lib X\n<!-- KRONN:FACTS — regenerated -->\nTest: cargo test\n<!-- END KRONN:FACTS -->\ntail rule\n",
        crate::core::root_agent_files::KRONN_BLOCK_START,
        crate::core::root_agent_files::KRONN_BLOCK_END,
    );
    let stripped = strip_kronn_regions(&content);
    assert!(stripped.contains("# My rules"));
    assert!(stripped.contains("never use lib X"));
    assert!(stripped.contains("tail rule"));
    assert!(!stripped.contains("kronn pointer"));
    assert!(!stripped.contains("Test: cargo test"));
    // A file that is ONLY Kronn regions normalizes to whitespace.
    let only_block = format!(
        "{}\nbody\n{}\n",
        crate::core::root_agent_files::KRONN_BLOCK_START,
        crate::core::root_agent_files::KRONN_BLOCK_END,
    );
    assert!(strip_kronn_regions(&only_block).trim().is_empty());
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let ok = crate::core::cmd::git_cmd()
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs")
        .status
        .success();
    assert!(ok, "git {args:?} failed");
}

#[test]
fn source_tree_fingerprint_ignores_kronn_output_commits_but_not_source() {
    // The F27 guarantee, end to end: a commit that only versions the audit's
    // own output must NOT move the fingerprint; a source change (file OR
    // user rules in a root agent file) must.
    let dir = temp_dir("f27_fingerprint");
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "user.email", "t@t"]);
    git(&dir, &["config", "user.name", "t"]);
    fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "src"]);
    let fp_initial = git_source_tree_fingerprint(&dir).expect("fingerprint");

    // Simulate committing an audit's output: docs/ tree, checksums, a
    // CLAUDE.md that holds ONLY the managed block (what Phase 1 creates on a
    // project that had none). Fingerprint must be unchanged (no self-drift,
    // not even on the very first audit commit).
    fs::create_dir_all(dir.join("docs/tech-debt")).unwrap();
    fs::write(dir.join("docs/AGENTS.md"), "# audited").unwrap();
    fs::write(dir.join("docs/checksums.json"), "{}").unwrap();
    fs::write(
        dir.join("CLAUDE.md"),
        format!(
            "{}\n> Kronn context pointer\n{}\n",
            crate::core::root_agent_files::KRONN_BLOCK_START,
            crate::core::root_agent_files::KRONN_BLOCK_END,
        ),
    )
    .unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "audit output"]);
    assert_eq!(
        git_source_tree_fingerprint(&dir).as_deref(),
        Some(fp_initial.as_str()),
        "committing docs/ + a block-only CLAUDE.md must NOT move the fingerprint (F27)"
    );

    // USER rules added to CLAUDE.md are source — fingerprint must move
    // (worktree-read: no commit needed).
    fs::write(
        dir.join("CLAUDE.md"),
        format!(
            "{}\n> Kronn context pointer\n{}\n# House rules\nnever use lib X\n",
            crate::core::root_agent_files::KRONN_BLOCK_START,
            crate::core::root_agent_files::KRONN_BLOCK_END,
        ),
    )
    .unwrap();
    let fp_with_rules = git_source_tree_fingerprint(&dir).expect("fingerprint");
    assert_ne!(
        fp_with_rules, fp_initial,
        "user-authored rules in a root agent file must count as source"
    );

    // UNCOMMITTED source change — the audit reads the worktree, so drift
    // must flag before any commit (Codex round 4: HEAD-only missed this).
    fs::write(dir.join("app.js"), "console.log(2)").unwrap();
    let fp_dirty = git_source_tree_fingerprint(&dir).expect("fingerprint");
    assert_ne!(
        fp_dirty, fp_with_rules,
        "an uncommitted tracked modification must move the fingerprint"
    );

    // Committing that same content is a no-op on the print (records are
    // content-derived): stable across add+commit, no re-flag after commit.
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "real change"]);
    assert_eq!(
        git_source_tree_fingerprint(&dir).as_deref(),
        Some(fp_dirty.as_str()),
        "committing unchanged content must NOT move the fingerprint"
    );

    // A brand-new untracked source file counts too (the next audit reads it).
    fs::write(dir.join("new-module.js"), "export {}").unwrap();
    assert_ne!(
        git_source_tree_fingerprint(&dir).as_deref(),
        Some(fp_dirty.as_str()),
        "an untracked (non-ignored) source file must move the fingerprint"
    );

    let _ = fs::remove_dir_all(&dir);
}

// KT-1590 — an agent launch writes its profile files through temp siblings
// while a plan reads the tree: listed, or listed then renamed away, they are
// not source.
#[test]
fn a_kronn_write_in_flight_never_moves_the_source_tree_fingerprint() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q"]);
    fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    let before = git_source_tree_fingerprint(dir).expect("fingerprint");

    fs::create_dir_all(dir.join(".claude/agents")).unwrap();
    let temp = crate::core::mcp_scanner::write_atomic_temp(
        &dir.join(".claude/agents/architect.md"),
        b"profile",
    )
    .unwrap();
    fs::write(dir.join(".CLAUDE.md.kronn.tmp"), "block").unwrap();
    assert_eq!(
        git_source_tree_fingerprint(dir).as_deref(),
        Some(before.as_str())
    );

    let renamed_away = git_source_tree_fingerprint_with(dir, None, || {
        fs::remove_file(&temp).unwrap();
        fs::remove_file(dir.join(".CLAUDE.md.kronn.tmp")).unwrap();
    });
    assert_eq!(renamed_away.as_deref(), Some(before.as_str()));
}

// KT-1590 — an untracked file gone between the listing and its read was never
// source; a tracked file deleted from the worktree still is a change.
#[test]
fn only_a_tracked_file_missing_from_the_worktree_counts_as_deleted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "t@t"]);
    git(dir, &["config", "user.name", "t"]);
    fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "src"]);
    let before = git_source_tree_fingerprint(dir).expect("fingerprint");

    fs::write(dir.join("scratch.txt"), "editor swap").unwrap();
    let vanished = git_source_tree_fingerprint_with(dir, None, || {
        fs::remove_file(dir.join("scratch.txt")).unwrap();
    });
    assert_eq!(vanished.as_deref(), Some(before.as_str()));

    fs::remove_file(dir.join("app.js")).unwrap();
    assert_ne!(
        git_source_tree_fingerprint(dir).as_deref(),
        Some(before.as_str())
    );
}

#[test]
fn only_a_section_built_from_the_unchanged_source_tree_is_unchanged() {
    // KT-1357 — a refresh may skip its agent only when the whole tree is the one
    // the baseline recorded; a mapping on a few files says nothing about the rest.
    let dir = temp_dir("unchanged_tree_sections");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    fs::write(dir.join("package.json"), "{}").unwrap();
    let tree = compute_step_checksums(&dir, &["__GIT_SOURCE_TREE__"]);
    assert!(tree.contains_key("__GIT_SOURCE_TREE__"));
    let mapping = |doc: &str, step: usize, source: &str, checksums| ChecksumMapping {
        ai_file: doc.into(),
        audit_step: step,
        sources: vec![source.into()],
        checksums,
    };
    let mappings = vec![
        mapping("docs/glossary.md", 2, "__GIT_SOURCE_TREE__", tree),
        mapping(
            "docs/testing-quality.md",
            5,
            "package.json",
            compute_step_checksums(&dir, &["package.json"]),
        ),
        // Recorded before the tree changed: not unchanged.
        mapping(
            "docs/repo-map.md",
            3,
            "__GIT_SOURCE_TREE__",
            BTreeMap::from([("__GIT_SOURCE_TREE__".to_string(), "0".repeat(64))]),
        ),
    ];
    write_checksums_file(&dir, &mappings, &[]).unwrap();
    assert_eq!(
        unchanged_tree_sections(&dir),
        BTreeSet::from(["docs/glossary.md#step2".to_string()])
    );

    // A new source file moves the tree: nothing is unchanged any more.
    fs::write(dir.join("new-module.js"), "export {}").unwrap();
    assert!(unchanged_tree_sections(&dir).is_empty());

    // No baseline: nothing to compare with.
    let bare = temp_dir("unchanged_tree_sections_bare");
    git(&bare, &["init", "-q"]);
    assert!(unchanged_tree_sections(&bare).is_empty());
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&bare);
}

#[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
#[test]
fn source_tree_fingerprint_survives_hostile_paths_and_tracks_mode() {
    // Codex round 3 — byte-safety: a path containing a newline must neither
    // corrupt the record encoding nor be silently altered; a chmod +x (mode
    // change, same blob) is a real source change and must move the print.
    let dir = temp_dir("f27_bytes");
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "user.email", "t@t"]);
    git(&dir, &["config", "user.name", "t"]);
    fs::write(dir.join("app.sh"), "#!/bin/sh\necho hi").unwrap();
    let weird = dir.join("we\nird.txt"); // newline is legal on POSIX filesystems
    fs::write(&weird, "v1").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "base"]);
    let fp_base = git_source_tree_fingerprint(&dir).expect("fingerprint");

    // Content change inside the newline-named file must move the print
    // (proves the record for that path is tracked, not mangled/dropped).
    fs::write(&weird, "v2").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "weird change"]);
    let fp_weird = git_source_tree_fingerprint(&dir).expect("fingerprint");
    assert_ne!(
        fp_weird, fp_base,
        "a newline-named file's change must be tracked"
    );

    // chmod +x: same blob, different mode — must move the print too.
    let mut perms = fs::metadata(dir.join("app.sh")).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt;
    perms.set_mode(0o755);
    fs::set_permissions(dir.join("app.sh"), perms).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "exec bit"]);
    let fp_mode = git_source_tree_fingerprint(&dir).expect("fingerprint");
    assert_ne!(fp_mode, fp_weird, "a mode flip must move the fingerprint");

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")] // builds non-UTF-8 names from raw bytes with std::os::unix::ffi::OsStrExt
#[test]
fn source_tree_fingerprint_keeps_non_utf8_paths() {
    // Non-UTF-8 file names exist on Linux filesystems (APFS rejects them, so
    // this can only run there). Such a path can't match any ASCII exclusion —
    // it must stay counted as source, byte-exact.
    use std::os::unix::ffi::OsStrExt;
    let dir = temp_dir("f27_non_utf8");
    git(&dir, &["init", "-q"]);
    git(&dir, &["config", "user.email", "t@t"]);
    git(&dir, &["config", "user.name", "t"]);
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9.txt"); // latin-1 é
    fs::write(dir.join(name), "v1").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "base"]);
    let fp1 = git_source_tree_fingerprint(&dir).expect("fingerprint");
    fs::write(dir.join(name), "v2").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "change"]);
    assert_ne!(
        git_source_tree_fingerprint(&dir).unwrap(),
        fp1,
        "a non-UTF-8 path's change must be tracked"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn compute_step_checksums_handles_source_tree_sentinel() {
    let kronn_root = PathBuf::from(crate::BACKEND_DIR)
        .parent()
        .unwrap()
        .to_path_buf();
    let checksums = compute_step_checksums(&kronn_root, &["__GIT_SOURCE_TREE__"]);
    let fp = checksums
        .get("__GIT_SOURCE_TREE__")
        .expect("source-tree key present");
    assert_eq!(fp.len(), 64, "SHA-256 hex is 64 chars");
    assert!(fp.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn stable_fingerprint_rejects_deterministic_between_read_mutation() {
    let dir = temp_dir("f27_quiescence_mutation");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("src.rs"), "v1").unwrap();

    let result = stable_source_tree_fingerprint_test_hook(&dir, || {
        fs::write(dir.join("src.rs"), "v2").unwrap();
    });

    assert!(result.unwrap_err().contains("quiescence"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn mapping_reuses_frozen_source_tree_without_rescanning() {
    let dir = temp_dir("f27_snapshot_reuse");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("src.rs"), "before").unwrap();
    let frozen = git_source_tree_fingerprint(&dir).unwrap();
    fs::write(dir.join("src.rs"), "after").unwrap();
    let current = git_source_tree_fingerprint(&dir).unwrap();
    assert_ne!(current, frozen);

    let checksums =
        compute_step_checksums_from_snapshot(&dir, &["__GIT_SOURCE_TREE__"], Some(&frozen));

    assert_eq!(checksums.get("__GIT_SOURCE_TREE__"), Some(&frozen));
    assert_ne!(checksums.get("__GIT_SOURCE_TREE__"), Some(&current));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn post_publish_mutation_restores_previous_baseline_byte_exact() {
    let dir = temp_dir("f27_publish_rollback");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("src.rs"), "stable").unwrap();
    let frozen = git_source_tree_fingerprint(&dir).unwrap();
    let old = vec![ChecksumMapping {
        ai_file: "docs/old.md".into(),
        audit_step: 1,
        sources: vec!["src.rs".into()],
        checksums: BTreeMap::from([("src.rs".into(), "old".into())]),
    }];
    write_checksums_file(&dir, &old, &[]).unwrap();
    let path = dir.join("docs/checksums.json");
    let previous = fs::read(&path).unwrap();
    let replacement = vec![ChecksumMapping {
        ai_file: "docs/new.md".into(),
        audit_step: 2,
        sources: vec!["__GIT_SOURCE_TREE__".into()],
        checksums: BTreeMap::from([("__GIT_SOURCE_TREE__".into(), frozen.clone())]),
    }];

    let error =
        write_checksums_file_fail_closed_test_hook(&dir, &replacement, Some(&frozen), || {
            fs::write(dir.join("src.rs"), "mutated-after-publish").unwrap()
        })
        .unwrap_err();

    assert!(error.contains("previous baseline restored"));
    assert_eq!(fs::read(&path).unwrap(), previous);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn post_publish_mutation_never_clobbers_a_concurrent_baseline_writer() {
    let dir = temp_dir("f27_publish_concurrent_writer");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("src.rs"), "stable").unwrap();
    let frozen = git_source_tree_fingerprint(&dir).unwrap();
    let replacement = vec![ChecksumMapping {
        ai_file: "docs/new.md".into(),
        audit_step: 2,
        sources: vec!["__GIT_SOURCE_TREE__".into()],
        checksums: BTreeMap::from([("__GIT_SOURCE_TREE__".into(), frozen.clone())]),
    }];
    let path = dir.join("docs/checksums.json");

    let error =
        write_checksums_file_fail_closed_test_hook(&dir, &replacement, Some(&frozen), || {
            fs::write(dir.join("src.rs"), "mutated-after-publish").unwrap();
            fs::write(&path, "concurrent-writer").unwrap();
        })
        .unwrap_err();

    assert!(error.contains("rollback failed"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "concurrent-writer");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn empty_sources_returns_empty_checksums() {
    let dir = temp_dir("empty_sources");
    fs::create_dir_all(&dir).unwrap();

    let checksums = compute_step_checksums(&dir, &[]);
    assert!(
        checksums.is_empty(),
        "empty sources should return empty BTreeMap"
    );

    let _ = fs::remove_dir_all(&dir);
}

// ── sha256_of_bytes — pin the hex contract ──────────────────────────────

#[test]
fn sha256_of_bytes_known_vector_empty_string() {
    // RFC test vector: SHA-256(empty) = e3b0c44298fc1c149afbf4c8996fb924
    //                                   27ae41e4649b934ca495991b7852b855
    assert_eq!(
        sha256_of_bytes(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    );
}

#[test]
fn sha256_of_bytes_known_vector_abc() {
    // Standard SHA-256(b"abc") test vector.
    assert_eq!(
        sha256_of_bytes(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    );
}

#[test]
fn sha256_of_bytes_unicode_does_not_panic() {
    // Hashing UTF-8 bytes of a non-ASCII string — verifies the byte-level
    // hash treats text as bytes, not code points.
    let hex = sha256_of_bytes("éèàç中".as_bytes());
    assert_eq!(hex.len(), 64, "SHA-256 hex is always 64 chars");
    assert!(
        hex.chars().all(|c| c.is_ascii_hexdigit()),
        "all hex chars must be valid"
    );
}

#[test]
fn sha256_of_bytes_one_byte_diff_changes_hash() {
    // Avalanche : flipping one bit must flip ~half the hash bits.
    let a = sha256_of_bytes(b"hello world");
    let b = sha256_of_bytes(b"hello worlD");
    assert_ne!(a, b);
    // At least 20 hex chars must differ — looser than the strict ~32 for
    // avalanche but safely above the "single-char change" floor.
    let diff = a.chars().zip(b.chars()).filter(|(x, y)| x != y).count();
    assert!(
        diff > 20,
        "avalanche should change many hex chars, got diff={diff}"
    );
}

// ── matches_simple_glob — pin pattern matching contract ─────────────────

#[test]
fn glob_star_matches_everything() {
    assert!(matches_simple_glob("*", "any"));
    assert!(matches_simple_glob("*", ""));
    assert!(matches_simple_glob("*", "a/b/c.rs"));
}

#[test]
fn glob_no_wildcard_is_exact_match() {
    assert!(matches_simple_glob("foo.rs", "foo.rs"));
    assert!(!matches_simple_glob("foo.rs", "bar.rs"));
    assert!(!matches_simple_glob("foo.rs", "foo.rs.bak"));
    assert!(!matches_simple_glob("foo.rs", "prefix-foo.rs"));
}

#[test]
fn glob_single_star_in_middle() {
    // `*.md` — suffix match.
    assert!(matches_simple_glob("*.md", "README.md"));
    assert!(matches_simple_glob("*.md", ".md"));
    assert!(matches_simple_glob("*.md", "a.md"));
    assert!(!matches_simple_glob("*.md", "README.txt"));
    assert!(!matches_simple_glob("*.md", "README.md.bak"));
}

#[test]
fn glob_prefix_and_suffix() {
    // `TD-*.md` — prefix + suffix.
    assert!(matches_simple_glob("TD-*.md", "TD-001.md"));
    assert!(
        matches_simple_glob("TD-*.md", "TD-.md"),
        "zero-char middle still matches"
    );
    assert!(!matches_simple_glob("TD-*.md", "001.md"));
    assert!(!matches_simple_glob("TD-*.md", "TD-001"));
}

#[test]
fn glob_too_short_name_for_prefix_plus_suffix() {
    // Pattern requires at least prefix + suffix length — name shorter than
    // that must not match (even if endswith is technically true).
    assert!(!matches_simple_glob("abc*xyz", "ab"));
    assert!(!matches_simple_glob("abc*xyz", "yz"));
    // Exactly prefix + suffix : matches (the `*` matched zero chars).
    assert!(matches_simple_glob("abc*xyz", "abcxyz"));
}

#[test]
fn glob_multiple_stars_falls_back_to_exact_match() {
    // The current impl only handles 0 or 1 `*`. Multi-star patterns fall
    // back to exact-match — pinning this behaviour so the fallback path
    // isn't silently broken.
    assert!(
        matches_simple_glob("a*b*c", "a*b*c"),
        "fallback is exact match on multi-star"
    );
    assert!(!matches_simple_glob("a*b*c", "aXbYc"));
}

#[cfg(unix)] // asserts POSIX mode bits, which Windows does not have
#[test]
fn failed_checksums_write_preserves_the_previous_manifest() {
    // Codex lot-2 #4 — a truncating fs::write could corrupt the manifest:
    // read_checksums_file then returned None and the whole drift scope
    // silently disappeared. With the atomic sibling-temp+rename, a write
    // failure leaves the previous valid manifest byte-intact.
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("atomic_manifest");
    let docs = dir.join("docs");
    fs::create_dir_all(&docs).unwrap();
    let mapping = ChecksumMapping {
        ai_file: "docs/repo-map.md".into(),
        audit_step: 3,
        sources: vec!["src/main.rs".into()],
        checksums: BTreeMap::new(),
    };
    write_checksums_file(&dir, std::slice::from_ref(&mapping), &[]).unwrap();
    let before = fs::read(docs.join("checksums.json")).unwrap();

    // Make docs/ read-only: the sibling temp file cannot be created.
    let mut perms = fs::metadata(&docs).unwrap().permissions();
    perms.set_mode(0o555);
    fs::set_permissions(&docs, perms).unwrap();
    let err = write_checksums_file(&dir, &[mapping], &[]).unwrap_err();
    assert!(
        err.contains("temp") || err.contains("denied") || err.contains("write"),
        "{err}"
    );

    let mut restore = fs::metadata(&docs).unwrap().permissions();
    restore.set_mode(0o755);
    fs::set_permissions(&docs, restore).unwrap();
    assert_eq!(
        fs::read(docs.join("checksums.json")).unwrap(),
        before,
        "the previous valid manifest must survive byte-for-byte"
    );
    assert!(read_checksums_file(&dir).is_some(), "and still parse");
    let _ = fs::remove_dir_all(&dir);
}

fn audited_project(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    let checksums = compute_step_checksums(&dir, &["src/main.rs"]);
    write_checksums_file(
        &dir,
        &[ChecksumMapping {
            ai_file: "ai/audit.md".to_string(),
            audit_step: 1,
            sources: vec!["src/main.rs".to_string()],
            checksums,
        }],
        &[],
    )
    .unwrap();
    dir
}

fn check_drift_cached(path: &std::path::Path) -> DriftResult {
    cached_audit_views(path, || {
        Ok(AuditViews {
            drift: check_drift(path),
            plan: Default::default(),
        })
    })
    .unwrap()
    .drift
    .clone()
}

#[test]
fn cached_drift_is_reused_until_a_source_changes() {
    // KT-987 — the Projects page asked for drift per audited project on every
    // refresh, re-hashing every source each time.
    let dir = audited_project("cached_reuse");
    assert!(check_drift_cached(&dir).stale_sections.is_empty());
    assert!(check_drift_cached(&dir).stale_sections.is_empty());
    fs::write(dir.join("src/main.rs"), "fn main() { changed(); }").unwrap();

    assert_eq!(drift_computations(&dir), 1);
    assert_eq!(check_drift_cached(&dir).stale_sections.len(), 1);
    assert_eq!(drift_computations(&dir), 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cached_drift_recomputes_as_soon_as_an_audit_rewrites_the_manifest() {
    let dir = audited_project("cached_manifest_change");
    assert!(check_drift_cached(&dir).stale_sections.is_empty());

    fs::write(dir.join("src/main.rs"), "fn main() { changed(); }").unwrap();
    let manifest = crate::core::scanner::detect_docs_dir(&dir).join("checksums.json");
    let later =
        fs::metadata(&manifest).unwrap().modified().unwrap() + std::time::Duration::from_secs(5);
    fs::File::options()
        .write(true)
        .open(&manifest)
        .unwrap()
        .set_modified(later)
        .unwrap();

    assert_eq!(check_drift_cached(&dir).stale_sections.len(), 1);
    assert_eq!(drift_computations(&dir), 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_edit_during_inspection_prevents_reuse() {
    let dir = audited_project("cached_edit");
    let result = cached_audit_views(&dir, || {
        let drift = check_drift(&dir);
        fs::write(dir.join("src/main.rs"), "fn main() { changed(); }").unwrap();
        Ok(AuditViews {
            drift,
            plan: Default::default(),
        })
    })
    .unwrap();
    assert!(result.drift.stale_sections.is_empty());
    assert_eq!(check_drift_cached(&dir).stale_sections.len(), 1);
    assert_eq!(drift_computations(&dir), 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_drift_requests_for_one_project_compute_it_once() {
    let dir = audited_project("cached_concurrent");
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| check_drift_cached(&dir));
        }
    });
    assert_eq!(drift_computations(&dir), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn head_and_branch_are_read_from_git_and_unknown_outside() {
    let dir = temp_dir("head_and_branch");
    assert_eq!(git_head_and_branch(&dir), (None, None));
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "t@t"]);
    git(&dir, &["config", "user.name", "t"]);
    fs::write(dir.join("a.txt"), "a").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "a"]);
    let (head, branch) = git_head_and_branch(&dir);
    assert_eq!(head.map(|h| h.len()), Some(40));
    assert_eq!(branch.as_deref(), Some("main"));
    let _ = fs::remove_dir_all(&dir);
}

/// KT-1595: the baseline is published right after an agent ran; a docs folder
/// swapped for a link between the walk and the write never receives it.
#[cfg(unix)] // swaps a folder for a symlink (std::os::unix)
#[test]
fn a_docs_folder_swapped_after_the_walk_never_receives_the_baseline() {
    use crate::core::fs_guard::swap_probe;
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("repo");
    fs::create_dir_all(project.join("docs")).unwrap();
    let external = tempfile::tempdir().unwrap();
    swap_probe::arm(&project.join("docs"), external.path());
    let result = publish_checksums_file(&project, &[]);
    assert!(swap_probe::fired(), "the swap really happened");
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fs::read_dir(external.path()).unwrap().count(), 0);
    assert!(project.join("docs.moved/checksums.json").is_file());
}

/// KT-1595 round 12: the source-tree fingerprint, taken right after an agent
/// ran in the project, never runs the file-system monitor its configuration
/// names.
#[cfg(unix)] // runs a `#!/bin/sh` fixture as a program
#[test]
fn the_source_tree_fingerprint_runs_no_program_the_repository_names() {
    use crate::core::cmd::hostile_git::{git, marker_program, repo};
    let dir = repo();
    let (program, marker) = marker_program(dir.path());
    git(dir.path(), &["config", "core.fsmonitor", &program]);
    assert!(git_source_tree_fingerprint(dir.path()).is_some());
    assert!(!marker.exists(), "the fsmonitor hook ran");
}

/// KT-1595 round 13: the fingerprint, taken right after an agent ran, never
/// blocks on what the agent left: a tracked file replaced by a FIFO, a root
/// AGENTS.md / CLAUDE.md that is a link to a FIFO.
#[cfg(unix)] // makes a FIFO through libc
#[test]
fn a_fifo_left_by_the_agent_never_blocks_the_fingerprint() {
    use crate::core::cmd::hostile_git::{git, repo};
    use std::os::unix::ffi::OsStrExt;
    let dir = repo();
    let mkfifo = |path: &Path| {
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    };
    fs::write(dir.path().join("CLAUDE.md"), "# Claude\n").unwrap();
    git(dir.path(), &["add", "CLAUDE.md"]);
    git(dir.path(), &["commit", "-q", "-m", "claude"]);
    fs::remove_file(dir.path().join("a.txt")).unwrap();
    mkfifo(&dir.path().join("a.txt"));
    mkfifo(&dir.path().join(".git/pipe"));
    fs::remove_file(dir.path().join("CLAUDE.md")).unwrap();
    std::os::unix::fs::symlink(dir.path().join(".git/pipe"), dir.path().join("CLAUDE.md")).unwrap();
    let project = dir.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(git_source_tree_fingerprint(&project));
    });
    let fingerprint = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the fingerprint blocked on a FIFO");
    assert!(fingerprint.is_some());
}

/// KT-1595 round 14: a huge sparse file the agent leaves (untracked, no disk
/// space used) never stalls the fingerprint: past the size cap it is recorded
/// by its size and time, never read.
#[cfg(unix)] // set_len leaves a sparse hole only on POSIX file systems
#[test]
fn a_huge_sparse_file_never_stalls_the_fingerprint() {
    use crate::core::cmd::hostile_git::repo;
    let dir = repo();
    fs::File::create(dir.path().join("big.bin"))
        .unwrap()
        .set_len(1 << 40)
        .unwrap();
    let project = dir.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(git_source_tree_fingerprint(&project));
    });
    let fingerprint = rx
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the fingerprint read a 1 TiB sparse file");
    assert!(fingerprint.is_some());
}

/// KT-1595 round 15: a file past the read cap is fingerprinted by its content
/// (size + hash of its first bytes), never by its time: the same bytes written
/// again, or another clone, give the same fingerprint.
#[test]
fn a_large_file_keeps_its_fingerprint_when_only_its_time_changes() {
    use crate::core::cmd::hostile_git::{git, repo};
    let dir = repo();
    let big = dir.path().join("big.bin");
    fs::File::create(&big)
        .unwrap()
        .set_len(FINGERPRINT_CONTENT_MAX + 1)
        .unwrap();
    git(dir.path(), &["add", "big.bin"]);
    git(dir.path(), &["commit", "-q", "-m", "big"]);
    let before = git_source_tree_fingerprint(dir.path()).unwrap();
    fs::File::options()
        .write(true)
        .open(&big)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
        .unwrap();
    assert_eq!(git_source_tree_fingerprint(dir.path()).unwrap(), before);
}

#[test]
fn source_tree_fingerprint_excludes_a_nested_docs_folder_but_not_a_root_folder_of_its_name() {
    // With the docs in `docs/kronn`, publishing `docs/kronn/checksums.json`
    // used to move the fingerprint (only `kronn` was excluded), so the
    // baseline publication check always failed; and a root `kronn/` folder
    // of the project was taken for Kronn's own output.
    let dir = temp_dir("nested_docs_fingerprint");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("app.js"), "console.log(1)").unwrap();
    let path = dir.to_string_lossy().into_owned();
    crate::core::docs_location::set_project_override(&path, Some("docs/kronn"));
    let before = git_source_tree_fingerprint(&dir).expect("fingerprint");

    fs::create_dir_all(dir.join("docs/kronn")).unwrap();
    fs::write(dir.join("docs/kronn/checksums.json"), "{}").unwrap();
    let after_publication = git_source_tree_fingerprint(&dir);

    fs::create_dir_all(dir.join("kronn")).unwrap();
    fs::write(dir.join("kronn/main.rs"), "fn main() {}").unwrap();
    let after_source = git_source_tree_fingerprint(&dir);
    crate::core::docs_location::set_project_override(&path, None);

    assert_eq!(after_publication.as_deref(), Some(before.as_str()));
    assert_ne!(after_source.as_deref(), Some(before.as_str()));
}
