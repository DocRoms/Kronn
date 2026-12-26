use super::*;

const OWN: &str = "3e7f4d85-af84-4c3b-8a0d-4a5b6c7d8e9f";
const OTHER: &str = "4f805e96-b095-4d4c-9b1e-5b6c7d8e9fa0";
const LINKED: &str = "5a916fa7-c1a6-4e5d-8c2f-6c7d8e9fa0b1";

/// A root holding two run directories, the way `run_artifacts` lays them out.
fn root_with_two_runs() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp
        .path()
        .canonicalize()
        .unwrap()
        .join("kronn-run-artifacts")
        .join("0123456789ab");
    for run in [OWN, OTHER] {
        std::fs::create_dir_all(root.join(run)).unwrap();
    }
    (temp, root)
}

fn grant(dir: &Path) -> Vec<PathBuf> {
    vec![dir.to_path_buf()]
}

/// `path` as Claude's rules and sandbox lists spell it on this host.
fn rule_text(path: &Path) -> String {
    claude_rule_text(path).unwrap().into_owned()
}

/// Whether a `Read(//dir/**)` rule covers `path`.
fn read_rule_covers(rules: &[String], path: &Path) -> bool {
    let path = rule_text(path);
    let path = Path::new(&path);
    rules.iter().any(|rule| {
        rule.strip_prefix("Read(/")
            .and_then(|rest| rest.strip_suffix("/**)"))
            .is_some_and(|dir| path.starts_with(dir))
    })
}

#[test]
fn the_granted_run_directory_is_the_canonical_own_run() {
    let (_temp, root) = root_with_two_runs();
    let own = root.join(OWN);
    assert_eq!(
        ArtifactsReach::new(root.clone(), &grant(&own)).own(),
        std::slice::from_ref(&own)
    );
    // A root, and a grant, spelled through a link to the root: the rules still
    // name the canonical run, never the spelling that went through the link.
    #[cfg(unix)]
    {
        let linked_root = root.parent().unwrap().join("via-link");
        std::os::unix::fs::symlink(&root, &linked_root).unwrap();
        for granted in [linked_root.join(OWN), own.clone()] {
            assert_eq!(
                ArtifactsReach::new(linked_root.clone(), &grant(&granted)).own(),
                std::slice::from_ref(&own),
                "{granted:?}"
            );
        }
    }
}

#[test]
fn only_a_direct_run_directory_of_the_root_counts_as_granted() {
    let (temp, root) = root_with_two_runs();
    let elsewhere = temp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(root.join(OWN).join("nested")).unwrap();
    // A directory of the root that is not named like a run.
    std::fs::create_dir_all(root.join("scratch")).unwrap();
    for granted in [
        elsewhere,
        root.clone(),
        root.join(OWN).join("nested"),
        root.join("scratch"),
        root.join("missing"),
        root.parent().unwrap().to_path_buf(),
        PathBuf::from("relative/dir"),
    ] {
        assert!(
            ArtifactsReach::new(root.clone(), &grant(&granted))
                .own()
                .is_empty(),
            "{granted:?}"
        );
    }
}

#[test]
fn a_grant_with_a_parent_component_is_refused_even_when_it_resolves_to_a_run() {
    let (_temp, root) = root_with_two_runs();
    let name = root.file_name().unwrap().to_str().unwrap();
    // Written as text: `join` removes the `..` of a Windows `\\?\` path.
    for below in [
        [OTHER, "..", OWN].as_slice(),
        &["a", "..", OWN],
        &[OWN, "..", OWN],
        &["..", name, OWN],
    ] {
        let mut text = root.to_str().unwrap().to_string();
        for part in below {
            text.push(std::path::MAIN_SEPARATOR);
            text.push_str(part);
        }
        let granted = PathBuf::from(text);
        assert!(
            ArtifactsReach::new(root.clone(), &grant(&granted))
                .own()
                .is_empty(),
            "{granted:?}"
        );
    }
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_link_inside_the_root_is_never_a_grant() {
    let (_temp, root) = root_with_two_runs();
    // A run-shaped name that is a link to another run, and a link to the own run.
    std::os::unix::fs::symlink(root.join(OTHER), root.join(LINKED)).unwrap();
    std::os::unix::fs::symlink(root.join(OWN), root.join("alias")).unwrap();
    for granted in [root.join(LINKED), root.join("alias")] {
        assert!(
            ArtifactsReach::new(root.clone(), &grant(&granted))
                .own()
                .is_empty(),
            "{granted:?}"
        );
    }
    // The victim is not opened by the link either: no rule names the link's
    // target as granted.
    let reach = ArtifactsReach::new(root.clone(), &grant(&root.join(LINKED)));
    assert!(!reach
        .seatbelt_rules()
        .unwrap()
        .contains("(allow file-read*"));
    assert!(reach
        .bubblewrap_mounts()
        .unwrap()
        .iter()
        .all(|mount| mount != OTHER));
}

#[test]
fn an_uppercase_spelling_never_becomes_a_grant() {
    let (_temp, root) = root_with_two_runs();
    let upper = root.join(OWN.to_uppercase());
    let own = ArtifactsReach::new(root.clone(), &grant(&upper));
    // On a case-sensitive volume nothing is there; on a case-insensitive one it
    // is the own run itself, and only its on-disk (lowercase) spelling is kept.
    for dir in own.own() {
        assert_eq!(dir, &root.join(OWN), "{dir:?}");
    }
    let victim = ArtifactsReach::new(root.clone(), &grant(&root.join(OTHER.to_uppercase())));
    for dir in victim.own() {
        assert_eq!(dir, &root.join(OTHER), "{dir:?}");
        assert!(
            dir.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name == name.to_lowercase()),
            "{dir:?}"
        );
    }
}

#[test]
fn seatbelt_denies_the_root_then_reopens_the_own_run_for_reads_only() {
    let (_temp, root) = root_with_two_runs();
    let own = root.join(OWN);
    let rules = ArtifactsReach::new(root.clone(), &grant(&own))
        .seatbelt_rules()
        .unwrap();
    let deny = rules.find("(deny file-read* file-write*").unwrap();
    let allow = rules.find("(allow file-read*\n").unwrap();
    assert!(deny < allow, "a later rule wins: {rules}");
    assert!(rules.contains(&format!("(subpath {})", seatbelt_literal(&root).unwrap())));
    assert!(rules.contains(&format!("(subpath {})", seatbelt_literal(&own).unwrap())));
    assert!(!rules.contains(OTHER), "{rules}");
    assert!(!rules.contains("(allow file-write*"), "{rules}");
}

#[test]
fn seatbelt_without_a_grant_only_denies() {
    let (_temp, root) = root_with_two_runs();
    let rules = ArtifactsReach::new(root.clone(), &[])
        .seatbelt_rules()
        .unwrap();
    assert!(rules.contains(&format!("(subpath {})", seatbelt_literal(&root).unwrap())));
    assert!(!rules.contains("(allow"), "{rules}");
}

/// KT-2311 — a folder above the root, renamed or cloned, would carry the other
/// runs out of these rules: each gets the unlink and clone deny, granted or not.
#[test]
fn seatbelt_denies_renaming_or_cloning_a_folder_above_the_root() {
    let (_temp, root) = root_with_two_runs();
    let above = trust_sandbox::seatbelt_ancestor_rules(std::slice::from_ref(&root)).unwrap();
    let parent = format!(
        "(literal {})",
        seatbelt_literal(root.parent().unwrap()).unwrap()
    );
    assert!(above.contains(&parent), "{above}");
    for granted in [Vec::new(), grant(&root.join(OWN))] {
        let rules = ArtifactsReach::new(root.clone(), &granted)
            .seatbelt_rules()
            .unwrap();
        assert!(rules.ends_with(&above), "{rules}");
    }
}

#[test]
fn bubblewrap_covers_the_root_and_binds_the_own_run_back_read_only() {
    let (_temp, root) = root_with_two_runs();
    let own = root.join(OWN);
    let mounts = ArtifactsReach::new(root.clone(), &grant(&own))
        .bubblewrap_mounts()
        .unwrap();
    let (root, own) = (root.display().to_string(), own.display().to_string());
    assert_eq!(
        mounts,
        ["--tmpfs", &root, "--ro-bind", &own, &own].map(String::from)
    );
    let missing = tempfile::tempdir().unwrap().path().join("not-there");
    assert!(ArtifactsReach::new(missing, &[])
        .bubblewrap_mounts()
        .unwrap()
        .is_empty());
}

#[test]
fn claude_reads_nothing_of_the_root_without_a_grant() {
    let (_temp, root) = root_with_two_runs();
    let reach = ArtifactsReach::new(root.clone(), &[])
        .claude_reach()
        .unwrap();
    for run in [OWN, OTHER] {
        assert!(
            read_rule_covers(&reach.permission_deny, &root.join(run)),
            "{reach:?}"
        );
    }
    assert!(reach
        .permission_deny
        .contains(&crate::core::vault_guard::claude_rule("Edit", &root).unwrap()));
    assert!(reach
        .permission_deny
        .contains(&crate::core::vault_guard::claude_rule("Write", &root).unwrap()));
    assert!(reach.sandbox_allow_read.is_empty());
}

#[test]
fn claude_with_a_grant_denies_each_other_run_by_its_literal_path() {
    let (_temp, root) = root_with_two_runs();
    let own = root.join(OWN);
    let reach = ArtifactsReach::new(root.clone(), &grant(&own));
    let claude = reach.claude_reach().unwrap();
    assert!(
        read_rule_covers(&claude.permission_deny, &root.join(OTHER)),
        "{claude:?}"
    );
    assert!(
        !read_rule_covers(&claude.permission_deny, &own),
        "{claude:?}"
    );
    assert!(
        !claude
            .permission_deny
            .contains(&crate::core::vault_guard::claude_rule("Read", &root).unwrap()),
        "a deny of the whole root would hide the own run: {claude:?}"
    );
    // The sandbox closes the whole root and re-opens only the own run.
    assert!(reach
        .claude_sandbox_deny()
        .unwrap()
        .contains(&rule_text(&root)));
    assert_eq!(claude.sandbox_allow_read, [rule_text(&own)]);
}

/// A step over the cap is not granted at all: the Read tool closes the whole
/// root and the sandbox re-opens nothing, so no run depends on the working
/// directory limit alone.
#[test]
fn a_launch_with_more_runs_than_the_rules_can_name_fails_closed() {
    let (_temp, root) = root_with_two_runs();
    for at in 0..MAX_SIBLING_RULES + 20 {
        std::fs::create_dir_all(root.join(format!("run-{at:04}"))).unwrap();
    }
    let reach = ArtifactsReach::new(root.clone(), &grant(&root.join(OWN)));
    assert_eq!(reach.own().len(), 1, "the grant itself is valid");
    let claude = reach.claude_reach().unwrap();
    for run in [OWN, OTHER] {
        assert!(
            read_rule_covers(&claude.permission_deny, &root.join(run)),
            "{run}"
        );
    }
    assert!(claude.sandbox_allow_read.is_empty(), "{claude:?}");
    assert!(
        claude.permission_deny.len() < 10,
        "no per-run rule is emitted past the cap"
    );
}

#[test]
fn at_the_cap_every_other_run_is_still_named() {
    let (_temp, root) = root_with_two_runs();
    // OTHER is already there: fill up to exactly the cap of other entries.
    for at in 0..MAX_SIBLING_RULES - 1 {
        std::fs::create_dir_all(root.join(format!("run-{at:04}"))).unwrap();
    }
    let claude = ArtifactsReach::new(root.clone(), &grant(&root.join(OWN)))
        .claude_reach()
        .unwrap();
    assert!(!claude.sandbox_allow_read.is_empty());
    for at in 0..MAX_SIBLING_RULES - 1 {
        assert!(read_rule_covers(
            &claude.permission_deny,
            &root.join(format!("run-{at:04}"))
        ));
    }
    assert!(read_rule_covers(&claude.permission_deny, &root.join(OTHER)));
}

/// Past the cap the grant is withheld from the arguments too: the rules deny
/// the root whole, so `--add-dir <own>` must not re-open it for the file tools.
#[test]
fn a_launch_past_the_cap_withholds_its_grant_from_the_arguments_too() {
    let (_temp, root) = root_with_two_runs();
    let own = root.join(OWN);
    let claude = ArtifactsReach::new(root.clone(), &grant(&own))
        .claude_reach()
        .unwrap();
    assert!(claude.withheld.is_empty(), "granted: {claude:?}");

    for at in 0..MAX_SIBLING_RULES + 20 {
        std::fs::create_dir_all(root.join(format!("run-{at:04}"))).unwrap();
    }
    let claude = ArtifactsReach::new(root.clone(), &grant(&own))
        .claude_reach()
        .unwrap();
    assert_eq!(claude.withheld, std::slice::from_ref(&own));
    assert!(claude.sandbox_allow_read.is_empty());
}

/// KT-2273 (R2, T2b) — a sibling run no rule spells as itself (`x[1]`) is never
/// named: the root is denied whole and the grant withheld, which is stricter.
#[test]
fn a_sibling_no_rule_spells_denies_the_root_whole_and_withholds_the_grant() {
    let (_temp, root) = root_with_two_runs();
    let own = root.join(OWN);
    std::fs::create_dir_all(root.join("x[1]")).unwrap();
    let claude = ArtifactsReach::new(root.clone(), &grant(&own))
        .claude_reach()
        .unwrap();
    assert_eq!(claude.withheld, std::slice::from_ref(&own));
    assert!(claude.sandbox_allow_read.is_empty(), "{claude:?}");
    assert!(
        claude
            .permission_deny
            .contains(&crate::core::vault_guard::claude_rule("Read", &root).unwrap()),
        "{claude:?}"
    );
    assert!(read_rule_covers(&claude.permission_deny, &own));
    assert!(
        !claude
            .permission_deny
            .iter()
            .any(|rule| rule.contains("x[1]")),
        "{claude:?}"
    );
}

/// `vet_run_dir` looks at the path as given, under the root the production
/// resolution gives (a temp cache in tests).
#[serial_test::serial]
#[test]
fn a_directory_is_classified_as_given_before_anything_resolves_it() {
    let own = crate::core::run_dirs::ensure(OWN)
        .unwrap()
        .canonicalize()
        .unwrap();
    let other = crate::core::run_dirs::ensure(OTHER)
        .unwrap()
        .canonicalize()
        .unwrap();
    let root = own.parent().unwrap().to_path_buf();
    assert_eq!(vet_run_dir(&own), RunDir::Own(own.clone()));

    // Under the root, but not a run directory it may open.
    assert_eq!(vet_run_dir(&root), RunDir::Refused);
    assert_eq!(vet_run_dir(&root.join("a/../b")), RunDir::Refused);
    // Written, not joined: `join` resolves a `..` on a resolved Windows path.
    let sep = std::path::MAIN_SEPARATOR;
    let dotted = format!("{}{sep}{OTHER}{sep}..{sep}{OWN}", root.display());
    assert_eq!(
        vet_run_dir(std::path::Path::new(&dotted)),
        RunDir::Refused,
        "a `..` is never normalised into a grant"
    );
    assert_eq!(vet_run_dir(&own.join("sub")), RunDir::Refused);

    // Anywhere else is an ordinary read-only directory.
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(vet_run_dir(temp.path()), RunDir::Elsewhere);

    #[cfg(unix)]
    {
        // A link inside the root, and a link from outside into it.
        let inside = root.join(LINKED);
        std::os::unix::fs::symlink(&other, &inside).unwrap();
        let outside = temp.path().join("link");
        std::os::unix::fs::symlink(&own, &outside).unwrap();
        assert_eq!(vet_run_dir(&inside), RunDir::Refused);
        assert_eq!(vet_run_dir(&outside), RunDir::Refused);
        let _ = std::fs::remove_file(&inside);
    }

    // On a case-insensitive volume the uppercase spelling is the same
    // directory: only its canonical, lowercase path can come out.
    match vet_run_dir(&root.join(OWN.to_uppercase())) {
        RunDir::Own(dir) => assert_eq!(dir, own),
        RunDir::Refused | RunDir::Elsewhere => {}
    }
    crate::core::run_dirs::remove(OWN);
    crate::core::run_dirs::remove(OTHER);
}
