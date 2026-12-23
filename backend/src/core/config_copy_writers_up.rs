//! Copy writers that also depend on migrations and credential rotation.
use crate::core::config_copies::{fixtures::*, *};
use crate::core::crypto;
use crate::core::keyvault::{self, KeyVault, SidecarFile};
use crate::db::migrations::{backup_config_sealed, rotate_config_backup};
use std::path::Path;

/// KT-1528 — the migration snapshot is encrypted whole: each credential shape
/// a name list would miss leaves no clear value in any file of the directory
/// (the temp files included), and the copy still restores the file exactly.
#[test]
fn the_migration_snapshot_leaves_no_clear_value_for_any_credential_shape() {
    for text in [LEAKY, BROKEN] {
        let (dir, key) = dir_with_key();
        std::fs::write(dir.path().join("config.toml"), text).unwrap();
        backup_config_sealed(dir.path()).unwrap();
        // Run again, as every start with a pending migration does.
        backup_config_sealed(dir.path()).unwrap();

        let leaks = files_holding(dir.path(), NEEDLES, &["config.toml"]);
        assert!(leaks.is_empty(), "clear values in {leaks:?}");
        let backup = dir.path().join("config.toml.backup.enc");
        assert_eq!(open_sealed(&backup, &[key]).unwrap(), text);
        assert!(!dir.path().join("config.toml.backup").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Idempotent: the same file is not copied again.
        assert_eq!(copies(dir.path()).len(), 1);
    }
}

/// An older snapshot with other content is kept (a rotation), sealed too.
#[test]
fn a_changed_config_rotates_the_older_snapshot_and_both_are_sealed() {
    let (dir, key) = dir_with_key();
    std::fs::write(dir.path().join("config.toml"), LEAKY).unwrap();
    backup_config_sealed(dir.path()).unwrap();
    let changed = LEAKY.replace("language = \"fr\"", "language = \"en\"");
    std::fs::write(dir.path().join("config.toml"), &changed).unwrap();
    backup_config_sealed(dir.path()).unwrap();

    let all = copies(dir.path());
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all.iter().all(|c| c.sealed && c.kind == Kind::Backup));
    let texts: Vec<String> = all
        .iter()
        .map(|c| open_sealed(&c.path, std::slice::from_ref(&key)).unwrap())
        .collect();
    assert!(texts.contains(&LEAKY.to_string()) && texts.contains(&changed));
    assert!(files_holding(dir.path(), NEEDLES, &["config.toml"]).is_empty());

    // A reset sets the current one aside too.
    rotate_config_backup(dir.path()).unwrap();
    assert!(!dir.path().join("config.toml.backup.enc").exists());
    assert_eq!(copies(dir.path()).len(), 2);
}

/// With no key to encrypt under, no copy is written, rather than a clear one.
#[test]
fn without_a_key_no_snapshot_is_written() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), LEAKY).unwrap();
    assert!(backup_config_sealed(dir.path()).is_err());
    assert_eq!(names(dir.path()), ["config.toml"]);
    // No config.toml: nothing to copy, not an error.
    let empty = tempfile::tempdir().unwrap();
    backup_config_sealed(empty.path()).unwrap();
}

/// A key change (a retirement, a restore) moves every sealed copy under the
/// new key, so none is stranded under a key that is gone.
#[test]
fn sealed_copies_follow_a_key_change() {
    let (dir, old) = dir_with_key();
    let new = crypto::generate_secret();
    let names = [
        "config.toml.backup.enc",
        "config.toml.backup.20261005T000000Z.enc",
        "config.toml.corrupt.20261005T000000Z.enc",
        "config.toml.retired-key.20261005T000000Z.enc",
    ];
    for name in names {
        write_sealed(dir.path(), &dir.path().join(name), LEAKY, &old).unwrap();
    }
    assert!(crate::core::credential_store::reencrypt_backup(dir.path(), &old, &new).unwrap());
    for name in names {
        let path = dir.path().join(name);
        assert_eq!(
            open_sealed(&path, std::slice::from_ref(&new)).unwrap(),
            LEAKY
        );
        assert!(
            open_sealed(&path, std::slice::from_ref(&old)).is_err(),
            "{name}"
        );
    }

    // A retirement that stopped half-way is finished at the next start.
    let stranded = dir.path().join("config.toml.backup.1.enc");
    write_sealed(dir.path(), &stranded, LEAKY, &old).unwrap();
    let candidates = vec![(old.clone(), "sidecar")];
    assert!(
        crate::core::credential_store::reencrypt_backup_to(dir.path(), &candidates, &new).unwrap()
    );
    assert_eq!(open_sealed(&stranded, &[new]).unwrap(), LEAKY);
}

/// KT-1528 — every writer of a copy of config.toml, listed, run on a file
/// holding every credential shape: no file of the data directory but
/// config.toml holds a clear value afterwards, the temp files included.
///
/// Writers: `backup_config_sealed` (`config.toml.backup.enc`), its rotation and
/// `rotate_config_backup` (a reset), `protect_clear_copies` (the conversion at
/// start of what 0.15.x wrote, and the cut down without a key),
/// `set_aside_content` (`config.toml.corrupt.<ts>[.enc]`, called by
/// `config::load`), `keystore::set_aside_retired_key`
/// (`config.toml.retired-key.<ts>.enc`), `credential_store::reencrypt_backup`
/// (a key change), and the two files that were already encrypted
/// (`config.toml.pre-credential-store.enc`, `config.toml.preserved.enc`). The
/// data export serialises the typed config, not the file. Each one has its own
/// test in its module; this one runs them side by side.
#[test]
fn no_writer_of_a_config_copy_leaves_a_clear_value() {
    let (dir, key) = dir_with_key();
    let d = dir.path();
    std::fs::write(d.join("config.toml"), LEAKY).unwrap();
    // What 0.15.x left, in clear.
    std::fs::write(d.join("config.toml.backup"), BROKEN).unwrap();
    std::fs::write(d.join("config.toml.corrupt.20261001T000000Z"), LEAKY).unwrap();
    std::fs::write(d.join(".config.toml.backup.rotate.tmp"), LEAKY).unwrap();

    backup_config_sealed(d).unwrap();
    std::fs::write(d.join("config.toml"), format!("{LEAKY}# changed\n")).unwrap();
    backup_config_sealed(d).unwrap();
    rotate_config_backup(d).unwrap();
    set_aside_content(d, BROKEN.as_bytes(), Some(&key)).unwrap();
    set_aside_content(d, LEAKY.as_bytes(), None).unwrap();
    protect_clear_copies(d, Some(&key));
    let other = crypto::generate_secret();
    crate::core::credential_store::reencrypt_backup(d, &key, &other).unwrap();
    crate::core::credential_store::reencrypt_backup(d, &other, &key).unwrap();

    let leaks = files_holding(d, NEEDLES, &["config.toml"]);
    assert!(leaks.is_empty(), "clear values in {leaks:?}");
    assert!(
        names(d).iter().all(|n| n == "config.toml"
            || n == "encryption_key"
            || n.ends_with(".enc")
            || classify(n).is_some_and(|(kind, _)| kind == Kind::Corrupt)),
        "{:?}",
        names(d)
    );
}

fn bytes_of(dir: &Path, names: &[&str]) -> Vec<Vec<u8>> {
    names
        .iter()
        .map(|n| std::fs::read(dir.join(n)).unwrap())
        .collect()
}

/// KT-1528 — a key store that cannot be read (locked keychain, I/O error) is
/// not "no key": every clear copy is left exactly as it is, so a transient lock
/// destroys neither a setting nor a key line. A store that reads and holds
/// nothing proves there is none: then the copies are cut down. Once a store
/// reads a key, the untouched copies are sealed whole.
#[test]
fn an_unreadable_key_store_leaves_every_copy_untouched_until_it_reads() {
    let dir = dir_with_unreadable_key_store();
    let d = dir.path();
    let k = crypto::generate_secret();
    let files = [
        (
            "config.toml.backup",
            format!("encryption_secret = \"{k}\"\n{LEAKY}"),
        ),
        ("config.toml.backup.20261001T000000Z", LEAKY.to_string()),
        ("config.toml.corrupt.20261001T000000Z", BROKEN.to_string()),
        (
            "config.toml.retired-key.20261001T000000Z",
            "encryption_secret = \"not-a-key\"\n".to_string(),
        ),
    ];
    for (name, text) in &files {
        std::fs::write(d.join(name), text).unwrap();
    }
    let names_in: Vec<&str> = files.iter().map(|(n, _)| *n).collect();
    let before = bytes_of(d, &names_in);

    let state = sealing(d, false);
    assert!(matches!(state, Sealing::Unavailable(_)), "{state:?}");
    let report = protect_copies(d, &state);
    assert_eq!((report.deferred, report.reduced, report.sealed), (4, 0, 0));
    // The migration's rotation path takes the same care.
    rotate_config_backup(d).unwrap();
    assert_eq!(bytes_of(d, &names_in), before);
    assert!(!d.join("config.toml.backup.enc").exists());

    // The same copies with a store that reads and holds nothing: proven absent.
    let bare = tempfile::tempdir().unwrap();
    for (name, text) in &files[..3] {
        std::fs::write(bare.path().join(name), text).unwrap();
    }
    assert_eq!(sealing(bare.path(), false), Sealing::Absent);
    let report = protect_copies(bare.path(), &Sealing::Absent);
    assert_eq!(report.reduced, 3, "{report:?}");
    assert!(files_holding(bare.path(), NEEDLES, &[]).is_empty());

    // The store reads again: the untouched copies are sealed whole.
    std::fs::remove_dir(d.join(keyvault::SIDECAR_FILENAME)).unwrap();
    let key = crypto::generate_secret();
    SidecarFile::in_dir(d).store(&key).unwrap();
    let report = protect_copies(d, &sealing(d, false));
    assert_eq!((report.sealed, report.deferred), (4, 0), "{report:?}");
    assert!(files_holding(d, NEEDLES, &[]).is_empty());
    for (name, text) in &files {
        let sealed = d.join(format!("{name}.enc"));
        assert_eq!(
            open_sealed(&sealed, std::slice::from_ref(&key)).unwrap(),
            *text
        );
    }
}

/// KT-1528 — a dangling `config.toml.backup.enc` link is neither skipped nor
/// replaced: the rotation refuses it, and so does the snapshot writer, which
/// would otherwise write over it.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_dangling_backup_link_is_refused_not_replaced() {
    let (dir, _key) = dir_with_key();
    let d = dir.path();
    std::fs::write(d.join("config.toml"), "language = \"fr\"\n").unwrap();
    let link = d.join("config.toml.backup.enc");
    std::os::unix::fs::symlink(d.join("nowhere"), &link).unwrap();
    assert!(!link.exists());

    let err = rotate_sealed_backup(d).unwrap_err();
    assert!(err.to_string().contains("symbolic link"), "{err}");
    let err = rotate_config_backup(d).unwrap_err();
    assert!(err.to_string().contains("symbolic link"), "{err}");
    let err = backup_config_sealed(d).unwrap_err();
    assert!(err.to_string().contains("symbolic link"), "{err}");

    assert_eq!(
        std::fs::read_link(&link).unwrap(),
        d.join("nowhere"),
        "the link is untouched"
    );
    assert!(
        names(d)
            .iter()
            .all(|n| !n.starts_with("config.toml.backup.2")),
        "no rotation was made of the link: {:?}",
        names(d)
    );
    assert!(!d.join("nowhere").exists());
}

/// KT-1528 — a link to a real file is refused as well, and its target is not
/// read as the snapshot nor rotated.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_backup_link_to_a_real_file_is_refused_too() {
    let (dir, _key) = dir_with_key();
    let d = dir.path();
    std::fs::write(d.join("config.toml"), "language = \"fr\"\n").unwrap();
    let real = d.join("elsewhere.enc");
    std::fs::write(&real, "not Kronn's").unwrap();
    let link = d.join("config.toml.backup.enc");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    assert!(rotate_sealed_backup(d).is_err());
    assert!(backup_config_sealed(d).is_err());
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "not Kronn's");
    assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
}
