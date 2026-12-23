use super::*;
use std::time::{Duration, SystemTime};

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A `debug/` with one unit per case, named as Cargo names them.
fn debug_with_units(dir: &Path, seed: &Path, seed_debug: &Path) {
    // Names a file outside its package by its absolute path.
    write(
        &dir.join(".fingerprint/x-1111aaaa/dep-lib-x"),
        &format!(
            "\u{0}\u{1}{}",
            seed.join("x/src/../../shared.txt").display()
        ),
    );
    write(&dir.join("deps/x-1111aaaa.d"), "x: src/lib.rs\n");
    // Names only the seed's own target (an OUT_DIR): Cargo relocates it.
    write(&dir.join(".fingerprint/p-2222bbbb/dep-lib-p"), "src/lib.rs");
    write(
        &dir.join("deps/p-2222bbbb.d"),
        &format!(
            "# env-dep:OUT_DIR={}\n",
            seed_debug.join("build/p-3333cccc/out").display()
        ),
    );
    // `env!("CARGO_MANIFEST_DIR")`: only rustc's dep-info keeps it.
    write(
        &dir.join(".fingerprint/q_q-4444dddd/dep-test-lib-q"),
        "src/lib.rs",
    );
    write(
        &dir.join("deps/q_q-4444dddd.d"),
        &format!(
            "# env-dep:CARGO_MANIFEST_DIR={}\n",
            seed.join("q").display()
        ),
    );
    // A build script that printed a path of the checkout.
    write(
        &dir.join(".fingerprint/r-5555eeee/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &dir.join("build/r-5555eeee/output"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("r/data").display()),
    );
    // A registry crate: nothing of the checkout.
    write(
        &dir.join(".fingerprint/serde-6666ffff/dep-lib-serde"),
        "/home/.cargo/registry/serde/src/lib.rs",
    );
}

#[test]
fn units_naming_the_seed_checkout_are_dropped_and_the_rest_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let seed_debug = tmp.path().join("seed-target/debug");
    let debug = tmp.path().join("lane-target/debug");
    debug_with_units(&debug, &seed, &seed_debug);

    let report = drop_foreign_units(&debug, &seed, &[seed_debug]).unwrap();

    assert_eq!(report.units, 5);
    assert_eq!(report.dropped, ["q_q-4444dddd", "r-5555eeee", "x-1111aaaa"]);
    let fingerprints = debug.join(".fingerprint");
    assert!(!fingerprints.join("x-1111aaaa").exists());
    assert!(
        fingerprints.join("p-2222bbbb").exists(),
        "an OUT_DIR is not foreign"
    );
    assert!(fingerprints.join("serde-6666ffff").exists());
}

/// The same cases in the layout of Cargo 1.100: `build/<pkg>/<hash>/`.
fn debug_with_units_v2(dir: &Path, seed: &Path, seed_debug: &Path) {
    let unit = |pkg: &str, hash: &str| dir.join(BUILD_DIR).join(pkg).join(hash);
    write(
        &unit("x", "1111aaaa").join("fingerprint/dep-test-lib-x"),
        &format!(
            "\u{0}\u{1}{}",
            seed.join("x/src/../../shared.txt").display()
        ),
    );
    write(
        &unit("x", "1111aaaa").join("out/x-1111aaaa.d"),
        "x: src/lib.rs\n",
    );
    write(
        &unit("p", "2222bbbb").join("fingerprint/dep-lib-p"),
        "src/lib.rs",
    );
    write(
        &unit("p", "2222bbbb").join("out/p-2222bbbb.d"),
        &format!(
            "# env-dep:OUT_DIR={}\n",
            seed_debug.join("build/p/3333cccc/out").display()
        ),
    );
    write(
        &unit("q", "4444dddd").join("fingerprint/dep-test-lib-q"),
        "src/lib.rs",
    );
    write(
        &unit("q", "4444dddd").join("out/q-4444dddd.d"),
        &format!(
            "# env-dep:CARGO_MANIFEST_DIR={}\n",
            seed.join("q").display()
        ),
    );
    // A build script's run printed a checkout path; its compile did not.
    write(
        &unit("r", "5555eeee").join("fingerprint/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &unit("r", "5555eeee").join("run/stdout"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("r/data").display()),
    );
    write(
        &unit("r", "5656eeee").join("fingerprint/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &unit("r", "5656eeee").join("out/build_script_build.d"),
        "build.rs\n",
    );
    // The library of `r` names nothing: it rebuilds through its dependency.
    write(
        &unit("r", "5757eeee").join("fingerprint/dep-lib-r"),
        "src/lib.rs",
    );
    write(
        &unit("serde-json", "6666ffff").join("fingerprint/dep-lib-serde_json"),
        "/home/.cargo/registry/serde_json/src/lib.rs",
    );
}

#[test]
fn units_of_the_cargo_1_100_layout_naming_the_seed_lose_their_fingerprint() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let seed_debug = tmp.path().join("seed-target/debug");
    let debug = tmp.path().join("lane-target/debug");
    debug_with_units_v2(&debug, &seed, &seed_debug);

    let report = drop_foreign_units(&debug, &seed, &[seed_debug]).unwrap();

    assert_eq!(report.units, 7);
    assert_eq!(
        report.dropped,
        ["q/4444dddd", "r/5555eeee", "r/5656eeee", "x/1111aaaa"]
    );
    let unit = |pkg: &str, hash: &str| debug.join(BUILD_DIR).join(pkg).join(hash);
    assert!(!unit("x", "1111aaaa").join("fingerprint").exists());
    assert!(
        unit("x", "1111aaaa").join("out/x-1111aaaa.d").exists(),
        "only the fingerprint goes"
    );
    assert!(unit("p", "2222bbbb").join("fingerprint").exists());
    assert!(unit("r", "5757eeee").join("fingerprint").exists());
    assert!(unit("serde-json", "6666ffff").join("fingerprint").exists());
}

#[test]
fn a_target_holding_both_layouts_is_checked_in_both() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let seed_debug = tmp.path().join("seed-target/debug");
    let debug = tmp.path().join("lane-target/debug");
    debug_with_units(&debug, &seed, &seed_debug);
    debug_with_units_v2(&debug, &seed, &seed_debug);

    let report = drop_foreign_units(&debug, &seed, &[seed_debug]).unwrap();

    assert_eq!(report.units, 12);
    assert_eq!(report.dropped.len(), 7, "{report:?}");
    assert_eq!(unit_fingerprint_dirs(&debug).len(), 12 - 7);
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_link_among_the_cargo_1_100_units_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let elsewhere = tmp.path().join("elsewhere");
    write(&elsewhere.join("fingerprint/dep-lib-y"), "src/lib.rs");
    let debug = tmp.path().join("lane-target/debug");
    write(
        &debug.join("build/y/1234abcd/fingerprint/dep-lib-y"),
        "src/lib.rs",
    );
    std::os::unix::fs::symlink(&elsewhere, debug.join("build/y/5678abcd")).unwrap();

    assert!(drop_foreign_units(&debug, &seed, &[]).is_err());
    assert!(elsewhere.join("fingerprint/dep-lib-y").is_file());
}

#[test]
fn a_path_that_only_starts_like_the_seed_checkout_is_not_foreign() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    write(
        &debug.join(".fingerprint/y-7777abcd/dep-lib-y"),
        &format!("{}-other/y/src/lib.rs", seed.display()),
    );

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert!(report.dropped.is_empty(), "{report:?}");
}

#[test]
fn a_target_without_fingerprints_has_nothing_to_drop() {
    let tmp = tempfile::tempdir().unwrap();
    let report = drop_foreign_units(tmp.path(), Path::new("/nowhere"), &[]).unwrap();
    assert_eq!(report, PortabilityReport::default());
}

#[test]
fn mtimes_follow_the_seed_checkout_for_files_of_the_same_size() {
    let tmp = tempfile::tempdir().unwrap();
    let (seed, lane) = (tmp.path().join("seed"), tmp.path().join("lane"));
    write(&seed.join("src/lib.rs"), "same");
    write(&lane.join("src/lib.rs"), "same");
    write(&seed.join("src/other.rs"), "short");
    write(&lane.join("src/other.rs"), "longer text");
    let old = SystemTime::now() - Duration::from_secs(3600);
    crate::core::test_mode::set_fixture_mtime(seed.join("src/lib.rs"), old);

    let files = [
        PathBuf::from("src/lib.rs"),
        PathBuf::from("src/other.rs"),
        PathBuf::from("gone.rs"),
    ];
    let aligned = align_mtimes(&lane, &seed, &files);

    assert_eq!(aligned, 1);
    let lane_time = std::fs::metadata(lane.join("src/lib.rs"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(lane_time, old);
    let other = std::fs::metadata(lane.join("src/other.rs"))
        .unwrap()
        .modified()
        .unwrap();
    assert!(other > old, "a file of another size keeps its own mtime");
}

// ─── Real Cargo: a target built at one path, reused at another ──────────────

/// A workspace with a portable chain (`p` with a build script, `q` on top of
/// it) and a crate `x` that reads a file outside its package.
fn workspace(root: &Path) {
    write(
        &root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"p\", \"q\", \"x\"]\nresolver = \"2\"\n",
    );
    write(
        &root.join("p/Cargo.toml"),
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root.join("p/build.rs"),
        "fn main() {\n    println!(\"cargo:rerun-if-changed=gen.txt\");\n    \
         let v = std::fs::read_to_string(\"gen.txt\").unwrap();\n    \
         let out = std::env::var(\"OUT_DIR\").unwrap();\n    \
         std::fs::write(format!(\"{out}/gen.rs\"), format!(\"pub const GEN: &str = {:?};\", v.trim())).unwrap();\n}\n",
    );
    write(&root.join("p/gen.txt"), "one\n");
    write(
        &root.join("p/src/lib.rs"),
        "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\npub fn p() -> u32 { 1 }\n",
    );
    write(
        &root.join("q/Cargo.toml"),
        "[package]\nname = \"q\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\np = { path = \"../p\" }\n",
    );
    write(
        &root.join("q/src/lib.rs"),
        "pub fn q() -> u32 { p::p() + 1 }\n#[cfg(test)]\nmod t { #[test] fn q() { assert_eq!(super::q(), 2); } }\n",
    );
    write(
        &root.join("x/Cargo.toml"),
        "[package]\nname = \"x\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root.join("x/src/lib.rs"),
        "pub const SHARED: &str = include_str!(\"../../shared.txt\");\n",
    );
    write(&root.join("shared.txt"), "shared\n");
}

const SOURCES: [&str; 9] = [
    "Cargo.toml",
    "p/Cargo.toml",
    "p/build.rs",
    "p/gen.txt",
    "p/src/lib.rs",
    "q/Cargo.toml",
    "q/src/lib.rs",
    "x/Cargo.toml",
    "x/src/lib.rs",
];

/// `cargo test --lib --no-run` in `dir` with `target`: the units compiled and
/// the units found fresh.
fn build(dir: &Path, target: &Path) -> (Vec<String>, Vec<String>) {
    let output = crate::core::cmd::sync_cmd("cargo", crate::core::child_env::ChildRoute::Tool)
        .args(["test", "--lib", "--no-run", "--offline", "-v"])
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", target)
        .env_remove("RUSTFLAGS")
        .output()
        .expect("cargo runs");
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{log}");
    let units = |verb: &str| -> Vec<String> {
        let mut units: Vec<String> = log
            .lines()
            .filter_map(|line| line.trim().strip_prefix(verb))
            .filter_map(|rest| rest.split_whitespace().next())
            .map(String::from)
            .collect();
        units.sort();
        units.dedup();
        units
    };
    (units("Compiling "), units("Fresh "))
}

fn copy_tree(source: &Path, destination: &Path) {
    let status = crate::core::cmd::sync_cmd("cp", crate::core::child_env::ChildRoute::Tool)
        .arg("-Rp")
        .arg(source)
        .arg(destination)
        .status()
        .unwrap();
    assert!(status.success());
}

/// The seed checkout, built once; each case reuses its target in a new lane.
struct Seeded {
    _tmp: tempfile::TempDir,
    seed: PathBuf,
    seed_target: PathBuf,
}

fn seeded() -> Seeded {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    workspace(&seed);
    // Sources older than the build, as in a checkout written before it.
    let old = SystemTime::now() - Duration::from_secs(600);
    for file in SOURCES.iter().chain(["shared.txt"].iter()) {
        crate::core::test_mode::set_fixture_mtime(seed.join(file), old);
    }
    let seed_target = tmp.path().join("seed-target");
    build(&seed, &seed_target);
    Seeded {
        seed,
        seed_target,
        _tmp: tmp,
    }
}

/// A lane at another path with the seed's content, its target a copy of the
/// seed's, prepared as a lane is; then `edit` runs on the lane before its build.
fn lane_build(seeded: &Seeded, name: &str, edit: impl FnOnce(&Path)) -> (Vec<String>, Vec<String>) {
    let base = seeded.seed.parent().unwrap();
    let lane = base.join(name);
    let target = base.join(format!("{name}-target"));
    workspace(&lane);
    std::fs::create_dir_all(&target).unwrap();
    copy_tree(&seeded.seed_target.join("debug"), &target.join("debug"));
    drop_foreign_units(
        &target.join("debug"),
        &seeded.seed,
        &[seeded.seed_target.join("debug")],
    )
    .unwrap();
    let files: Vec<PathBuf> = SOURCES
        .iter()
        .chain(["shared.txt"].iter())
        .map(PathBuf::from)
        .collect();
    assert_eq!(align_mtimes(&lane, &seeded.seed, &files), files.len());
    std::thread::sleep(Duration::from_millis(20));
    edit(&lane);
    build(&lane, &target)
}

fn append(path: &Path, text: &str) {
    let mut content = std::fs::read_to_string(path).unwrap();
    content.push_str(text);
    std::fs::write(path, content).unwrap();
}

#[test]
fn a_cloned_target_is_fresh_at_another_path_and_rebuilds_what_changed() {
    let seeded = seeded();

    // Unchanged: the portable units are reused; `x` names the seed's file, so it rebuilds.
    let (compiled, fresh) = lane_build(&seeded, "lane-same", |_| {});
    assert_eq!(compiled, ["x"], "fresh: {fresh:?}");
    assert!(
        fresh.contains(&"p".to_string()) && fresh.contains(&"q".to_string()),
        "{fresh:?}"
    );

    // A changed library source rebuilds it and what depends on it.
    let (compiled, _) = lane_build(&seeded, "lane-lib", |lane| {
        append(&lane.join("p/src/lib.rs"), "pub fn more() {}\n");
    });
    assert_eq!(compiled, ["p", "q", "x"]);

    // A changed build script reruns, and its crate rebuilds.
    let (compiled, _) = lane_build(&seeded, "lane-build-rs", |lane| {
        append(&lane.join("p/build.rs"), "// changed\n");
    });
    assert_eq!(compiled, ["p", "q", "x"]);

    // An input the build script watches changes: the generated code follows.
    let (compiled, _) = lane_build(&seeded, "lane-gen", |lane| {
        std::fs::write(lane.join("p/gen.txt"), "two\n").unwrap();
    });
    assert_eq!(compiled, ["p", "q", "x"]);
}

#[test]
fn without_dropping_foreign_units_a_file_outside_the_package_goes_stale() {
    // What the drop protects against: the lane's edit of `shared.txt` is unseen.
    let seeded = seeded();
    let base = seeded.seed.parent().unwrap();
    let (lane, target) = (base.join("lane-raw"), base.join("lane-raw-target"));
    workspace(&lane);
    std::fs::create_dir_all(&target).unwrap();
    copy_tree(&seeded.seed_target.join("debug"), &target.join("debug"));
    let files: Vec<PathBuf> = SOURCES.iter().map(PathBuf::from).collect();
    align_mtimes(&lane, &seeded.seed, &files);
    std::fs::write(lane.join("shared.txt"), "edited in the lane\n").unwrap();

    let (compiled, _) = build(&lane, &target);

    assert!(
        compiled.is_empty(),
        "Cargo looks at the seed's shared.txt: {compiled:?}"
    );
}

#[test]
fn an_oversized_file_or_a_build_script_dep_info_naming_the_checkout_drops_its_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    // Too large to read: it cannot vouch for its unit.
    write(
        &debug.join(".fingerprint/z-8888aaaa/run-build-script"),
        "{}",
    );
    write(
        &debug.join("build/z-8888aaaa/output"),
        &"x".repeat(MAX_SCANNED_BYTES as usize + 1),
    );
    // `env!("CARGO_MANIFEST_DIR")` in a build script: its compile's dep-info.
    write(
        &debug.join(".fingerprint/w-9999bbbb/dep-build-script"),
        "build.rs",
    );
    write(
        &debug.join("build/w-9999bbbb/build_script_build-9999bbbb.d"),
        &format!(
            "# env-dep:CARGO_MANIFEST_DIR={}\n",
            seed.join("w").display()
        ),
    );
    write(
        &debug.join(".fingerprint/v-1212cccc/dep-lib-v"),
        "src/lib.rs",
    );

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert_eq!(report.dropped, ["w-9999bbbb", "z-8888aaaa"]);
}

/// A crate whose build script bakes the directory it was compiled in into the
/// environment of its crate.
fn baking_workspace(root: &Path) {
    write(
        &root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"y\"]\nresolver = \"2\"\n",
    );
    write(
        &root.join("y/Cargo.toml"),
        "[package]\nname = \"y\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &root.join("y/build.rs"),
        "fn main() {\n    println!(\"cargo:rerun-if-changed=build.rs\");\n    \
         println!(\"cargo:rustc-env=SEEN_DIR={}\", env!(\"CARGO_MANIFEST_DIR\"));\n}\n",
    );
    write(
        &root.join("y/src/lib.rs"),
        "pub const SEEN: &str = env!(\"SEEN_DIR\");\n",
    );
}

/// The printed lines of `y`'s build script run in `target`: `build/y-<hash>/output`
/// up to Cargo 1.99, `build/y/<hash>/run/stdout` from Cargo 1.100. A run whose
/// fingerprint was dropped is not one Cargo would take.
fn baked_output(target: &Path) -> String {
    let debug = target.join("debug");
    let entries = |dir: PathBuf| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    };
    entries(debug.join("build"))
        .flat_map(|dir| {
            let v1 = dir
                .file_name()
                .map(|name| debug.join(FINGERPRINT_DIR).join(name));
            let units = entries(dir.clone())
                .map(|unit| (unit.join("run/stdout"), Some(unit.join(UNIT_FINGERPRINT))));
            std::iter::once((dir.join("output"), v1)).chain(units)
        })
        .find(|(output, fingerprint)| {
            output.is_file() && fingerprint.as_ref().is_some_and(|dir| dir.is_dir())
        })
        .map(|(output, _)| std::fs::read_to_string(output).unwrap())
        .unwrap_or_default()
}

#[test]
fn a_build_script_that_baked_the_seed_checkout_in_reruns_from_the_lane() {
    let tmp = tempfile::tempdir().unwrap();
    let (seed, lane) = (tmp.path().join("seed"), tmp.path().join("lane"));
    baking_workspace(&seed);
    let old = SystemTime::now() - Duration::from_secs(600);
    for file in ["Cargo.toml", "y/Cargo.toml", "y/build.rs", "y/src/lib.rs"] {
        crate::core::test_mode::set_fixture_mtime(seed.join(file), old);
    }
    let seed_target = tmp.path().join("seed-target");
    build(&seed, &seed_target);
    assert!(baked_output(&seed_target).contains(&seed.display().to_string()));
    baking_workspace(&lane);
    let target = tmp.path().join("lane-target");
    std::fs::create_dir_all(&target).unwrap();
    copy_tree(&seed_target.join("debug"), &target.join("debug"));
    drop_foreign_units(&target.join("debug"), &seed, &[seed_target.join("debug")]).unwrap();
    let files: Vec<PathBuf> = ["Cargo.toml", "y/Cargo.toml", "y/build.rs", "y/src/lib.rs"]
        .iter()
        .map(PathBuf::from)
        .collect();
    align_mtimes(&lane, &seed, &files);

    build(&lane, &target);

    let baked = baked_output(&target);
    assert!(baked.contains(&lane.display().to_string()), "{baked}");
    assert!(!baked.contains(&seed.display().to_string()), "{baked}");
}

#[test]
fn touched_files_are_dated_and_symlinks_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(&root.join("a.txt"), "a");
    let outside = tmp.path().join("outside.txt");
    write(&outside, "o");
    let old = SystemTime::now() - Duration::from_secs(3600);
    crate::core::test_mode::set_fixture_mtime(&outside, old);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("link.txt")).unwrap();
    let now = SystemTime::now();

    let dated = touch_files(
        root,
        &[PathBuf::from("a.txt"), PathBuf::from("link.txt")],
        now,
    );

    assert_eq!(dated, 1);
    let modified = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
    assert!(modified(&root.join("a.txt")) >= now - Duration::from_secs(1));
    assert!(
        modified(&outside) < now - Duration::from_secs(60),
        "not followed"
    );
}

// ─── KT-1727 second review ───────────────────────────────────────────────────

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_fingerprint_directory_that_is_a_link_is_refused_and_nothing_it_leads_to_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let projects = tmp.path().join("projects");
    // What the link leads to looks like a foreign unit.
    write(
        &projects.join("my-project/notes"),
        &format!("{}", seed.join("x/src/lib.rs").display()),
    );
    let debug = tmp.path().join("lane-target/debug");
    std::fs::create_dir_all(&debug).unwrap();
    std::os::unix::fs::symlink(&projects, debug.join(FINGERPRINT_DIR)).unwrap();

    assert!(drop_foreign_units(&debug, &seed, &[]).is_err());
    assert!(projects.join("my-project/notes").is_file());
    for dir in [DEPS_DIR, BUILD_DIR] {
        let other = tmp.path().join(format!("lane-{dir}/debug"));
        std::fs::create_dir_all(other.join(FINGERPRINT_DIR)).unwrap();
        std::os::unix::fs::symlink(&projects, other.join(dir)).unwrap();
        assert!(drop_foreign_units(&other, &seed, &[]).is_err(), "{dir}");
    }
}

#[test]
fn a_foreign_build_script_compile_drops_its_run_as_well() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    // The compile names the checkout (`env!` in build.rs); its run printed nothing of it.
    write(
        &debug.join(".fingerprint/s-7777aaaa/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/s-7777aaaa/build_script_build-7777aaaa.d"),
        &format!(
            "# env-dep:CARGO_MANIFEST_DIR={}\n",
            seed.join("s").display()
        ),
    );
    write(
        &debug.join(".fingerprint/s-8888bbbb/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/s-8888bbbb/output"),
        "cargo:rerun-if-changed=build.rs\n",
    );
    write(
        &debug.join(".fingerprint/t-9999cccc/dep-lib-t"),
        "src/lib.rs",
    );
    write(&debug.join("build/t-9999cccc/output"), "");

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert_eq!(report.dropped, ["s-7777aaaa", "s-8888bbbb"]);
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn the_first_symlink_under_a_tree_is_found_without_following_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("target");
    write(&root.join("debug/deps/a.rlib"), "");
    assert_eq!(first_symlink(&root).unwrap(), None);
    assert_eq!(first_symlink(&tmp.path().join("absent")).unwrap(), None);
    std::os::unix::fs::symlink(tmp.path(), root.join("debug/deps/out")).unwrap();
    assert_eq!(
        first_symlink(&root).unwrap(),
        Some(root.join("debug/deps/out"))
    );
}

/// KT-1727 fourth review — dating the lane's files never goes through a link a
/// worker planted on the way, nor hangs on a FIFO.
#[cfg(unix)] // creates symlinks and a FIFO (libc::mkfifo) through std::os::unix
#[test]
fn files_are_dated_only_through_real_directories_and_only_when_regular() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("lane");
    let outside = tmp.path().join("home");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("rc"), "mine").unwrap();
    let old = SystemTime::now() - Duration::from_secs(90 * 24 * 3600);
    crate::core::test_mode::set_fixture_mtime(outside.join("rc"), old);
    std::os::unix::fs::symlink(&outside, root.join("src")).unwrap();
    let fifo = std::ffi::CString::new(root.join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    std::fs::write(root.join("kept.rs"), "x").unwrap();

    let dated = touch_files(
        &root,
        &[
            PathBuf::from("src/rc"),
            PathBuf::from("pipe"),
            PathBuf::from("kept.rs"),
        ],
        SystemTime::now(),
    );

    assert_eq!(dated, 1, "only the lane's own regular file");
    let mtime = std::fs::metadata(outside.join("rc"))
        .unwrap()
        .modified()
        .unwrap();
    assert!(
        mtime < SystemTime::now() - Duration::from_secs(24 * 3600),
        "outside untouched"
    );
}

// ─── KT-1727 Cargo 1.100 review ──────────────────────────────────────────────

/// A clean v2 unit `build/y/1234abcd` with a fingerprint, an `out/` and a `run/`.
fn clean_v2_unit(debug: &Path) -> PathBuf {
    let unit = debug.join("build/y/1234abcd");
    write(&unit.join("fingerprint/dep-lib-y"), "src/lib.rs");
    write(&unit.join("out/y-1234abcd.d"), "y: src/lib.rs\n");
    write(
        &unit.join("run/stdout"),
        "cargo:rerun-if-changed=build.rs\n",
    );
    unit
}

/// A clean v1 unit `y-1234abcd`: its fingerprint, rustc's dep-info, a script run.
fn clean_v1_unit(debug: &Path) {
    write(
        &debug.join(".fingerprint/y-1234abcd/dep-lib-y"),
        "src/lib.rs",
    );
    write(&debug.join("deps/y-1234abcd.d"), "y: src/lib.rs\n");
    write(&debug.join("build/y-1234abcd/output"), "");
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_link_at_a_unit_directory_or_a_file_it_holds_makes_the_lane_start_cold() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let elsewhere = tmp.path().join("elsewhere");
    write(&elsewhere.join("dir/dep-lib-y"), "src/lib.rs");
    write(&elsewhere.join("file"), "src/lib.rs");
    let v2 = [
        "fingerprint",
        "out",
        "run",
        "fingerprint/dep-lib-y",
        "out/y-1234abcd.d",
        "run/stdout",
    ];
    for (n, at) in v2.iter().enumerate() {
        let debug = tmp.path().join(format!("v2-{n}/debug"));
        let unit = clean_v2_unit(&debug);
        let link = unit.join(at);
        let to = if link.is_dir() { "dir" } else { "file" };
        std::fs::remove_dir_all(&link)
            .or_else(|_| std::fs::remove_file(&link))
            .unwrap();
        std::os::unix::fs::symlink(elsewhere.join(to), &link).unwrap();
        assert!(drop_foreign_units(&debug, &seed, &[]).is_err(), "{at}");
    }
    let v1 = [
        ".fingerprint/y-1234abcd/dep-lib-y",
        "deps/y-1234abcd.d",
        "build/y-1234abcd/output",
        "build/y-1234abcd",
    ];
    for (n, at) in v1.iter().enumerate() {
        let debug = tmp.path().join(format!("v1-{n}/debug"));
        clean_v1_unit(&debug);
        let link = debug.join(at);
        let to = if link.is_dir() { "dir" } else { "file" };
        std::fs::remove_dir_all(&link)
            .or_else(|_| std::fs::remove_file(&link))
            .unwrap();
        std::os::unix::fs::symlink(elsewhere.join(to), &link).unwrap();
        assert!(drop_foreign_units(&debug, &seed, &[]).is_err(), "{at}");
    }
    assert!(elsewhere.join("dir/dep-lib-y").is_file());
    assert!(elsewhere.join("file").is_file());
}

#[cfg(unix)] // creates FIFOs through libc::mkfifo
#[test]
fn a_fifo_in_a_unit_makes_the_lane_start_cold_without_blocking() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let places = [
        "build/y/1234abcd/fingerprint/dep-lib-y",
        "build/y/1234abcd/out/y-1234abcd.d",
        "build/y/1234abcd/run/stdout",
        ".fingerprint/y-1234abcd/dep-lib-y",
        "deps/y-1234abcd.d",
        "build/y-1234abcd/output",
    ];
    for (n, at) in places.iter().enumerate() {
        let debug = tmp.path().join(format!("t{n}/debug"));
        if at.starts_with("build/y/") {
            clean_v2_unit(&debug);
        } else {
            clean_v1_unit(&debug);
        }
        let fifo = debug.join(at);
        std::fs::remove_file(&fifo).unwrap();
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (send, receive) = std::sync::mpsc::channel();
        let seed = seed.clone();
        std::thread::spawn(move || {
            let _ = send.send(drop_foreign_units(&debug, &seed, &[]).is_err());
        });
        let refused = receive
            .recv_timeout(Duration::from_secs(20))
            .expect("a FIFO never blocks the scan");
        assert!(refused, "{at}");
    }
}

#[cfg(unix)] // removes the read permission through std::os::unix
#[test]
fn an_unreadable_unit_directory_makes_the_lane_start_cold() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    for (n, at) in ["build/y/1234abcd/out", "build/y/1234abcd/run", "deps"]
        .iter()
        .enumerate()
    {
        let debug = tmp.path().join(format!("t{n}/debug"));
        clean_v2_unit(&debug);
        clean_v1_unit(&debug);
        let dir = debug.join(at);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&dir).is_ok();
        let result = drop_foreign_units(&debug, &seed, &[]);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Root reads a directory whatever its mode: nothing to prove there.
        if !readable {
            assert!(result.is_err(), "{at}: {result:?}");
        }
    }
}

#[test]
fn a_v1_build_script_directory_holding_a_fingerprint_below_it_is_still_read() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    write(
        &debug.join(".fingerprint/foo-1234abcd/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/foo-1234abcd/output"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("foo/data").display()),
    );
    write(
        &debug.join("build/foo-1234abcd/sub/fingerprint/dep-lib-foo"),
        "src/lib.rs",
    );

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert!(
        report.dropped.contains(&"foo-1234abcd".to_string()),
        "{report:?}"
    );
}

#[test]
fn a_foreign_build_script_in_one_layout_drops_the_package_scripts_of_the_other() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    // `m`: the v1 run names the checkout; its v2 compile does not.
    write(
        &debug.join(".fingerprint/m-1111aaaa/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/m-1111aaaa/output"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("m").display()),
    );
    write(
        &debug.join("build/m/2222bbbb/fingerprint/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/m/2222bbbb/out/build_script_build.d"),
        "build.rs\n",
    );
    // `n`: the v2 run names the checkout; its v1 compile does not.
    write(
        &debug.join("build/n/3333cccc/fingerprint/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/n/3333cccc/run/stdout"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("n").display()),
    );
    write(
        &debug.join(".fingerprint/n-4444dddd/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/n-4444dddd/build_script_build-4444dddd.d"),
        "build.rs\n",
    );

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert_eq!(
        report.dropped,
        ["m-1111aaaa", "m/2222bbbb", "n-4444dddd", "n/3333cccc"]
    );
}

#[test]
fn a_foreign_build_script_compile_with_a_clean_run_drops_both_in_either_layout() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    let unit = |hash: &str| debug.join("build/s").join(hash);
    write(
        &unit("7777aaaa").join("fingerprint/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &unit("7777aaaa").join("out/build_script_build.d"),
        &format!(
            "# env-dep:CARGO_MANIFEST_DIR={}\n",
            seed.join("s").display()
        ),
    );
    write(
        &unit("8888bbbb").join("fingerprint/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &unit("8888bbbb").join("run/stdout"),
        "cargo:rerun-if-changed=build.rs\n",
    );
    // v1, the run names the checkout and the compile does not.
    write(
        &debug.join(".fingerprint/u-1111cccc/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/u-1111cccc/build_script_build-1111cccc.d"),
        "build.rs\n",
    );
    write(
        &debug.join(".fingerprint/u-2222dddd/run-build-script-build-script-build.json"),
        "{}",
    );
    write(
        &debug.join("build/u-2222dddd/output"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("u").display()),
    );

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert_eq!(
        report.dropped,
        ["s/7777aaaa", "s/8888bbbb", "u-1111cccc", "u-2222dddd"]
    );
}

#[test]
fn a_v2_run_whose_fingerprint_is_gone_still_drops_its_compile() {
    let tmp = tempfile::tempdir().unwrap();
    let seed = tmp.path().join("seed");
    let debug = tmp.path().join("lane-target/debug");
    let unit = |hash: &str| debug.join("build/r").join(hash);
    write(
        &unit("5555eeee").join("run/stdout"),
        &format!("cargo:rustc-env=DATA={}\n", seed.join("r/data").display()),
    );
    write(
        &unit("5656eeee").join("fingerprint/build-script-build-script-build.json"),
        "{}",
    );
    write(
        &unit("5656eeee").join("out/build_script_build.d"),
        "build.rs\n",
    );

    let report = drop_foreign_units(&debug, &seed, &[]).unwrap();

    assert_eq!(
        report.units, 1,
        "a unit without a fingerprint is not counted"
    );
    assert_eq!(report.dropped, ["r/5656eeee"]);
}

#[cfg(unix)] // creates a symlink through std::os::unix
#[test]
fn the_ignored_target_is_matched_as_given_and_as_resolved() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("real");
    std::fs::create_dir_all(real.join("seed/target/debug")).unwrap();
    let alias = tmp.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let real = real.canonicalize().unwrap();
    let debug = tmp.path().join("lane-target/debug");
    // rustc wrote the resolved path of the seed's own OUT_DIR.
    write(
        &debug.join(".fingerprint/p-2222bbbb/dep-lib-p"),
        "src/lib.rs",
    );
    write(
        &debug.join("deps/p-2222bbbb.d"),
        &format!(
            "# env-dep:OUT_DIR={}/seed/target/debug/build/p-3333cccc/out\n",
            real.display()
        ),
    );

    let report = drop_foreign_units(
        &debug,
        &alias.join("seed"),
        &[alias.join("seed/target/debug")],
    )
    .unwrap();

    assert!(report.dropped.is_empty(), "{report:?}");
}

#[cfg(unix)] // creates a symlink through std::os::unix
#[test]
fn a_fingerprint_that_is_a_link_is_not_listed_as_a_unit() {
    let tmp = tempfile::tempdir().unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    write(&elsewhere.join("run-build-script-x"), "x");
    let debug = tmp.path().join("debug");
    write(
        &debug.join("build/y/1234abcd/fingerprint/dep-lib-y"),
        "src/lib.rs",
    );
    std::fs::create_dir_all(debug.join("build/y/5678abcd")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, debug.join("build/y/5678abcd/fingerprint")).unwrap();
    std::fs::create_dir_all(debug.join(".fingerprint")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, debug.join(".fingerprint/z-1111aaaa")).unwrap();

    assert_eq!(
        unit_fingerprint_dirs(&debug),
        [debug.join("build/y/1234abcd/fingerprint")]
    );
}
