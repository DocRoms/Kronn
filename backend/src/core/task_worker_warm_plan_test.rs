use super::*;
use std::path::PathBuf;

fn roots(repo: &Path, dirs: &[&str]) -> Vec<RustRoot> {
    dirs.iter()
        .map(|dir| RustRoot {
            rel_dir: PathBuf::from(dir),
            manifest_dir: if dir.is_empty() {
                repo.to_path_buf()
            } else {
                repo.join(dir)
            },
        })
        .collect()
}

fn derive_for(validations: &[&str], dirs: &[&str]) -> Option<WarmPlan> {
    let repo = Path::new("/repo");
    let validations: Vec<String> = validations.iter().map(|v| v.to_string()).collect();
    derive(&validations, repo, &roots(repo, dirs))
}

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

#[test]
fn a_targeted_test_validation_warms_its_root_with_the_same_flags() {
    let plan = derive_for(
        &[
            "cargo fmt --all -- --check",
            "rtk cargo test --manifest-path backend/Cargo.toml --lib orchestration::",
        ],
        &["backend", "desktop/src-tauri"],
    )
    .unwrap();

    assert_eq!(
        plan.builds,
        [PlannedBuild {
            root: "backend".into(),
            args: args("test --manifest-path backend/Cargo.toml --lib --no-run --locked --offline"),
        }]
    );
    assert_eq!(
        plan.roots(),
        ["backend"],
        "a root no validation builds is not warmed"
    );
}

#[test]
fn two_filters_of_one_command_warm_it_once_and_features_are_kept() {
    let plan = derive_for(
        &[
            "cargo test --manifest-path backend/Cargo.toml --lib worktree",
            "cargo test --manifest-path=backend/Cargo.toml --lib seed_prune -- --nocapture",
            "cargo test --manifest-path backend/Cargo.toml -p kronn-l1 --features test-support --lib",
        ],
        &["backend"],
    )
    .unwrap();

    assert_eq!(plan.builds.len(), 2, "{plan:?}");
    assert_eq!(
        plan.builds[1].args,
        args(
            "test --manifest-path backend/Cargo.toml -p kronn-l1 --features test-support --lib \
             --no-run --locked --offline"
        )
    );
}

#[test]
fn a_member_crate_manifest_belongs_to_its_workspace_root() {
    let plan = derive_for(
        &["cargo build --manifest-path backend/crates/host/Cargo.toml"],
        &["backend"],
    )
    .unwrap();
    assert_eq!(plan.roots(), ["backend"]);
    assert_eq!(
        plan.builds[0].args,
        args("build --manifest-path backend/crates/host/Cargo.toml --locked --offline")
    );
}

#[test]
fn a_build_the_warm_up_cannot_reproduce_is_noted_not_guessed() {
    let plan = derive_for(
        &[
            "cargo clippy --manifest-path backend/Cargo.toml --workspace --all-targets -- -D warnings",
            "cargo test --manifest-path backend/Cargo.toml --lib --some-new-flag",
        ],
        &["backend"],
    )
    .unwrap();
    assert!(plan.builds.is_empty());
    assert_eq!(plan.notes.len(), 2, "{plan:?}");
    // They build: the root keeps the default warm-up, it is not dropped.
    assert_eq!(plan.default_roots, ["backend"]);
    assert_eq!(plan.roots(), ["backend"]);
}

#[test]
fn a_cargo_build_the_plan_cannot_reproduce_keeps_its_root_warmed_by_default() {
    let plan = derive_for(
        &[
            "cargo test --manifest-path backend/Cargo.toml --lib worktree",
            "cargo nextest run --manifest-path backend/Cargo.toml",
            "cargo check --manifest-path backend/Cargo.toml",
        ],
        &["backend", "desktop/src-tauri"],
    )
    .unwrap();
    assert_eq!(plan.builds.len(), 1);
    assert!(plan.keeps_default("backend"));
    assert!(!plan.keeps_default("desktop/src-tauri"));
    assert_eq!(plan.roots(), ["backend"]);
}

#[test]
fn shell_syntax_leaves_the_plan_unknown() {
    for validation in [
        "cargo fmt --check && cargo test --lib",
        "cargo test --lib x && cargo test --lib y",
        "cargo test --lib x 2>&1",
        "cargo test --features \"a b\" --lib",
        "cargo test --lib; echo done",
        "cargo test --lib $FILTER",
    ] {
        assert_eq!(derive_for(&[validation], &[""]), None, "{validation}");
    }
}

#[test]
fn front_end_validations_warm_nothing() {
    let plan = derive_for(&["pnpm test", "npx tsc --noEmit"], &["backend"]).unwrap();
    assert!(plan.builds.is_empty());
}

#[test]
fn a_validation_that_may_build_unseen_leaves_the_plan_unknown() {
    assert_eq!(
        derive_for(&["make test-shell", "cargo test --lib"], &[""]),
        None
    );
    assert_eq!(derive_for(&["./scripts/check.sh"], &["backend"]), None);
    assert_eq!(
        derive_for(&[], &["backend"]),
        None,
        "no validation: unknown"
    );
}

#[test]
fn a_manifest_outside_the_roots_or_escaping_the_repository_is_not_warmed() {
    let plan = derive_for(
        &[
            "cargo test --manifest-path elsewhere/Cargo.toml",
            "cargo test --manifest-path ../other/Cargo.toml",
            "cargo test",
        ],
        &["backend"],
    );
    // Each builds a crate outside the known roots: nothing is known.
    assert_eq!(plan, None);
}

#[test]
fn the_repository_root_crate_is_warmed_without_a_manifest_path() {
    let plan = derive_for(&["cargo +stable test --release"], &[""]).unwrap();
    assert_eq!(
        plan.builds,
        [PlannedBuild {
            root: ".".into(),
            args: args("+stable test --release --no-run --locked --offline"),
        }]
    );
}
