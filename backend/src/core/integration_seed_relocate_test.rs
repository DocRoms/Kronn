use super::*;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// How a report names a target.
fn text(path: &Path) -> String {
    path.display().to_string()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn mtime(path: &Path) -> SystemTime {
    std::fs::symlink_metadata(path).unwrap().modified().unwrap()
}

fn set_mtime(path: &Path, time: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// A seed root as a refresh leaves it: `target/debug` kept, built in
/// `build-61998-1796-6/target`, which is gone.
struct Seed {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    kept: PathBuf,
    debug: PathBuf,
    gone: PathBuf,
}

fn seed() -> Seed {
    let tmp = tempfile::tempdir().unwrap();
    // Not resolved: on macOS the temp dir is under `/var`, a link to `/private/var`.
    let root = tmp.path().join("kronn-seed/integ-1234abcd");
    let kept = root.join("target");
    let debug = kept.join("debug");
    std::fs::create_dir_all(&debug).unwrap();
    let gone = root.join("build-61998-1796-6/target");
    Seed {
        _tmp: tmp,
        root,
        kept,
        debug,
        gone,
    }
}

fn embed(target: &Path, unit: &str) -> String {
    format!(
        "pub const A: &[u8] = include_bytes!(\"{}/debug/build/{unit}/out/dist/a.js\");\n",
        target.display()
    )
}

/// A unit as utoipa-swagger-ui's: its build script's `OUT_DIR` holds an
/// `embed.rs` naming `target`, and the library's dep-info names that file.
fn unit_naming(seed: &Seed, unit: &str, target: &Path) -> (PathBuf, PathBuf) {
    let out = seed.debug.join("build").join(unit).join("out");
    write(&out.join("embed.rs"), embed(target, unit));
    write(&out.join("dist/a.js"), "a");
    let dep_info = seed.debug.join(format!("deps/{unit}.d"));
    write(
        &dep_info,
        format!(
            "{0}/debug/deps/lib{unit}.rmeta: src/lib.rs {0}/debug/build/{unit}/out/embed.rs \
             {0}/debug/build/{unit}/out/dist/a.js\n",
            target.display()
        ),
    );
    (out.join("embed.rs"), dep_info)
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn outputs_naming_a_gone_build_directory_name_the_kept_target_with_their_times_kept() {
    let seed = seed();
    let (embed_rs, dep_info) = unit_naming(&seed, "ui-1111", &seed.gone);
    let unit = seed.debug.join("build/ui-1111");
    let output = unit.join("output");
    write(
        &output,
        format!(
            "cargo:rustc-link-search=native={}/debug/build/ui-1111/out\n",
            seed.gone.display()
        ),
    );
    // Cargo relocates `output` from it by itself: never rewritten.
    let root_output = unit.join("root-output");
    let root_output_text = format!("{}/debug/build/ui-1111/out", seed.gone.display());
    write(&root_output, &root_output_text);
    let object = unit.join("out/a.o");
    let mut binary = b"\x7fELF\0\0".to_vec();
    binary.extend_from_slice(seed.gone.as_os_str().as_encoded_bytes());
    write(&object, &binary);
    let fingerprint = seed.debug.join(".fingerprint/ui-1111/lib-ui.json");
    write(&fingerprint, seed.gone.to_string_lossy().as_bytes());
    let past = SystemTime::now() - Duration::from_secs(3600);
    for file in [&embed_rs, &dep_info] {
        set_mtime(file, past);
    }

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 3, "{report:?}");
    assert_eq!(report.from, [text(&seed.gone)]);
    assert_eq!(report.dropped, 0);
    assert_eq!(read(&embed_rs), embed(&seed.kept, "ui-1111"));
    assert!(read(&output).contains(&format!("={}/debug/", seed.kept.display())));
    assert!(read(&dep_info).starts_with(&format!("{}/debug/deps/", seed.kept.display())));
    assert!(!read(&dep_info).contains(&seed.gone.display().to_string()));
    assert_eq!(read(&root_output), root_output_text);
    // Cargo compares times: a rewritten file is no newer than it was.
    assert_eq!(mtime(&embed_rs), past);
    assert_eq!(mtime(&dep_info), past);
    // An object is not read; Cargo's own fingerprints are never rewritten.
    assert_eq!(std::fs::read(&object).unwrap(), binary);
    assert_eq!(read(&fingerprint), seed.gone.to_string_lossy());
    assert!(!seed.debug.join(STAGING_DIR).exists());
    // Done once: a second pass finds nothing.
    let again = relocate(&seed.debug, &seed.kept, Durability::Synced).unwrap();
    assert!(again.is_empty(), "{again:?}");
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn any_other_target_is_relocated_the_owner_s_and_a_resolved_form_included() {
    let seed = seed();
    // The owner's target a pre-fix seed was bootstrapped from, gone since a
    // `cargo clean`; and a build directory written in its resolved form.
    let owner = seed.root.parent().unwrap().join("Kronn/target");
    let real_gone = seed.root.canonicalize().unwrap().join("build-7-8-9/target");
    let (owner_embed, _) = unit_naming(&seed, "ui-2222", &owner);
    let (gone_embed, _) = unit_naming(&seed, "ui-3333", &real_gone);

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 4, "{report:?}");
    let mut from = vec![text(&owner), text(&real_gone)];
    from.sort();
    assert_eq!(report.from, from);
    assert_eq!(read(&owner_embed), embed(&seed.kept, "ui-2222"));
    assert_eq!(read(&gone_embed), embed(&seed.kept, "ui-3333"));
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_build_directory_linked_back_by_hand_is_relocated_as_one_that_is_gone() {
    let seed = seed();
    // The workaround: `mkdir build-…; ln -s ../target build-…/target`.
    std::fs::create_dir_all(seed.gone.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("../target", &seed.gone).unwrap();
    let (embed_rs, _) = unit_naming(&seed, "ui-4444", &seed.gone);

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.from, [text(&seed.gone)], "{report:?}");
    assert_eq!(read(&embed_rs), embed(&seed.kept, "ui-4444"));
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_save_temps_listing_naming_the_old_directory_is_never_read_nor_rewritten() {
    let seed = seed();
    let (embed_rs, _) = unit_naming(&seed, "aws-lc-sys-5555", &seed.gone);
    // `-save-temps=obj` listings: nothing reads them, no dep-info names them.
    let out = seed.debug.join("build/aws-lc-sys-5555/out");
    let listing = out.join("build/sqlite3.s");
    let preprocessed = out.join("build/sqlite3.i");
    let text = format!(
        "\t.file \"{}/debug/build/aws-lc-sys-5555/out/sqlite3.c\"\n",
        seed.gone.display()
    );
    write(&listing, &text);
    write(&preprocessed, &text);
    let past = SystemTime::now() - Duration::from_secs(60);
    set_mtime(&listing, past);
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&listing).unwrap());

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(read(&embed_rs), embed(&seed.kept, "aws-lc-sys-5555"));
    assert_eq!(report.files, 2, "{report:?}");
    assert_eq!(read(&listing), text);
    assert_eq!(read(&preprocessed), text);
    assert_eq!(mtime(&listing), past);
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&listing).unwrap()),
        inode,
        "the listing keeps its blocks: never replaced"
    );
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn only_a_unit_of_this_debug_named_by_another_target_is_rewritten() {
    let seed = seed();
    let elsewhere = seed.root.parent().unwrap().join("other/target");
    std::fs::create_dir_all(elsewhere.join("debug/build/foreign-1212")).unwrap();
    std::fs::create_dir_all(seed.debug.join("build/ui-6666")).unwrap();
    let text = format!(
        "{root}/build-1/target/release/build/ui-6666/x {kept}/debug/build/ui-6666/x\n\
         {elsewhere}/debug/build/foreign-1212/out\n\
         relative/debug/build/ui-6666/x {root}/checkout/src/lib.rs\n",
        root = seed.root.display(),
        kept = seed.kept.display(),
        elsewhere = elsewhere.display(),
    );
    let output = seed.debug.join("build/ui-6666/output");
    write(&output, &text);
    std::fs::create_dir_all(seed.debug.join(".fingerprint/ui-6666")).unwrap();

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    // Nothing is rewritten. The unit directory of another target is never
    // looked up on the host (KT-2244 round 6, B2), even when it exists: its
    // unit builds again.
    assert_eq!((report.files, report.dropped), (0, 1), "{report:?}");
    assert_eq!(read(&output), text);
    assert!(!seed.debug.join(".fingerprint/ui-6666").exists());
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_unit_naming_a_unit_directory_that_is_gone_and_not_here_builds_again() {
    let seed = seed();
    let output = seed.debug.join("build/ui-7777/output");
    write(
        &output,
        format!(
            "cargo:rustc-link-search=native={}/debug/build/pruned-1313/out\n",
            seed.gone.display()
        ),
    );
    std::fs::create_dir_all(seed.debug.join(".fingerprint/ui-7777")).unwrap();
    std::fs::create_dir_all(seed.debug.join(".fingerprint/other-8888")).unwrap();

    let surveyed = survey(&seed.debug, &seed.kept).unwrap();
    assert_eq!(surveyed.dropped_sample, ["ui-7777"], "{surveyed:?}");
    assert!(
        seed.debug.join(".fingerprint/ui-7777").exists(),
        "a survey removes nothing"
    );

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.dropped, 1, "{report:?}");
    assert_eq!(report.dropped_sample, ["ui-7777"]);
    assert!(!seed.debug.join(".fingerprint/ui-7777").exists());
    assert!(seed.debug.join(".fingerprint/other-8888").exists());
}

#[cfg(unix)] // permissions through std::os::unix
#[test]
fn a_unit_whose_output_cannot_be_rewritten_rebuilds_in_either_cargo_layout() {
    use std::os::unix::fs::PermissionsExt;
    let seed = seed();
    // Up to Cargo 1.99: `build/<pkg>-<hash>` and `.fingerprint/<pkg>-<hash>`.
    let (v1_embed, _) = unit_naming(&seed, "ui-7777", &seed.gone);
    let v1_out = v1_embed.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(seed.debug.join(".fingerprint/ui-7777")).unwrap();
    std::fs::create_dir_all(seed.debug.join(".fingerprint/other-8888")).unwrap();
    // From Cargo 1.100: `build/<pkg>/<hash>/{fingerprint,run}`.
    let v2_unit = seed.debug.join("build/ui/9999");
    write(
        &v2_unit.join("run/stdout"),
        format!(
            "cargo:rustc-link-search=native={}/debug/build/ui/9999/out\n",
            seed.gone.display()
        ),
    );
    std::fs::create_dir_all(v2_unit.join("fingerprint")).unwrap();
    let mode = |dir: &Path, mode| {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    mode(&v1_out, 0o555);
    mode(&v2_unit.join("run"), 0o555);

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway);
    mode(&v1_out, 0o755);
    mode(&v2_unit.join("run"), 0o755);
    let report = report.unwrap();

    assert_eq!(report.dropped_sample, ["ui-7777", "ui/9999"], "{report:?}");
    assert!(!seed.debug.join(".fingerprint/ui-7777").exists());
    assert!(!v2_unit.join("fingerprint").exists());
    assert!(seed.debug.join(".fingerprint/other-8888").exists());
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_large_file_is_dropped_only_when_it_names_another_target() {
    let seed = seed();
    // Larger than what is rewritten in memory, read in several chunks.
    let filler = "x".repeat(MAX_REWRITTEN_BYTES as usize + CHUNK / 2);
    let quiet = seed.debug.join("build/big-1414/out/bindings.rs");
    write(&quiet, format!("// {filler}\n"));
    // Its path falls across a chunk boundary.
    let loud = seed.debug.join("build/big-1515/out/bindings.rs");
    let head = "y".repeat(CHUNK * 3 - 40);
    write(
        &loud,
        format!(
            "// {head}\ninclude_bytes!(\"{}/debug/build/big-1515/out/a\");\n// {filler}\n",
            seed.gone.display()
        ),
    );
    write(
        &seed.debug.join("deps/big.d"),
        format!(
            "{0}/debug/deps/libbig.rmeta: {0}/debug/build/big-1414/out/bindings.rs \
             {0}/debug/build/big-1515/out/bindings.rs\n",
            seed.kept.display()
        ),
    );
    std::fs::create_dir_all(seed.debug.join(".fingerprint/big-1414")).unwrap();
    std::fs::create_dir_all(seed.debug.join(".fingerprint/big-1515")).unwrap();

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.dropped_sample, ["big-1515"], "{report:?}");
    assert_eq!(report.files, 0);
    assert!(seed.debug.join(".fingerprint/big-1414").exists());
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_link_in_the_outputs_is_neither_read_nor_written_through() {
    let seed = seed();
    let outside = seed.root.join("outside.rs");
    write(&outside, embed(&seed.gone, "ui-1212"));
    let out = seed.debug.join("build/ui-1212/out");
    std::fs::create_dir_all(&out).unwrap();
    std::os::unix::fs::symlink(&outside, out.join("embed.rs")).unwrap();
    // A linked directory on the way to a named file is not walked either.
    let elsewhere = seed.root.join("elsewhere");
    write(&elsewhere.join("embed.rs"), embed(&seed.gone, "ui-1212"));
    std::os::unix::fs::symlink(&elsewhere, out.join("dist")).unwrap();
    std::fs::create_dir_all(seed.debug.join("deps")).unwrap();
    std::os::unix::fs::symlink(&outside, seed.debug.join("deps/x.d")).unwrap();
    write(
        &seed.debug.join("deps/y.d"),
        format!(
            "{0}/debug/deps/liby.rmeta: {0}/debug/build/ui-1212/out/embed.rs \
             {0}/debug/build/ui-1212/out/dist/embed.rs\n",
            seed.kept.display()
        ),
    );

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert!(report.is_empty(), "{report:?}");
    assert_eq!(read(&outside), embed(&seed.gone, "ui-1212"));
    assert_eq!(
        read(&elsewhere.join("embed.rs")),
        embed(&seed.gone, "ui-1212")
    );
    assert!(std::fs::symlink_metadata(out.join("embed.rs"))
        .unwrap()
        .is_symlink());
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_target_path_with_a_space_is_relocated_as_each_file_writes_it() {
    let seed = seed();
    let old = seed.root.join("old target");
    let lane = seed.root.join("lane target");
    let (embed_rs, dep_info) = unit_naming(&seed, "ui-1616", &old);
    // rustc escapes a space in a dep-info.
    let escaped_old = old.display().to_string().replace(' ', "\\ ");
    write(
        &dep_info,
        format!("{escaped_old}/debug/deps/libui.rmeta: {escaped_old}/debug/build/ui-1616/out/embed.rs\n"),
    );

    let report = relocate(&seed.debug, &lane, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 2, "{report:?}");
    assert_eq!(report.from, std::slice::from_ref(&old));
    assert_eq!(read(&embed_rs), embed(&lane, "ui-1616"));
    let escaped_lane = lane.display().to_string().replace(' ', "\\ ");
    assert_eq!(
        read(&dep_info),
        format!("{escaped_lane}/debug/deps/libui.rmeta: {escaped_lane}/debug/build/ui-1616/out/embed.rs\n")
    );
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn what_a_crash_left_staged_is_removed_and_a_survey_writes_nothing() {
    let seed = seed();
    let (embed_rs, _) = unit_naming(&seed, "ui-1717", &seed.gone);
    let leftover = seed.debug.join(STAGING_DIR).join("0");
    write(&leftover, "half written");

    let surveyed = survey(&seed.debug, &seed.kept).unwrap();
    assert_eq!(surveyed.files, 2, "{surveyed:?}");
    assert_eq!(read(&embed_rs), embed(&seed.gone, "ui-1717"));
    assert!(leftover.exists(), "a survey removes nothing");

    relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert!(!seed.debug.join(STAGING_DIR).exists());
    assert_eq!(read(&embed_rs), embed(&seed.kept, "ui-1717"));
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn the_report_names_a_bounded_sample() {
    let seed = seed();
    for at in 0..SAMPLE + 3 {
        let unit = format!("ui-{at:04}");
        write(
            &seed.debug.join(format!("build/{unit}/output")),
            format!(
                "cargo:rustc-link-search=native={}/build-{at}/target/debug/build/{unit}/out\n\
                 cargo:rustc-link-search=native={}/debug/build/gone-{at}/out\n",
                seed.root.display(),
                seed.gone.display()
            ),
        );
        std::fs::create_dir_all(seed.debug.join(format!(".fingerprint/{unit}"))).unwrap();
    }

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.files, SAMPLE + 3);
    assert_eq!(report.dropped, SAMPLE + 3);
    assert_eq!(report.from.len(), SAMPLE);
    assert_eq!(report.dropped_sample.len(), SAMPLE);
}

/// A lane target under a project directory whose name holds `delimiters`.
fn lane_under(project: &str) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("Code").join(project);
    let lane = repo.join("target/wt-x");
    std::fs::create_dir_all(lane.join("debug")).unwrap();
    (tmp, repo, lane)
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_project_path_holding_brackets_names_its_own_target_and_is_never_doubled() {
    let (_tmp, repo, lane) = lane_under("app (2) [copy] {x},y;z|w");
    let debug = lane.join("debug");
    // Its own output, as Cargo wrote it in the lane.
    let own_output = debug.join("build/ring-1/output");
    let own_text = format!(
        "cargo:rustc-link-search=native={}/debug/build/ring-1/out\n",
        lane.display()
    );
    write(&own_output, &own_text);
    // A clone's, naming the seed's build directory under the same project.
    let gone = repo.join("target/kronn-seed/integ-1/build-7-8-9/target");
    let embed_rs = debug.join("build/ui-1/out/embed.rs");
    write(&embed_rs, embed(&gone, "ui-1"));
    // rustc escapes a space in a dep-info.
    write(
        &debug.join("deps/ui.d"),
        format!(
            "{0}/debug/deps/libui.rmeta: {0}/debug/build/ui-1/out/embed.rs\n",
            gone.display().to_string().replace(' ', "\\ ")
        ),
    );

    let report = relocate(&debug, &lane, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 2, "{report:?}");
    assert_eq!(report.from, [text(&gone)]);
    assert_eq!(report.dropped, 0);
    assert_eq!(
        read(&own_output),
        own_text,
        "its own path is never rewritten"
    );
    assert_eq!(read(&embed_rs), embed(&lane, "ui-1"));
    // A second pass, a survey included, finds nothing: no prefix is added again.
    assert!(survey(&debug, &lane).unwrap().is_empty());
    assert!(relocate(&debug, &lane, Durability::Throwaway)
        .unwrap()
        .is_empty());
    assert_eq!(read(&embed_rs), embed(&lane, "ui-1"));
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_directory_name_holding_an_equals_sign_or_a_quote_is_relocated() {
    let (_tmp, repo, lane) = lane_under("a=b it's:c");
    let debug = lane.join("debug");
    let gone = repo.join("old=target");
    let output = debug.join("build/sys-1/output");
    write(
        &output,
        format!(
            "cargo:rustc-link-search=native={}/debug/build/sys-1/out\n",
            gone.display()
        ),
    );
    let embed_rs = debug.join("build/sys-1/out/embed.rs");
    write(&embed_rs, embed(&gone, "sys-1"));
    write(
        &debug.join("deps/sys.d"),
        format!(
            "{0}/debug/deps/libsys.rmeta: {0}/debug/build/sys-1/out/embed.rs\n",
            gone.display().to_string().replace(' ', "\\ ")
        ),
    );

    let report = relocate(&debug, &lane, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 3, "{report:?}");
    assert_eq!(report.from, [text(&gone)]);
    assert_eq!(
        read(&output),
        format!(
            "cargo:rustc-link-search=native={}/debug/build/sys-1/out\n",
            lane.display()
        )
    );
    assert_eq!(read(&embed_rs), embed(&lane, "sys-1"));
    assert!(survey(&debug, &lane).unwrap().is_empty());
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_target_nested_in_an_out_dir_is_relocated_by_its_outer_root() {
    let seed = seed();
    std::fs::create_dir_all(seed.debug.join("build/nested-1/out/target/debug/deps")).unwrap();
    let dep_info = seed.debug.join("deps/nested.d");
    write(
        &dep_info,
        format!(
            "{0}/debug/deps/libnested.rmeta: {0}/debug/build/nested-1/out/target/debug/deps/libx.rlib\n",
            seed.gone.display()
        ),
    );

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.from, [text(&seed.gone)], "{report:?}");
    assert_eq!(
        read(&dep_info),
        format!(
            "{0}/debug/deps/libnested.rmeta: {0}/debug/build/nested-1/out/target/debug/deps/libx.rlib\n",
            seed.kept.display()
        )
    );
}

#[cfg(unix)] // raw errno values through libc
#[test]
fn only_a_file_that_can_never_be_rewritten_drops_its_unit_a_full_disk_fails_the_pass() {
    assert!(cannot_rewrite(&io::Error::from_raw_os_error(libc::EACCES)));
    assert!(cannot_rewrite(&io::Error::from_raw_os_error(libc::EPERM)));
    assert!(cannot_rewrite(&io::Error::from_raw_os_error(libc::ELOOP)));
    assert!(!cannot_rewrite(&io::Error::from_raw_os_error(libc::ENOSPC)));
    assert!(!cannot_rewrite(&io::Error::from_raw_os_error(libc::EIO)));
    assert!(!cannot_rewrite(&io::Error::from_raw_os_error(libc::EDQUOT)));
}

#[test]
fn a_debug_that_is_missing_has_nothing_to_relocate() {
    let seed = seed();
    let report = relocate(
        &seed.root.join("nowhere/debug"),
        &seed.kept,
        Durability::Throwaway,
    )
    .unwrap();
    assert!(report.is_empty());
}

/// A unit whose `OUT_DIR` file, named by the library's dep-info, holds `line`.
fn generated(debug: &Path, unit: &str, target: &Path, line: &str) -> PathBuf {
    let file = debug.join(format!("build/{unit}/out/gen.rs"));
    write(&file, line);
    write(
        &debug.join(format!("deps/{unit}.d")),
        format!(
            "{0}/debug/deps/lib{unit}.rmeta: {0}/debug/build/{unit}/out/gen.rs\n",
            target.display()
        ),
    );
    file
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_path_after_a_comma_a_semicolon_or_a_bracket_keeps_the_text_before_it() {
    let seed = seed();
    let gone = text(&seed.gone);
    let kept = text(&seed.kept);
    let output = seed.debug.join("build/sdk-1/output");
    let lines = |target: &str| {
        format!(
            "cargo:rustc-env=SDK=/opt/sdk,{target}/debug/build/sdk-1/out\n\
             cargo:rustc-env=PATHS=/opt/a;{target}/debug/build/sdk-1/out/b\n\
             cargo:rustc-env=LIST={{/opt/c|{target}/debug/build/sdk-1/out}}\n"
        )
    };
    write(&output, lines(&gone));
    let doc = |target: &str| {
        format!(
            "/// see [s]({target}/debug/build/doc-1/out/s.json) and \
             <{target}/debug/build/doc-1/out>\n"
        )
    };
    let made = generated(&seed.debug, "doc-1", &seed.gone, &doc(&gone));

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.from, [text(&seed.gone)], "{report:?}");
    assert_eq!(read(&output), lines(&kept));
    assert_eq!(read(&made), doc(&kept));
    assert!(survey(&seed.debug, &seed.kept).unwrap().is_empty());
}

#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_directory_name_ending_in_an_equals_sign_is_one_path() {
    for project in ["a=", "dir.v2="] {
        let (_tmp, repo, lane) = lane_under(project);
        let debug = lane.join("debug");
        let gone = repo.join("old/target");
        let output = debug.join("build/sys-1/output");
        let line = |target: &Path| {
            format!(
                "cargo:rustc-link-search=native={}/debug/build/sys-1/out\n",
                target.display()
            )
        };
        write(&output, line(&gone));
        // The lane's own path, under the same project, is never cut either.
        let own = debug.join("build/own-1/output");
        let own_text = format!(
            "cargo:rustc-link-search=native={}/debug/build/own-1/out\n",
            lane.display()
        );
        write(&own, &own_text);

        let report = relocate(&debug, &lane, Durability::Throwaway).unwrap();

        assert_eq!(report.from, [text(&gone)], "{project}: {report:?}");
        assert_eq!(read(&output), line(&lane), "{project}");
        assert_eq!(read(&own), own_text, "{project}");
        assert!(survey(&debug, &lane).unwrap().is_empty(), "{project}");
    }
}

/// The `output` of `unit` names a unit directory that is gone and not in this
/// `debug/`, so the unit must build again.
fn dangling_output(unit_dir: &Path) {
    write(
        &unit_dir.join("output"),
        "cargo:rustc-link-search=native=/nonexistent/target/debug/build/zz-1/out\n",
    );
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_linked_fingerprint_directory_never_leads_a_drop_out_of_the_debug() {
    let seed = seed();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("Repositories");
    write(&victim.join("keep.txt"), "mine");
    // `ln -s /Users/x debug/.fingerprint; mkdir debug/build/Repositories`.
    std::os::unix::fs::symlink(outside.path(), seed.debug.join(".fingerprint")).unwrap();
    dangling_output(&seed.debug.join("build/Repositories"));

    let surveyed = survey(&seed.debug, &seed.kept).unwrap();
    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(surveyed.dropped, 0, "{surveyed:?}");
    assert_eq!(report.dropped, 0, "{report:?}");
    assert_eq!(read(&victim.join("keep.txt")), "mine");
    assert!(std::fs::symlink_metadata(seed.debug.join(".fingerprint"))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_linked_directory_on_the_way_to_a_fingerprint_is_never_followed() {
    let seed = seed();
    let outside = tempfile::tempdir().unwrap();
    // Cargo 1.100's layout: `build/<pkg>/<hash>/fingerprint`, here a link out,
    // and the older `.fingerprint/<pkg>` fallback a link out too.
    write(&outside.path().join("fp/keep.txt"), "mine");
    write(&outside.path().join("old/keep.txt"), "mine");
    let unit = seed.debug.join("build/pkg/0123456789abcdef");
    std::fs::create_dir_all(&unit).unwrap();
    std::os::unix::fs::symlink(outside.path().join("fp"), unit.join("fingerprint")).unwrap();
    std::fs::create_dir_all(seed.debug.join(".fingerprint")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("old"),
        seed.debug.join(".fingerprint/pkg"),
    )
    .unwrap();
    dangling_output(&unit);

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.dropped, 0, "{report:?}");
    assert_eq!(read(&outside.path().join("fp/keep.txt")), "mine");
    assert_eq!(read(&outside.path().join("old/keep.txt")), "mine");
    // A link anywhere on the way stops it: the `.fingerprint/pkg` fallback
    // here is a link too, and was not followed either.
    assert!(
        std::fs::symlink_metadata(seed.debug.join(".fingerprint/pkg"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_debug_holding_dsym_links_is_relocated_its_links_kept() {
    let seed = seed();
    let (embed_rs, _) = unit_naming(&seed, "ui-1919", &seed.gone);
    // `split-debuginfo=packed`: `deps/x.dSYM` and its link beside the binary.
    std::fs::create_dir_all(seed.debug.join("deps/x-1.dSYM")).unwrap();
    std::os::unix::fs::symlink("deps/x-1.dSYM", seed.debug.join("x.dSYM")).unwrap();

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.from, [text(&seed.gone)], "{report:?}");
    assert_eq!(read(&embed_rs), embed(&seed.kept, "ui-1919"));
    assert!(std::fs::symlink_metadata(seed.debug.join("x.dSYM"))
        .unwrap()
        .file_type()
        .is_symlink());
}

#[cfg(unix)] // a file name that is not UTF-8 through std::os::unix
#[test]
fn a_target_that_is_not_utf8_is_reported_lossily_and_serialises() {
    use std::os::unix::ffi::OsStrExt;
    let seed = seed();
    let odd = seed
        .root
        .join(OsStr::from_bytes(b"build-\xff"))
        .join("target");
    let line = |target: &Path| {
        let mut bytes = b"cargo:rustc-link-search=native=".to_vec();
        bytes.extend_from_slice(target.as_os_str().as_bytes());
        bytes.extend_from_slice(b"/debug/build/ui-2020/out\n");
        bytes
    };
    let output = seed.debug.join("build/ui-2020/output");
    write(&output, line(&odd));

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(std::fs::read(&output).unwrap(), line(&seed.kept));
    assert_eq!(report.from, [odd.to_string_lossy().into_owned()]);
    let json = serde_json::to_string(&report).unwrap();
    assert!(json.contains('\u{fffd}'), "{json}");
}

/// KT-2244 (round 5, E-8) — a path list's first element is a path of its own:
/// `PATH=/usr/lib:<seed>/…` keeps `/usr/lib:`, in an `output` and in a
/// dep-info's `env-dep` line alike.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_path_list_keeps_its_first_element_beside_a_directory_ending_in_an_equals_sign() {
    let seed = seed();
    let gone = text(&seed.gone);
    let kept = text(&seed.kept);
    let output = seed.debug.join("build/sys-1/output");
    let lines = |target: &str| {
        format!(
            "cargo:rustc-env=LD_LIBRARY_PATH=/usr/lib:{target}/debug/build/sys-1/out\n\
             cargo:rustc-env=PKG_CONFIG_PATH=/opt/a/lib/pkgconfig:/opt/b:{target}/debug/build/sys-1/out/pc\n"
        )
    };
    write(&output, lines(&gone));
    let dep_info = seed.debug.join("deps/sys-1.d");
    let deps = |target: &str| {
        format!(
            "{target}/debug/deps/libsys-1.rmeta: src/lib.rs\n\n# env-dep:PATH=/bin:{target}/debug/build/sys-1/out\n"
        )
    };
    write(&dep_info, deps(&gone));

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.from, std::slice::from_ref(&gone), "{report:?}");
    assert_eq!(read(&output), lines(&kept));
    assert_eq!(read(&dep_info), deps(&kept));
    assert!(survey(&seed.debug, &seed.kept).unwrap().is_empty());
}

/// KT-2244 (round 5, E-10) — in Cargo's v1 layout a unit is one directory,
/// `build/<pkg>-<hash>`: a file of its `out/` that names a unit directory that
/// is gone drops `.fingerprint/<pkg>-<hash>`, never a `fingerprint/` the build
/// script made in its own `out/`.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_v1_out_dir_file_naming_what_is_gone_drops_the_unit_s_own_fingerprint() {
    let seed = seed();
    let out = seed.debug.join("build/ui-7777/out");
    write(&out.join("fingerprint/kept.txt"), "the build script's");
    std::fs::create_dir_all(seed.debug.join(".fingerprint/ui-7777")).unwrap();
    generated(
        &seed.debug,
        "ui-7777",
        &seed.kept,
        "include!(\"/nonexistent/target/debug/build/zz-1/out/x.rs\");\n",
    );

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.dropped_sample, ["ui-7777"], "{report:?}");
    assert!(!seed.debug.join(".fingerprint/ui-7777").exists());
    assert_eq!(
        read(&out.join("fingerprint/kept.txt")),
        "the build script's"
    );
}

fn opened(debug: &Path) -> Dir {
    open_debug(debug).unwrap().unwrap()
}

/// KT-2244 (round 5, D-7) — a pass that runs past its time or its entries
/// stops and fails, saying so; nothing is half done that a later pass cannot
/// finish.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_relocation_past_its_time_or_its_entries_stops_and_fails() {
    let seed = seed();
    let (embed_rs, _) = unit_naming(&seed, "ui-1212", &seed.gone);
    let out_of_time = Limits {
        time: Duration::ZERO,
        ..Limits::default()
    };
    std::thread::sleep(Duration::from_millis(2));
    let error = relocate_in(
        &opened(&seed.debug),
        &seed.kept,
        Durability::Throwaway,
        out_of_time,
    )
    .unwrap_err();
    assert!(over_budget(&error), "{error}");
    let few = Limits {
        entries: 3,
        ..Limits::default()
    };
    let error = survey_in(&opened(&seed.debug), &seed.kept, few).unwrap_err();
    assert!(over_budget(&error), "{error}");
    let unread = Limits {
        read_bytes: 8,
        ..Limits::default()
    };
    let error = survey_in(&opened(&seed.debug), &seed.kept, unread).unwrap_err();
    assert!(over_budget(&error), "{error}");
    assert_eq!(read(&embed_rs), embed(&seed.gone, "ui-1212"));
    // Within bounds, the next pass finishes the job.
    relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();
    assert_eq!(read(&embed_rs), embed(&seed.kept, "ui-1212"));
}

/// KT-2244 (round 5, D-7) — a file that would grow past what is rewritten in
/// memory (short paths, a long new target) is never rewritten: its unit
/// rebuilds; a dep-info outside a unit fails the pass instead. A file larger
/// than what is scanned cannot vouch for its unit either.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_file_too_dense_or_too_large_is_never_rewritten_its_unit_rebuilds() {
    let tmp = tempfile::tempdir().unwrap();
    let gone = Path::new("/g");
    let lane = tmp
        .path()
        .join("a-long-lane-target-name/".repeat(4))
        .join("wt");
    let debug = lane.join("debug");
    let line = |target: &Path| format!("{}/debug/build/u-1/o\n", target.display());
    let dense = line(gone).repeat(MAX_REWRITTEN_BYTES as usize / 20);
    write(&debug.join("build/u-1/output"), &dense);
    std::fs::create_dir_all(debug.join(".fingerprint/u-1")).unwrap();
    let huge = format!("// {}\n", "z".repeat(MAX_SCANNED_BYTES as usize + 10));
    write(&debug.join("build/big-2/output"), &huge);
    std::fs::create_dir_all(debug.join(".fingerprint/big-2")).unwrap();

    let report = relocate(&debug, &lane, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 0, "{report:?}");
    assert_eq!(report.dropped_sample, ["big-2", "u-1"], "{report:?}");
    assert_eq!(read(&debug.join("build/u-1/output")), dense);

    // A dep-info of no unit, as dense: the pass fails.
    write(
        &debug.join("deps/u-1.d"),
        format!("{}/debug/deps/x: \\\n", gone.display()).repeat(MAX_REWRITTEN_BYTES as usize / 20),
    );
    let error = relocate(&debug, &lane, Durability::Throwaway).unwrap_err();
    assert!(over_budget(&error), "{error}");
}

/// KT-2244 (round 5, B-4) — a unit directory on another file system (a mount
/// point) is never entered: nothing below it is read, rewritten or removed.
#[cfg(unix)] // the mount probe is read by the POSIX directory walk (rooted_fd)
#[test]
fn a_unit_directory_on_another_file_system_is_never_entered() {
    let seed = seed();
    let unit = format!("mnt-kt2244-{}", std::process::id());
    let output = seed.debug.join("build").join(&unit).join("output");
    let line = format!(
        "cargo:rustc-link-search=native={}/debug/build/{unit}/out\n",
        seed.gone.display()
    );
    write(&output, &line);
    crate::core::rooted_fd::mount_probe::pretend_mounted(OsStr::new(&unit));

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway);

    crate::core::rooted_fd::mount_probe::forget(OsStr::new(&unit));
    assert!(report.unwrap().is_empty());
    assert_eq!(read(&output), line);
}

/// KT-2244 (round 5, D-7) — a file with several names is read once per
/// name the walk reaches, and each name ends naming the new target.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_hard_linked_output_has_each_of_its_names_relocated() {
    let seed = seed();
    let (embed_rs, _) = unit_naming(&seed, "ui-3030", &seed.gone);
    std::fs::hard_link(&embed_rs, embed_rs.with_file_name("embed2.rs")).unwrap();
    let dep_info = seed.debug.join("deps/ui-3030.d");
    let mut text = read(&dep_info);
    text.insert_str(
        text.len() - 1,
        &format!(" {}/debug/build/ui-3030/out/embed2.rs", seed.gone.display()),
    );
    write(&dep_info, text);

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    // The dep-info and both names of `embed.rs`.
    assert_eq!(report.files, 3, "{report:?}");
    assert_eq!(read(&embed_rs), embed(&seed.kept, "ui-3030"));
    assert_eq!(
        read(&embed_rs.with_file_name("embed2.rs")),
        embed(&seed.kept, "ui-3030")
    );
}

// KT-2244 round 6.

fn hook(point: &'static str, action: impl FnMut() + 'static) {
    crate::core::integration_seed::test_hook::set(point, action);
}

fn unhook() {
    crate::core::integration_seed::test_hook::clear();
}

/// What a pass came to on disk and in its report, times left out.
fn outcome(report: &RelocationReport, fingerprint: &Path) -> (usize, usize, Vec<String>, bool) {
    (
        report.files,
        report.dropped,
        report.dropped_sample.clone(),
        fingerprint.exists(),
    )
}

/// KT-2244 (round 6, B2) — a path in a file of the lane that names a unit of
/// another directory is never looked up on the host: the pass comes to the
/// same whether that directory exists or not, so a worker learns nothing of
/// what the host holds from what its lane keeps or drops.
#[test]
fn a_unit_named_outside_the_lane_is_classified_without_a_host_lookup() {
    let run = |present: bool| {
        let seed = seed();
        let outside = seed.root.parent().unwrap().join("outside");
        if present {
            std::fs::create_dir_all(outside.join("debug/build/secret-1")).unwrap();
        }
        write(
            &seed.debug.join("build/ui-4040/output"),
            format!(
                "cargo:rustc-link-search=native={}/debug/build/secret-1/x\n",
                outside.display()
            ),
        );
        let fingerprint = seed.debug.join(".fingerprint/ui-4040");
        std::fs::create_dir_all(&fingerprint).unwrap();
        let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();
        outcome(&report, &fingerprint)
    };
    assert_eq!(run(true), run(false));
}

/// KT-2244 (round 6, S1) — the `OUT_DIR` paths kept to be read next are
/// bounded in bytes, not only in count.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn named_paths_past_the_byte_cap_stop_the_pass_over_budget() {
    let seed = seed();
    unit_naming(&seed, "ui-5050", &seed.gone);
    let tight = Limits {
        named_bytes: 16,
        ..Limits::default()
    };
    let error = survey_in(&opened(&seed.debug), &seed.kept, tight).unwrap_err();
    assert!(over_budget(&error), "{error}");
}

/// KT-2244 (round 6, S1) — a path named deeper than a rooted walk goes is
/// refused, never walked.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_named_path_deeper_than_max_depth_is_refused() {
    let seed = seed();
    let deep = "a/".repeat(crate::core::rooted_fd::MAX_DEPTH + 2);
    std::fs::create_dir_all(seed.debug.join("build/deep-1/out")).unwrap();
    write(
        &seed.debug.join("deps/deep-1.d"),
        format!(
            "{0}/debug/deps/libdeep.rmeta: {0}/debug/build/deep-1/out/{deep}f.rs\n",
            seed.gone.display()
        ),
    );
    let error = survey(&seed.debug, &seed.kept).unwrap_err();
    assert!(over_budget(&error), "{error}");
}

/// KT-2244 (round 6, S1) — walking the named files keeps to the pass's clock.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn the_named_files_walk_stops_at_the_deadline() {
    let seed = seed();
    std::fs::create_dir_all(seed.debug.join("build/many-1/out")).unwrap();
    let mut line = format!("{}/debug/deps/libmany.rmeta:", seed.gone.display());
    for i in 0..200 {
        line.push_str(&format!(
            " {}/debug/build/many-1/out/missing-{i}.rs",
            seed.gone.display()
        ));
    }
    write(&seed.debug.join("deps/many-1.d"), line + "\n");
    hook("relocate-named-files", || {
        std::thread::sleep(Duration::from_millis(600))
    });
    let limits = Limits {
        time: Duration::from_millis(500),
        ..Limits::default()
    };
    let result = survey_in(&opened(&seed.debug), &seed.kept, limits);
    unhook();
    let error = result.unwrap_err();
    assert!(over_budget(&error), "{error}");
}

/// KT-2244 (round 6, S2) — what a crash left staged is removed within the
/// pass's bounds: past them the pass stops, the rest left in place.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_staging_larger_than_the_entry_limit_is_not_swept_past_the_bound() {
    let seed = seed();
    unit_naming(&seed, "ui-6060", &seed.gone);
    let staging = seed.debug.join(STAGING_DIR);
    for i in 0..50 {
        write(&staging.join(format!("left-{i}")), "x");
    }
    let few = Limits {
        entries: 20,
        ..Limits::default()
    };
    let error =
        relocate_in(&opened(&seed.debug), &seed.kept, Durability::Throwaway, few).unwrap_err();
    assert!(over_budget(&error), "{error}");
    assert!(staging.exists(), "the staging was swept past the bound");
}

/// KT-2244 (round 6, S5) — a file that another process grows while it is read
/// is no file read whole: the pass fails, and the file is left as it is.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_file_that_grows_during_the_read_fails_the_pass() {
    let seed = seed();
    let (embed_rs, _) = unit_naming(&seed, "ui-7070", &seed.gone);
    let growing = embed_rs.clone();
    hook("relocate-file-opened", move || {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&growing)
            .unwrap();
        file.write_all(b"// more\n").unwrap();
    });
    let result = relocate(&seed.debug, &seed.kept, Durability::Throwaway);
    unhook();
    let error = result.unwrap_err();
    assert!(over_budget(&error), "{error}");
    assert!(
        read(&embed_rs).starts_with(&embed(&seed.gone, "ui-7070")),
        "{}",
        read(&embed_rs)
    );
}

/// KT-2244 (round 6, S6) — a dep-info of no unit too large to rewrite that
/// names another target fails the pass: no unit could rebuild for it.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn an_unowned_dep_info_over_32_mib_with_a_foreign_path_fails_the_pass() {
    let seed = seed();
    std::fs::create_dir_all(seed.debug.join("build/gen-1/out")).unwrap();
    let mut text = format!(
        "{0}/debug/deps/libgen.rmeta: {0}/debug/build/gen-1/out/gen.rs\n",
        seed.gone.display()
    );
    text.push_str(&format!("# {}\n", "z".repeat(MAX_REWRITTEN_BYTES as usize)));
    write(&seed.debug.join("deps/gen-1.d"), &text);
    let error = survey(&seed.debug, &seed.kept).unwrap_err();
    assert!(over_budget(&error), "{error}");
}

/// KT-2244 (round 6, NIT 3) — a rewritten file keeps its permissions, never a
/// setuid, setgid or sticky bit.
#[cfg(unix)] // asserts POSIX mode bits, which Windows does not have
#[test]
fn a_relocated_file_never_keeps_a_setuid_bit() {
    use std::os::unix::fs::PermissionsExt;
    let seed = seed();
    let output = seed.debug.join("build/ui-8080/output");
    write(
        &output,
        format!(
            "cargo:rustc-link-search=native={}/debug/build/ui-8080/out\n",
            seed.gone.display()
        ),
    );
    std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o4755)).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
    if mode(&output) != 0o4755 {
        // A sandbox (macOS's denies `file-write-setugid`) strips the bit.
        eprintln!("skipped: no setuid bit can be set here");
        return;
    }

    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 1, "{report:?}");
    assert_eq!(mode(&output), 0o755);
}

/// KT-2244 (round 6, NIT 4) — a socket at a dep-info's name is no file: it is
/// skipped, and the pass goes on.
#[cfg(unix)] // binds a Unix socket through std::os::unix
#[test]
fn a_socket_at_a_dep_info_name_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("t");
    let debug = target.join("debug");
    std::fs::create_dir_all(debug.join("deps")).unwrap();
    let _socket = match std::os::unix::net::UnixListener::bind(debug.join("deps/x.d")) {
        Ok(socket) => socket,
        // A sandbox may refuse to bind any socket.
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("skipped: no socket can be bound here ({error})");
            return;
        }
        Err(error) => panic!("{error}"),
    };

    let report = relocate(&debug, &target, Durability::Throwaway).unwrap();

    assert!(report.is_empty(), "{report:?}");
}

/// KT-2244 (round 6, NIT 5) — a file another process replaced since it was
/// read is never overwritten with what was read.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_file_replaced_before_its_rename_is_kept() {
    let seed = seed();
    let output = seed.debug.join("build/ui-9090/output");
    write(
        &output,
        format!(
            "cargo:rustc-link-search=native={}/debug/build/ui-9090/out\n",
            seed.gone.display()
        ),
    );
    let replaced = output.clone();
    hook("relocate-before-rename", move || {
        let fresh = replaced.with_file_name("fresh");
        std::fs::write(&fresh, "cargo:rerun-if-changed=new\n").unwrap();
        std::fs::rename(&fresh, &replaced).unwrap();
    });
    let result = relocate(&seed.debug, &seed.kept, Durability::Throwaway);
    unhook();
    assert_eq!(read(&output), "cargo:rerun-if-changed=new\n", "{result:?}");
}

/// KT-2244 (round 6, NIT 8) — the staging directory is made by the pass,
/// never adopted: a link planted there fails the pass, and no unit is dropped
/// on its account.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_link_planted_at_the_staging_fails_the_pass_and_drops_no_unit() {
    let seed = seed();
    write(
        &seed.debug.join("build/ui-1010/output"),
        format!(
            "cargo:rustc-link-search=native={}/debug/build/ui-1010/out\n",
            seed.gone.display()
        ),
    );
    let fingerprint = seed.debug.join(".fingerprint/ui-1010");
    std::fs::create_dir_all(&fingerprint).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let (planted, staging) = (outside.path().to_path_buf(), seed.debug.join(STAGING_DIR));
    hook("relocate-staging-swept", move || {
        std::os::unix::fs::symlink(&planted, &staging).unwrap();
    });
    let result = relocate(&seed.debug, &seed.kept, Durability::Throwaway);
    unhook();
    assert!(result.is_err(), "{result:?}");
    assert!(fingerprint.exists(), "a unit was dropped for the staging");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

/// KT-2244 (round 6, NIT 10) — a file two units share by a hard link counts
/// the same surveyed and relocated: each of its names is.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn a_hard_linked_output_shared_by_two_units_counts_the_same_surveyed_and_relocated() {
    let seed = seed();
    let first = seed.debug.join("build/a-1/output");
    write(
        &first,
        format!(
            "cargo:rustc-link-search=native={}/debug/build/a-1/out\n",
            seed.gone.display()
        ),
    );
    std::fs::create_dir_all(seed.debug.join("build/b-2")).unwrap();
    std::fs::hard_link(&first, seed.debug.join("build/b-2/output")).unwrap();

    let surveyed = survey(&seed.debug, &seed.kept).unwrap();
    let report = relocate(&seed.debug, &seed.kept, Durability::Throwaway).unwrap();

    assert_eq!(report.files, 2, "{report:?}");
    assert_eq!(surveyed.files, report.files, "{surveyed:?}");
}

/// KT-2244 (round 6, NIT 11) — the `debug/` is listed once per pass.
#[cfg(unix)] // the Cargo output walk rewrites POSIX absolute paths through openat (KT-2244)
#[test]
fn the_debug_is_listed_once() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("t");
    let debug = target.join("debug");
    for i in 0..5 {
        write(&debug.join(format!("f{i}")), "x");
    }
    let exact = Limits {
        entries: 5,
        ..Limits::default()
    };
    survey_in(&opened(&debug), &target, exact).unwrap();
}

/// KT-2244: Windows keeps an existing Cargo tree intact, including a
/// dep-info file that names the old build directory and its fingerprint.
#[cfg(windows)]
#[test]
fn windows_neither_rewrites_nor_drops_a_seed_unit() {
    let seed = seed();
    let (source, dep_info) = unit_naming(&seed, "ui-1111", &seed.gone);
    let fingerprint = seed.debug.join(".fingerprint/ui-1111/lib-ui");
    write(&fingerprint, b"saved");
    let original = read(&dep_info);
    assert!(survey(&seed.debug, &seed.kept).unwrap().is_empty());
    assert!(relocate(&seed.debug, &seed.kept, Durability::Throwaway)
        .unwrap()
        .is_empty());
    assert_eq!(read(&source), embed(&seed.gone, "ui-1111"));
    assert_eq!(read(&dep_info), original);
    assert_eq!(read(&fingerprint), "saved");
}
