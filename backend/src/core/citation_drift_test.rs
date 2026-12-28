use super::*;
use std::fs;

#[test]
fn moving_a_symbol_keeps_its_fingerprint_and_removing_it_breaks_the_citation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("code.rs");
    fs::write(&path, "fn alpha() {}\nfn beta() {}\n").unwrap();
    let cites = doc_anchors("[src: file: code.rs#alpha] [src: file: code.rs#beta]");
    assert_eq!(cites.len(), 2);
    assert_eq!(cites[0].cite, "code.rs#alpha");
    let fp = fingerprint(dir.path(), &cites[0], &mut Definitions::default()).unwrap();
    fs::write(&path, "\n\nfn alpha() {}\n").unwrap();
    let moved = evaluate_citation(dir.path(), &fp, &mut Definitions::default());
    assert_eq!(moved.state, CitationState::Unchanged);
    assert_eq!(moved.current_line, Some(3));
    fs::write(&path, "fn alpha(v: u8) {}\n").unwrap();
    assert_eq!(
        evaluate_citation(dir.path(), &fp, &mut Definitions::default()).state,
        CitationState::Changed
    );
    fs::write(&path, "// alpha()\n").unwrap();
    assert_eq!(
        evaluate_citation(dir.path(), &fp, &mut Definitions::default()).state,
        CitationState::Removed
    );
    assert!(probe_unrecorded(dir.path(), &cites[0], &mut Definitions::default()).is_broken());
}

fn git(dir: &Path, args: &[&str]) {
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

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

const SOURCE: &str = "\
fn alpha() {
    let retries = 3;
}

fn beta() {
    let timeout_ms = 2500;
}

fn gamma() {
    let feature_flag = true;
}
";

/// A repo whose `docs/architecture.md` cites lines 2, 6 and 10 of `src/lib.rs`,
/// and whose `docs/glossary.md` cites line 6 only. One commit.
fn fixture() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.email", "t@t"]);
    git(dir, &["config", "user.name", "t"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::write(dir.join("src/lib.rs"), SOURCE).unwrap();
    fs::write(dir.join("README.md"), "readme\n").unwrap();
    fs::write(dir.join("docs/AGENTS.md"), "# Agents\n").unwrap();
    fs::write(
        dir.join("docs/architecture.md"),
        "# Architecture\n\
         Retries are three [src: src/lib.rs:2].\n\
         The timeout is 2.5 s [src: src/lib.rs:6].\n\
         A feature flag exists [src: file: src/lib.rs:10].\n\
         The readme exists [src: README.md].\n",
    )
    .unwrap();
    fs::write(
        dir.join("docs/glossary.md"),
        "# Glossary\nTimeout [src: src/lib.rs:6].\n",
    )
    .unwrap();
    commit_all(dir, "init");
    tmp
}

fn mapping(ai_file: &str, step: usize, project: &Path) -> crate::core::checksums::ChecksumMapping {
    crate::core::checksums::ChecksumMapping {
        ai_file: ai_file.to_string(),
        audit_step: step,
        sources: vec!["__GIT_SOURCE_TREE__".to_string()],
        checksums: crate::core::checksums::compute_step_checksums(
            project,
            &["__GIT_SOURCE_TREE__"],
        ),
    }
}

fn edit_source(dir: &Path, f: impl FnOnce(&mut Vec<String>)) {
    let mut lines: Vec<String> = fs::read_to_string(dir.join("src/lib.rs"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    f(&mut lines);
    fs::write(dir.join("src/lib.rs"), lines.join("\n") + "\n").unwrap();
}

fn states(report: &CitationDriftReport, doc: &str) -> Vec<(String, CitationState)> {
    report
        .section(doc)
        .unwrap()
        .citations
        .iter()
        .map(|c| (c.cite.clone(), c.state))
        .collect()
}

#[test]
fn recording_writes_paths_lines_and_digests_only() {
    let tmp = fixture();
    record_all(tmp.path()).unwrap();
    let raw = fs::read_to_string(tmp.path().join("docs/citations.json")).unwrap();
    assert!(!raw.contains("timeout_ms"), "no cited content is stored");
    let file = read_strict(tmp.path()).unwrap().unwrap();
    let arch = &file.docs["docs/architecture.md"];
    assert_eq!(arch.reason, RecordReason::Validation);
    let cites: Vec<&str> = arch.citations.iter().map(|c| c.cite.as_str()).collect();
    assert_eq!(
        cites,
        ["src/lib.rs:2", "src/lib.rs:6", "src/lib.rs:10", "README.md"]
    );
    assert!(arch.citations[0]
        .sha256
        .as_deref()
        .is_some_and(|h| h.len() == 64));
    assert_eq!(arch.citations[3].line, None, "a bare path has no line");
    let report = check(tmp.path());
    assert_eq!(report.sources_state, SourcesState::Clean);
    assert_eq!(report.unchanged_count, 5);
}

// KT-1311 — a doc whose banner was cut inside a marker still records every
// citation after it.
#[test]
fn a_banner_truncated_mid_marker_does_not_blind_the_doc() {
    let tmp = fixture();
    let dir = tmp.path();
    let cut = "<!-- kronn:partial-step -->\n> Partial document (gate: [src: file: .github/wor).\n\
               <!-- kronn:partial-step:end -->\n\n";
    let body = fs::read_to_string(dir.join("docs/architecture.md")).unwrap();
    fs::write(dir.join("docs/architecture.md"), format!("{cut}{body}")).unwrap();
    record_all(dir).unwrap();
    let file = read_strict(dir).unwrap().unwrap();
    let cites: Vec<&str> = file.docs["docs/architecture.md"]
        .citations
        .iter()
        .map(|c| c.cite.as_str())
        .collect();
    assert_eq!(
        cites,
        ["src/lib.rs:2", "src/lib.rs:6", "src/lib.rs:10", "README.md"]
    );
}

// KT-1311 — a marker of a kind Kronn does not know is not a path.
#[test]
fn an_unknown_kind_marker_is_no_file_citation() {
    let content = "Recent work [src: command: git log --oneline -5].\n\
                   Real one [src: src/lib.rs:2].\n";
    let labels: Vec<String> = cite_labels(content).into_iter().collect();
    assert_eq!(labels, ["src/lib.rs:2"]);
}

#[test]
fn commit_touching_no_cited_line_marks_nothing_stale() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    let mappings = [
        mapping("docs/architecture.md", 3, dir),
        mapping("docs/glossary.md", 2, dir),
    ];
    crate::core::checksums::write_checksums_file(dir, &mappings, &[]).unwrap();

    // A new file and an edit on an uncited line: the whole-tree sentinel moves.
    edit_source(dir, |l| l[0] = "fn alpha() { // entry".to_string());
    fs::write(dir.join("src/other.rs"), "pub fn other() {}\n").unwrap();
    commit_all(dir, "unrelated");

    let drift = crate::core::checksums::check_drift(dir);
    assert!(
        drift.stale_sections.is_empty(),
        "{:?}",
        drift.stale_sections
    );
    assert_eq!(drift.fresh_sections.len(), 2);
    assert_eq!(drift.sources_state, SourcesState::Clean);
}

#[test]
fn legacy_section_without_fingerprints_keeps_tree_drift() {
    let tmp = fixture();
    let dir = tmp.path();
    crate::core::checksums::write_checksums_file(
        dir,
        &[mapping("docs/architecture.md", 3, dir)],
        &[],
    )
    .unwrap();
    // A baseline from before per-citation drift: no citations.json.
    assert!(!dir.join("docs/citations.json").exists());
    fs::write(dir.join("src/other.rs"), "pub fn other() {}\n").unwrap();
    commit_all(dir, "unrelated");
    let drift = crate::core::checksums::check_drift(dir);
    assert_eq!(drift.stale_sections.len(), 1);
    assert_eq!(drift.sources_state, SourcesState::Unknown);
}

#[test]
fn modified_cited_line_marks_its_section_stale_and_names_it() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    crate::core::checksums::write_checksums_file(
        dir,
        &[
            mapping("docs/architecture.md", 3, dir),
            mapping("docs/glossary.md", 2, dir),
        ],
        &[],
    )
    .unwrap();
    // Re-indenting is not a change; a new value is.
    edit_source(dir, |l| {
        l[1] = "\t\tlet   retries = 3;".to_string();
        l[5] = "    let timeout_ms = 9000;".to_string();
    });
    commit_all(dir, "timeout");

    let report = check(dir);
    assert_eq!(report.sources_state, SourcesState::NeedsReverification);
    assert_eq!(
        states(&report, "docs/architecture.md"),
        [("src/lib.rs:6".to_string(), CitationState::Changed)]
    );
    let drift = crate::core::checksums::check_drift(dir);
    let stale: Vec<(&str, &Vec<String>)> = drift
        .stale_sections
        .iter()
        .map(|s| (s.ai_file.as_str(), &s.changed_sources))
        .collect();
    assert_eq!(stale.len(), 2, "both docs cite line 6: {stale:?}");
    assert_eq!(stale[0].1, &vec!["src/lib.rs:6 (changed)".to_string()]);
    assert_eq!(drift.broken_citations, 2);
}

#[test]
fn deleted_cited_lines_are_reported() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    // Remove `gamma` entirely: line 10 is now past the end of the file.
    edit_source(dir, |l| l.truncate(8));
    commit_all(dir, "drop gamma");
    let report = check(dir);
    assert_eq!(
        states(&report, "docs/architecture.md"),
        [("src/lib.rs:10".to_string(), CitationState::Removed)]
    );
    // Deleting the file breaks every citation of it, bare path included.
    fs::remove_file(dir.join("README.md")).unwrap();
    commit_all(dir, "drop readme");
    let report = check(dir);
    assert!(states(&report, "docs/architecture.md")
        .contains(&("README.md".to_string(), CitationState::FileMissing)));
}

#[test]
fn a_range_ending_on_the_empty_line_after_the_last_newline_is_tracked() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(dir.join("a.yml"), "one: 1\ntwo: 2\n").unwrap();
    fs::write(dir.join("b.yml"), "one: 1\ntwo: 2").unwrap();
    fs::write(
        dir.join("docs/ends.md"),
        "# Ends\nAll of a [src: file: a.yml:1-3].\nAll of b [src: file: b.yml:1-3].\n",
    )
    .unwrap();
    commit_all(dir, "yaml");
    record_all(dir).unwrap();
    let file = read_strict(dir).unwrap().unwrap();
    let ends = &file.docs["docs/ends.md"];
    // `a.yml` ends with a newline, so Read shows line 3 (empty): hashed, and
    // evaluated as unchanged rather than "the file is now shorter".
    assert!(ends.citations[0].sha256.is_some());
    // `b.yml` has no trailing newline: 3 is past its end, as before.
    assert!(ends.citations[1].sha256.is_none());
    let report = check(dir);
    assert_eq!(
        states(&report, "docs/ends.md"),
        [("b.yml:1-3".to_string(), CitationState::Removed)]
    );
    // The real content of `a.yml` still drifts a recorded N+1 citation.
    fs::write(dir.join("a.yml"), "one: 1\ntwo: 22\n").unwrap();
    commit_all(dir, "edit a");
    let report = check(dir);
    assert!(states(&report, "docs/ends.md")
        .contains(&("a.yml:1-3".to_string(), CitationState::Changed)));
    // Dropping a line takes the cited end past the new last line: removed.
    fs::write(dir.join("a.yml"), "one: 1\n").unwrap();
    commit_all(dir, "shrink a");
    let report = check(dir);
    assert!(states(&report, "docs/ends.md")
        .contains(&("a.yml:1-3".to_string(), CitationState::Removed)));
}

#[test]
fn deleted_line_in_the_middle_is_changed_not_moved() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |l| {
        l.remove(5);
    });
    let report = check(dir);
    let arch = states(&report, "docs/architecture.md");
    assert!(
        arch.contains(&("src/lib.rs:6".to_string(), CitationState::Changed)),
        "{arch:?}"
    );
    // Line 10 slid up by one: same content, re-anchored.
    assert!(
        arch.contains(&("src/lib.rs:10".to_string(), CitationState::Moved)),
        "{arch:?}"
    );
}

#[test]
fn moved_line_is_reanchored_not_stale() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    crate::core::checksums::write_checksums_file(
        dir,
        &[mapping("docs/architecture.md", 3, dir)],
        &[],
    )
    .unwrap();
    edit_source(dir, |l| {
        for i in 0..4 {
            l.insert(0, format!("// header {i}"));
        }
    });
    commit_all(dir, "header");
    let report = check(dir);
    assert_eq!(report.sources_state, SourcesState::Clean);
    let section = report.section("docs/architecture.md").unwrap();
    let moved: Vec<(String, Option<usize>)> = section
        .citations
        .iter()
        .map(|c| (c.cite.clone(), c.current_line))
        .collect();
    assert_eq!(
        moved,
        [
            ("src/lib.rs:2".to_string(), Some(6)),
            ("src/lib.rs:6".to_string(), Some(10)),
            ("src/lib.rs:10".to_string(), Some(14)),
        ]
    );
    assert!(crate::core::checksums::check_drift(dir)
        .stale_sections
        .is_empty());
}

#[test]
fn selective_normalization_matches_the_full_digest_at_both_window_edges() {
    let source = "let   count = 1234;\n\treturn count;\n";
    let all: Vec<_> = source.lines().map(normalize_line).collect();
    let hash = block_hash(&all);
    let padding = "// padding\n".repeat(REANCHOR_WINDOW);
    let text = format!("{padding}{source}{padding}");
    let start = REANCHOR_WINDOW + 1;
    let last = crate::core::anti_halluc::last_citable_line(&text);
    assert_eq!(cited_block(&text, last, start, start + 1).unwrap(), all);
    assert_eq!(find_moved(&text, 1, 2, &hash), Some(start));
    assert_eq!(find_moved(&text, last - 2, last - 1, &hash), Some(start));
    assert_eq!(find_moved(&text, last - 1, last, &hash), None);
}

#[test]
fn move_beyond_the_window_is_a_change() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |l| {
        for i in 0..=REANCHOR_WINDOW {
            l.insert(0, format!("// pad {i}"));
        }
    });
    let report = check(dir);
    assert!(states(&report, "docs/architecture.md")
        .iter()
        .all(|(_, s)| *s == CitationState::Changed));
}

#[test]
fn trivial_line_is_never_reanchored() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(
        dir.join("docs/glossary.md"),
        "# Glossary\nEnd of alpha [src: src/lib.rs:3].\n",
    )
    .unwrap();
    record_all(dir).unwrap();
    // Line 3 `}` becomes code; another `}` sits four lines below.
    edit_source(dir, |l| l[2] = "    retries + 1 }".to_string());
    let report = check(dir);
    assert_eq!(
        states(&report, "docs/glossary.md"),
        [("src/lib.rs:3".to_string(), CitationState::Changed)]
    );
}

#[test]
fn acknowledgement_refreshes_one_section_without_rewriting_the_doc() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    crate::core::checksums::write_checksums_file(
        dir,
        &[
            mapping("docs/architecture.md", 3, dir),
            mapping("docs/glossary.md", 2, dir),
        ],
        &[],
    )
    .unwrap();
    edit_source(dir, |l| {
        l[5] = "    let timeout_ms = 2500; // ms".to_string()
    });
    commit_all(dir, "comment");
    let doc_before = fs::read(dir.join("docs/glossary.md")).unwrap();
    let doc_mtime = fs::metadata(dir.join("docs/glossary.md"))
        .unwrap()
        .modified()
        .unwrap();

    let section = acknowledge(dir, "docs/glossary.md").unwrap();
    assert!(!section.stale);
    assert_eq!(section.reason, RecordReason::Acknowledged);
    assert_eq!(fs::read(dir.join("docs/glossary.md")).unwrap(), doc_before);
    assert_eq!(
        fs::metadata(dir.join("docs/glossary.md"))
            .unwrap()
            .modified()
            .unwrap(),
        doc_mtime
    );
    let drift = crate::core::checksums::check_drift(dir);
    let stale: Vec<&str> = drift
        .stale_sections
        .iter()
        .map(|s| s.ai_file.as_str())
        .collect();
    assert_eq!(
        stale,
        ["docs/architecture.md"],
        "only the acknowledged section is fresh"
    );
}

#[test]
fn acknowledgement_refuses_paths_outside_the_docs() {
    let tmp = fixture();
    for doc in [
        "src/lib.rs",
        "../x.md",
        "/etc/hosts",
        "docs/../README.md",
        "docs/missing.md",
        "docs",
    ] {
        assert!(acknowledge(tmp.path(), doc).is_err(), "{doc}");
    }
    assert!(!tmp.path().join("docs/citations.json").exists());
}

#[test]
fn badge_is_revoked_then_restored_without_a_new_audit() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    crate::core::kronn_state::mark_validated(dir).unwrap();
    assert_eq!(check(dir).sources_state, SourcesState::Clean);

    edit_source(dir, |l| l[9] = "    let feature_flag = false;".to_string());
    commit_all(dir, "flip flag");
    assert_eq!(check(dir).sources_state, SourcesState::NeedsReverification);
    // The dated milestone stays: "audit complete" and "sources clean" are distinct.
    assert!(crate::core::kronn_state::read(dir)
        .unwrap()
        .validated_at
        .is_some());

    // Reverting the line restores the badge, no audit, no acknowledgement.
    edit_source(dir, |l| l[9] = "    let feature_flag = true;".to_string());
    commit_all(dir, "revert flag");
    assert_eq!(check(dir).sources_state, SourcesState::Clean);

    // Or the break is acknowledged after a human check.
    edit_source(dir, |l| l[9] = "    let feature_flag = !false;".to_string());
    assert_eq!(check(dir).sources_state, SourcesState::NeedsReverification);
    acknowledge(dir, "docs/architecture.md").unwrap();
    assert_eq!(check(dir).sources_state, SourcesState::Clean);
}

#[test]
fn audit_rerecords_only_the_docs_it_rewrote() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |l| l[5] = "    let timeout_ms = 1;".to_string());
    // The partial run rewrote the glossary only.
    fs::write(
        dir.join("docs/glossary.md"),
        "# Glossary\nTimeout [src: src/lib.rs:6]\n",
    )
    .unwrap();
    record_after_audit(dir, &["docs/glossary.md".to_string()]).unwrap();
    let report = check(dir);
    assert!(!report.section("docs/glossary.md").unwrap().stale);
    assert!(
        report.section("docs/architecture.md").unwrap().stale,
        "an untouched doc keeps its validation fingerprints"
    );
    let file = read_strict(dir).unwrap().unwrap();
    assert_eq!(file.docs["docs/glossary.md"].reason, RecordReason::Audit);
    assert_eq!(
        file.docs["docs/architecture.md"].reason,
        RecordReason::Validation
    );
}

#[test]
fn an_audit_never_acknowledges_a_doc_edited_outside_the_run() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |l| l[5] = "    let timeout_ms = 1;".to_string());
    // Edited by hand, its broken citation kept; the run rewrote the glossary.
    let arch = dir.join("docs/architecture.md");
    let edited = fs::read_to_string(&arch).unwrap() + "A note added by hand.\n";
    fs::write(&arch, edited).unwrap();
    fs::write(
        dir.join("docs/glossary.md"),
        "# Glossary\nTimeout [src: src/lib.rs:6]\n",
    )
    .unwrap();
    fs::write(dir.join("docs/new-by-hand.md"), "New [src: src/lib.rs:6]\n").unwrap();
    record_after_audit(dir, &["docs/glossary.md".to_string()]).unwrap();

    let report = check(dir);
    let section = report.section("docs/architecture.md").unwrap();
    assert!(section.doc_changed && section.stale, "{section:?}");
    assert_eq!(
        states(&report, "docs/architecture.md"),
        [("src/lib.rs:6".to_string(), CitationState::Changed)]
    );
    assert!(!report.section("docs/glossary.md").unwrap().stale);
    let file = read_strict(dir).unwrap().unwrap();
    assert_eq!(
        file.docs["docs/architecture.md"].reason,
        RecordReason::Validation
    );
    assert!(
        !file.docs.contains_key("docs/new-by-hand.md"),
        "a doc no step wrote is not recorded by the run"
    );
}

#[test]
fn an_audit_that_rewrote_nothing_leaves_the_store_untouched() {
    let tmp = fixture();
    let dir = tmp.path();
    record_after_audit(dir, &[]).unwrap();
    assert!(!dir.join("docs/citations.json").exists());
    record_all(dir).unwrap();
    let before = fs::read(dir.join("docs/citations.json")).unwrap();
    fs::remove_file(dir.join("docs/glossary.md")).unwrap();
    record_after_audit(dir, &["docs/glossary.md".to_string()]).unwrap();
    assert_eq!(fs::read(dir.join("docs/citations.json")).unwrap(), before);
    assert!(check(dir).section("docs/glossary.md").unwrap().doc_missing);
}

#[test]
fn citation_removed_from_an_edited_doc_no_longer_counts() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |l| l[5] = "    let timeout_ms = 1;".to_string());
    fs::write(
        dir.join("docs/glossary.md"),
        "# Glossary\nTimeout [src: src/lib.rs:2].\n",
    )
    .unwrap();
    let section = check(dir).section("docs/glossary.md").cloned().unwrap();
    assert!(section.doc_changed);
    assert!(!section.stale);
    assert_eq!(section.unrecorded, ["src/lib.rs:2"]);
}

#[test]
fn malformed_store_reads_as_unknown_and_blocks_writers() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(dir.join("docs/citations.json"), "{ nope").unwrap();
    assert_eq!(check(dir).sources_state, SourcesState::Unknown);
    assert!(record_after_audit(dir, &["docs/glossary.md".to_string()]).is_err());
    assert!(acknowledge(dir, "docs/glossary.md").is_err());
    assert_eq!(
        fs::read_to_string(dir.join("docs/citations.json")).unwrap(),
        "{ nope"
    );
}

#[test]
fn secret_value_never_reaches_the_digest() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(dir.join("src/env.rs"), "API_SECRET=hunter2-very-secret\n").unwrap();
    fs::write(dir.join("docs/glossary.md"), "Secret [src: src/env.rs:1]\n").unwrap();
    record_all(dir).unwrap();
    fs::write(
        dir.join("src/env.rs"),
        "API_SECRET=another-value-entirely\n",
    )
    .unwrap();
    assert_eq!(check(dir).sources_state, SourcesState::Clean);
}

#[test]
fn citations_outside_the_project_are_not_tracked() {
    let tmp = fixture();
    let dir = tmp.path();
    fs::write(
        dir.join("docs/glossary.md"),
        "[src: ../outside.rs:1] [src: /etc/hosts:1] [src: https://x.y/a] [src: src/lib.rs:2]\n",
    )
    .unwrap();
    record_all(dir).unwrap();
    let file = read_strict(dir).unwrap().unwrap();
    let cites: Vec<&str> = file.docs["docs/glossary.md"]
        .citations
        .iter()
        .map(|c| c.cite.as_str())
        .collect();
    assert_eq!(cites, ["src/lib.rs:2"]);
}

#[test]
fn scheduled_reverification_checks_recorded_projects() {
    let tmp = fixture();
    let dir = tmp.path().to_path_buf();
    let untracked = tempfile::tempdir().unwrap();
    record_all(&dir).unwrap();
    edit_source(&dir, |l| l[1] = "    let retries = 5;".to_string());
    let results = reverify_projects(&[dir.clone(), untracked.path().to_path_buf()]);
    assert_eq!(
        results.len(),
        1,
        "a project without fingerprints is skipped"
    );
    assert_eq!(
        results[0].1.sources_state,
        SourcesState::NeedsReverification
    );
    assert_eq!(results[0].1.broken_count, 1);
    assert_eq!(last_scheduled_check(&dir), Some(results[0].1.clone()));
    assert_eq!(last_scheduled_check(untracked.path()), None);
}

// ── KT-1168 — re-anchoring and per-doc recording ──────────────────────────

fn moved_report(dir: &Path) -> CitationDriftReport {
    record_all(dir).unwrap();
    edit_source(dir, |lines| {
        lines.insert(0, "// header one".into());
        lines.insert(0, "// header two".into());
    });
    check(dir)
}

#[test]
fn a_moved_citation_is_rewritten_to_its_new_line_outside_code_only() {
    let tmp = fixture();
    let report = moved_report(tmp.path());
    let moves: Vec<Reanchor> = report
        .section("docs/architecture.md")
        .unwrap()
        .citations
        .iter()
        .filter_map(Reanchor::of)
        .collect();
    assert_eq!(moves.len(), 3, "{moves:?}");
    assert_eq!(moves[0].from, "src/lib.rs:2");
    assert_eq!(moves[0].to, "src/lib.rs:4");
    let content = "Retries [src: src/lib.rs:2].\n\
                   Inline `[src: src/lib.rs:2]` stays.\n\
                   ```\n[src: src/lib.rs:2]\n```\n\
                   Flag [src: file: src/lib.rs:10 ] and range [SRC: src/lib.rs:6].\n\
                   Locked [src: src/lib.rs:2].\n";
    let (after, count) = rewrite_citations(content, &moves, |line| line != 6);
    assert_eq!(count, 3, "{after}");
    assert_eq!(
        after,
        "Retries [src: src/lib.rs:4].\n\
         Inline `[src: src/lib.rs:2]` stays.\n\
         ```\n[src: src/lib.rs:2]\n```\n\
         Flag [src: file: src/lib.rs:12 ] and range [SRC: src/lib.rs:8].\n\
         Locked [src: src/lib.rs:2].\n"
    );
    // A range moves as a whole; a non-moved citation is left alone.
    let range = Reanchor {
        from: "src/lib.rs:5-7".into(),
        to: "src/lib.rs:7-9".into(),
        line: 7,
        end_line: 9,
    };
    let (after, count) = rewrite_citations(
        "A [src: src/lib.rs:5-7] B [src: src/lib.rs:1]\n",
        &[range],
        |_| true,
    );
    assert_eq!(count, 1);
    assert_eq!(after, "A [src: src/lib.rs:7-9] B [src: src/lib.rs:1]\n");
}

#[test]
fn a_moved_citation_keeps_its_symbol_anchor() {
    let range = Reanchor {
        from: "src/lib.rs:5-7".into(),
        to: "src/lib.rs:7-9".into(),
        line: 7,
        end_line: 9,
    };
    let (after, count) = rewrite_citations("A [src: src/lib.rs:5-7#retry ]\n", &[range], |_| true);
    assert_eq!(count, 1);
    assert_eq!(after, "A [src: src/lib.rs:7-9#retry ]\n");
}

#[test]
fn re_anchoring_moves_the_fingerprints_and_leaves_broken_ones_stale() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |lines| {
        lines.insert(0, "// header".into());
        // Line 10 (now 11) changes: broken, never re-anchored.
        lines[10] = "    let feature_flag = false;".into();
    });
    let report = check(dir);
    let section = report.section("docs/architecture.md").unwrap();
    let moves: Vec<Reanchor> = section.citations.iter().filter_map(Reanchor::of).collect();
    assert_eq!(moves.len(), 2);
    let doc = "docs/architecture.md";
    let before = fs::read_to_string(dir.join(doc)).unwrap();
    let (after, count) = rewrite_citations(&before, &moves, |_| true);
    assert_eq!(count, 2);
    fs::write(dir.join(doc), &after).unwrap();
    record_reanchored(dir, doc, &before, &after, &moves).unwrap();

    let section = check(dir).section(doc).unwrap().clone();
    assert!(!section.doc_changed, "the record follows the rewrite");
    assert_eq!(
        section
            .citations
            .iter()
            .map(|c| (c.cite.as_str(), c.state))
            .collect::<Vec<_>>(),
        vec![("src/lib.rs:10", CitationState::Changed)]
    );
    assert!(section.stale, "the changed line still needs a look");
    assert_eq!(section.unchanged_count, 3);
    // The glossary was not rewritten: its citation is still reported moved.
    assert_eq!(
        states(&check(dir), "docs/glossary.md"),
        vec![("src/lib.rs:6".to_string(), CitationState::Moved)]
    );
}

#[test]
fn a_label_still_cited_elsewhere_keeps_its_old_fingerprint() {
    let tmp = fixture();
    let dir = tmp.path();
    let report = moved_report(dir);
    let moves: Vec<Reanchor> = report
        .section("docs/glossary.md")
        .unwrap()
        .citations
        .iter()
        .filter_map(Reanchor::of)
        .collect();
    let doc = "docs/glossary.md";
    let before = "# Glossary\nTimeout [src: src/lib.rs:6].\nHuman [src: src/lib.rs:6].\n";
    fs::write(dir.join(doc), before).unwrap();
    let (after, _) = rewrite_citations(before, &moves, |line| line != 2);
    fs::write(dir.join(doc), &after).unwrap();
    record_reanchored(dir, doc, before, &after, &moves).unwrap();
    let file = read_strict(dir).unwrap().unwrap();
    let cites: Vec<&str> = file.docs[doc]
        .citations
        .iter()
        .map(|c| c.cite.as_str())
        .collect();
    assert_eq!(cites, vec!["src/lib.rs:6", "src/lib.rs:8"]);
    // The doc was edited by hand before the record: it still reads as edited.
    assert!(check(dir).section(doc).unwrap().doc_changed);
}

#[test]
fn recording_named_docs_leaves_the_others_as_validated() {
    let tmp = fixture();
    let dir = tmp.path();
    record_all(dir).unwrap();
    edit_source(dir, |lines| lines[5] = "    let timeout_ms = 9000;".into());
    assert!(check(dir).section("docs/glossary.md").unwrap().stale);
    record_docs(
        dir,
        &["docs/glossary.md".to_string()],
        RecordReason::Revalidation,
    )
    .unwrap();
    let report = check(dir);
    assert!(!report.section("docs/glossary.md").unwrap().stale);
    assert!(report.section("docs/architecture.md").unwrap().stale);
    let file = read_strict(dir).unwrap().unwrap();
    assert_eq!(
        file.docs["docs/glossary.md"].reason,
        RecordReason::Revalidation
    );
    assert_eq!(
        file.docs["docs/architecture.md"].reason,
        RecordReason::Validation
    );
    // Nothing to record writes nothing.
    let stamp = fs::metadata(citations_path(dir))
        .unwrap()
        .modified()
        .unwrap();
    record_docs(dir, &[], RecordReason::Revalidation).unwrap();
    assert_eq!(
        fs::metadata(citations_path(dir))
            .unwrap()
            .modified()
            .unwrap(),
        stamp
    );
}

#[test]
fn a_dash_range_is_tracked_under_its_hyphen_label() {
    let labels =
        cite_labels("Claim [src: file: src/a.rs:2\u{2013}4] and [src: file: src/b.rs:1\u{2014}3].");
    assert!(labels.contains("src/a.rs:2-4"), "{labels:?}");
    assert!(labels.contains("src/b.rs:1-3"), "{labels:?}");
}

// ─── KT-1368: a line of a secret file is never read, hashed or stored ─────

/// A synthetic key: a body line that a per-line redaction does not recognise.
const KEY_BODY: &str = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW";

fn secret_fixture() -> tempfile::TempDir {
    let tmp = fixture();
    let dir = tmp.path();
    fs::create_dir_all(dir.join(".ssh")).unwrap();
    fs::write(
        dir.join(".ssh/review-key"),
        format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{KEY_BODY}\n-----END OPENSSH PRIVATE KEY-----\n"
        ),
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(".ssh/review-key", dir.join("key-view.txt")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(r".ssh\review-key", dir.join("key-view.txt")).unwrap();
    fs::write(
        dir.join("docs/glossary.md"),
        "Key [src: file: .ssh/review-key:2] and a range [src: file: .ssh/review-key:1-3]. \
         View [src: file: key-view.txt:2]. Timeout [src: src/lib.rs:6].\n",
    )
    .unwrap();
    tmp
}

/// Every digest a line of the key could leave in the store: the raw line and the
/// normalised forms the drift check hashes, alone and as a range.
fn key_digests() -> Vec<String> {
    let normalized = normalize_line(KEY_BODY);
    vec![
        sha256_hex(KEY_BODY.as_bytes()),
        sha256_hex(normalized.as_bytes()),
        block_hash(&[normalized]),
        block_hash(&[
            normalize_line("-----BEGIN OPENSSH PRIVATE KEY-----"),
            normalize_line(KEY_BODY),
            normalize_line("-----END OPENSSH PRIVATE KEY-----"),
        ]),
    ]
}

fn assert_no_secret_digest(dir: &Path) {
    let stored = fs::read_to_string(citations_path(dir)).unwrap();
    for digest in key_digests() {
        assert!(!stored.contains(&digest), "{digest} leaked in {stored}");
    }
    let file = read_strict(dir).unwrap().unwrap();
    for entry in file.docs.values() {
        for fp in entry
            .citations
            .iter()
            .filter(|c| c.file.starts_with(".ssh/") || c.file == "key-view.txt")
        {
            assert_eq!(
                (fp.line, fp.end_line, fp.sha256.as_deref()),
                (None, None, None),
                "{fp:?} is presence only"
            );
        }
    }
}

#[test]
fn a_secret_line_is_recorded_as_presence_by_a_validation() {
    let tmp = secret_fixture();
    record_all(tmp.path()).unwrap();
    assert_no_secret_digest(tmp.path());
    let file = read_strict(tmp.path()).unwrap().unwrap();
    let cites: Vec<&str> = file.docs["docs/glossary.md"]
        .citations
        .iter()
        .map(|c| c.cite.as_str())
        .collect();
    assert!(cites.contains(&".ssh/review-key:2"), "{cites:?}");
    // Presence is tracked: the key staying put is not drift.
    assert_eq!(check(tmp.path()).sources_state, SourcesState::Clean);
}

#[test]
fn a_secret_line_is_recorded_as_presence_after_an_audit() {
    let tmp = secret_fixture();
    record_after_audit(tmp.path(), &["docs/glossary.md".to_string()]).unwrap();
    assert_no_secret_digest(tmp.path());
}

#[test]
fn a_secret_line_is_recorded_as_presence_by_a_revalidation() {
    let tmp = secret_fixture();
    record_docs(
        tmp.path(),
        &["docs/glossary.md".to_string()],
        RecordReason::Revalidation,
    )
    .unwrap();
    assert_no_secret_digest(tmp.path());
}

#[test]
fn a_secret_line_is_recorded_as_presence_by_an_acknowledgement() {
    let tmp = secret_fixture();
    acknowledge(tmp.path(), "docs/glossary.md").unwrap();
    assert_no_secret_digest(tmp.path());
}

#[test]
fn a_fingerprint_recorded_before_is_dropped_at_the_next_record() {
    // A repo audited before the fix: the digest of the key line is on disk, in
    // the doc the next record rewrites and in one it leaves alone.
    let legacy = |dir: &Path| {
        record_all(dir).unwrap();
        let mut file = read_strict(dir).unwrap().unwrap();
        let entry = file.docs.get_mut("docs/glossary.md").unwrap();
        for fp in &mut entry.citations {
            if fp.file == ".ssh/review-key" || fp.file == "key-view.txt" {
                fp.line = Some(2);
                fp.end_line = Some(2);
                fp.sha256 = Some(sha256_hex(KEY_BODY.as_bytes()));
            }
        }
        let mut other = entry.clone();
        other.citations.retain(|c| c.file == ".ssh/review-key");
        file.docs.insert("docs/other.md".to_string(), other);
        fs::write(
            citations_path(dir),
            serde_json::to_string_pretty(&file).unwrap(),
        )
        .unwrap();
        assert!(fs::read_to_string(citations_path(dir))
            .unwrap()
            .contains(&sha256_hex(KEY_BODY.as_bytes())));
    };
    type Record = fn(&Path);
    let paths: [(&str, Record); 5] = [
        ("record_all", |d| record_all(d).unwrap()),
        ("record_after_audit", |d| {
            record_after_audit(d, &["docs/architecture.md".to_string()]).unwrap()
        }),
        ("record_after_audit, nothing rewritten", |d| {
            record_after_audit(d, &[]).unwrap()
        }),
        ("record_docs", |d| {
            record_docs(
                d,
                &["docs/architecture.md".to_string()],
                RecordReason::Audit,
            )
            .unwrap()
        }),
        ("acknowledge", |d| {
            acknowledge(d, "docs/architecture.md").unwrap();
        }),
    ];
    for (name, record) in paths {
        let tmp = secret_fixture();
        legacy(tmp.path());
        record(tmp.path());
        let stored = fs::read_to_string(citations_path(tmp.path())).unwrap();
        assert!(
            !stored.contains(&sha256_hex(KEY_BODY.as_bytes())),
            "{name} kept the digest: {stored}"
        );
    }
}

#[test]
fn dropping_the_fingerprint_of_a_secret_keeps_the_others() {
    let tmp = secret_fixture();
    record_all(tmp.path()).unwrap();
    let file = read_strict(tmp.path()).unwrap().unwrap();
    let kept = file.docs["docs/glossary.md"]
        .citations
        .iter()
        .find(|c| c.cite == "src/lib.rs:6")
        .unwrap();
    assert!(kept.sha256.is_some(), "{kept:?}");
}

/// `keys -> .ssh -> vault`: the canonical file is `vault/review-key`, which says
/// nothing; the `.ssh` the chain passes through does.
#[cfg(unix)]
fn chain_fixture() -> tempfile::TempDir {
    let tmp = fixture();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("vault")).unwrap();
    fs::write(
        dir.join("vault/review-key"),
        format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{KEY_BODY}\n-----END OPENSSH PRIVATE KEY-----\n"
        ),
    )
    .unwrap();
    std::os::unix::fs::symlink("vault", dir.join(".ssh")).unwrap();
    std::os::unix::fs::symlink(".ssh", dir.join("keys")).unwrap();
    fs::write(
        dir.join("docs/glossary.md"),
        "Key [src: file: keys/review-key:2] and a range [src: file: keys/review-key:1-3]. \
         Timeout [src: src/lib.rs:6].\n",
    )
    .unwrap();
    tmp
}

#[cfg(unix)]
fn assert_chain_presence_only(dir: &Path) {
    let stored = fs::read_to_string(citations_path(dir)).unwrap();
    for digest in key_digests() {
        assert!(!stored.contains(&digest), "{digest} leaked in {stored}");
    }
    let file = read_strict(dir).unwrap().unwrap();
    for entry in file.docs.values() {
        for fp in entry
            .citations
            .iter()
            .filter(|c| c.file == "keys/review-key")
        {
            assert_eq!(
                (fp.line, fp.end_line, fp.sha256.as_deref()),
                (None, None, None),
                "{fp:?} is presence only"
            );
        }
    }
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn chain_directory_component_keeps_secret_names_and_never_hashes() {
    type Record = fn(&Path);
    let records: [(&str, Record); 4] = [
        ("record_all", |d| record_all(d).unwrap()),
        ("record_after_audit", |d| {
            record_after_audit(d, &["docs/glossary.md".to_string()]).unwrap()
        }),
        ("record_docs", |d| {
            record_docs(
                d,
                &["docs/glossary.md".to_string()],
                RecordReason::Revalidation,
            )
            .unwrap()
        }),
        ("acknowledge", |d| {
            acknowledge(d, "docs/glossary.md").unwrap();
        }),
    ];
    for (name, record) in records {
        let tmp = chain_fixture();
        record(tmp.path());
        let stored = fs::read_to_string(citations_path(tmp.path())).unwrap();
        assert!(stored.contains("keys/review-key"), "{name}: {stored}");
        assert_chain_presence_only(tmp.path());
    }
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_fingerprint_stored_under_a_directory_chain_alias_is_dropped() {
    let tmp = chain_fixture();
    record_all(tmp.path()).unwrap();
    let mut file = read_strict(tmp.path()).unwrap().unwrap();
    for entry in file.docs.values_mut() {
        for fp in &mut entry.citations {
            if fp.file == "keys/review-key" {
                fp.line = Some(2);
                fp.end_line = Some(2);
                fp.sha256 = Some(sha256_hex(KEY_BODY.as_bytes()));
            }
        }
    }
    fs::write(
        citations_path(tmp.path()),
        serde_json::to_string_pretty(&file).unwrap(),
    )
    .unwrap();
    assert!(fs::read_to_string(citations_path(tmp.path()))
        .unwrap()
        .contains(&sha256_hex(KEY_BODY.as_bytes())));
    record_after_audit(tmp.path(), &[]).unwrap();
    assert_chain_presence_only(tmp.path());
}

/// KT-1595: the record is written right after an agent may have run; a docs
/// folder swapped for a link between the walk and the write never takes it out.
#[cfg(unix)] // swaps a folder for a symlink (std::os::unix)
#[test]
fn a_docs_folder_swapped_after_the_walk_never_receives_the_citations_record() {
    use crate::core::fs_guard::swap_probe;
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("repo");
    fs::create_dir_all(project.join("docs")).unwrap();
    let external = tempfile::tempdir().unwrap();
    swap_probe::arm(&project.join("docs"), external.path());
    let result = write(&project, &mut CitationsFile::default());
    assert!(swap_probe::fired(), "the swap really happened");
    // The write goes to the folder it held (moved, still inside the project),
    // never through the link that took its name.
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(fs::read_dir(external.path()).unwrap().count(), 0);
    assert!(project
        .join("docs.moved")
        .join(CITATIONS_FILENAME)
        .is_file());
}
