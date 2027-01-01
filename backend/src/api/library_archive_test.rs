use super::*;
use crate::db::assets::{self, NewAsset, Origin};
use crate::db::Database;
use crate::models::AssetSourceKind;
use std::io::Cursor;

const LIMITS: AssetLimits = AssetLimits {
    file_mb: 250,
    scope_mb: 5000,
    min_free_mb: 0,
    page_file_mb: 50,
    page_mb: 200,
    page_state_mb: 1,
};

/// A library with one picture in a project and in General, and another in General.
async fn library(root: &Path) -> Vec<Asset> {
    let db = Database::open_in_memory().expect("database");
    let root = root.to_path_buf();
    db.with_conn(move |conn| {
        let now = chrono::Utc::now();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p1', 'P1', '/tmp/p1', '2026-01-01', '2026-01-01')",
            [],
        )?;
        for (name, bytes) in [("a.png", &b"\x89PNG\r\n\x1a\nA"[..]), ("b.txt", b"words")] {
            let received = Received::from_reader(&root, LIMITS, &mut &bytes[..])?;
            let new = NewAsset {
                project_id: None,
                name: name.into(),
                declared_type: Some("text/plain".into()),
                tags: vec!["kept".into()],
                creator: "user".into(),
                origin: Origin {
                    prompt: Some("a wall".into()),
                    ..Origin::new(AssetSourceKind::MediaJob, "job-1")
                },
            };
            let added = assets::add(conn, &received, &new, now)?;
            if name == "a.png" {
                assets::copy_to(conn, &added.asset.id, Some("p1"), "user", LIMITS, now)?;
            }
        }
        assets::all(conn)
    })
    .await
    .expect("library")
}

fn archive(root: &Path, assets: Vec<Asset>) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    LibraryExport::new(root, assets)
        .write(root, &mut zip)
        .expect("written");
    zip.finish().expect("finished");
    out.into_inner()
}

fn read_back(bytes: &[u8], root: &Path) -> Result<LibraryImport, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("zip");
    read(&mut archive, root, LIMITS)
}

fn left_waiting(root: &Path) -> usize {
    std::fs::read_dir(root.join(".incoming")).map_or(0, |dir| dir.count())
}

#[tokio::test]
async fn a_library_comes_back_whole_in_another_kronn() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let sent = library(from.path()).await;
    assert_eq!(sent.len(), 3);
    let bytes = archive(from.path(), sent.clone());
    let entries = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap().len();
    assert_eq!(entries, 3, "one manifest, and each content once");

    let import = read_back(&bytes, to.path()).expect("read");
    let db = Database::open_in_memory().expect("database");
    let (once, twice) = db
        .with_conn(move |conn| {
            // p1 does not exist here: its file joins its twin in General.
            assets::restore(conn, &import.assets, &import.files)?;
            let once = assets::all(conn)?;
            assets::restore(conn, &import.assets, &import.files)?;
            Ok((once, assets::all(conn)?))
        })
        .await
        .expect("restored");
    assert_eq!(once.len(), 2);
    assert_eq!(serde_json::json!(once), serde_json::json!(twice));
    for asset in &once {
        assert!(asset_store::path_of(to.path(), &asset.sha256)
            .unwrap()
            .is_file());
        let original = sent.iter().find(|a| a.id == asset.id).expect("same id");
        assert_eq!(original.created_at, asset.created_at);
        assert_eq!(asset.tags, ["kept"]);
        let prompts: Vec<_> = asset
            .sources
            .iter()
            .filter_map(|s| s.prompt.as_deref())
            .collect();
        assert_eq!(prompts, ["a wall"]);
    }
    assert_eq!(left_waiting(to.path()), 0);
}

#[tokio::test]
async fn a_damaged_or_incomplete_archive_is_refused_before_anything_changes() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let sent = library(from.path()).await;
    let bytes = archive(from.path(), sent.clone());

    // One byte of the stored picture changed: the archive's own checksum or the hash says so.
    let at = bytes.windows(4).position(|w| w == b"\x89PNG").unwrap();
    let mut damaged = bytes.clone();
    damaged[at + 8] ^= 1;
    assert!(read_back(&damaged, to.path()).is_err());

    let rewrite = |change: &dyn Fn(&mut serde_json::Value), keep_files: bool| {
        let mut manifest = serde_json::json!({ "version": 1, "assets": sent });
        change(&mut manifest);
        let mut out = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(MANIFEST, options).unwrap();
        zip.write_all(manifest.to_string().as_bytes()).unwrap();
        for asset in sent.iter().filter(|a| keep_files && a.project_id.is_none()) {
            zip.start_file(format!("{PREFIX}{}", asset.sha256), options)
                .unwrap();
            let path = asset_store::path_of(from.path(), &asset.sha256).unwrap();
            zip.write_all(&std::fs::read(path).unwrap()).unwrap();
        }
        zip.finish().unwrap();
        read_back(&out.into_inner(), to.path()).map(|_| ())
    };
    assert_eq!(rewrite(&|_| {}, true), Ok(()));
    let missing = rewrite(&|_| {}, false).unwrap_err();
    assert!(missing.contains("lacks a file"), "{missing}");
    let newer = rewrite(&|m| m["version"] = 2.into(), true).unwrap_err();
    assert!(newer.contains("newer Kronn"), "{newer}");
    let sizes = |size: u64| {
        move |m: &mut serde_json::Value| {
            for asset in m["assets"].as_array_mut().unwrap() {
                asset["size"] = size.into();
            }
        }
    };
    assert!(rewrite(&sizes(2), true).unwrap_err().contains("damaged"));
    // More than any disk holds: refused before a byte is read.
    let huge = rewrite(&sizes(u64::MAX / 4), true).unwrap_err();
    assert!(huge.contains("the disk would keep less"), "{huge}");
    assert_eq!(left_waiting(to.path()), 0);
}

#[tokio::test]
async fn a_file_damaged_on_this_disk_stays_out_of_the_archive_and_a_good_one_repairs_it() {
    let from = tempfile::tempdir().unwrap();
    let sent = library(from.path()).await;
    let good = archive(from.path(), sent.clone());
    let picture = sent.iter().find(|a| a.name == "a.png").unwrap();
    let path = asset_store::path_of(from.path(), &picture.sha256).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let mut damaged = bytes.clone();
    damaged[8] ^= 1;
    std::fs::write(&path, &damaged).unwrap();

    let export = LibraryExport::new(from.path(), sent.clone());
    assert_eq!(export.missing, 2, "its row in the project and in General");
    let without = read_back(&archive(from.path(), sent), from.path()).expect("still readable");
    assert_eq!(without.assets.len(), 1);

    let import = read_back(&good, from.path()).expect("read");
    let db = Database::open_in_memory().expect("database");
    db.with_conn(move |conn| assets::restore(conn, &import.assets, &import.files))
        .await
        .expect("restored");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn an_archive_without_a_library_leaves_it_alone() {
    let to = tempfile::tempdir().unwrap();
    let mut out = Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    zip.start_file("data.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();
    let import = read_back(&out.into_inner(), to.path()).expect("older archive");
    assert!(import.assets.is_empty() && import.files.is_empty());
}
