use super::*;

fn limits() -> AssetLimits {
    AssetLimits {
        file_mb: 1,
        scope_mb: 2,
        min_free_mb: 0,
        page_file_mb: 1,
        page_mb: 2,
        page_state_mb: 1,
    }
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn an_interrupted_or_refused_upload_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut cut = Incoming::open(dir.path(), limits()).unwrap();
    cut.write(b"half of a file").unwrap();
    drop(cut);
    let mut big = Incoming::open(dir.path(), limits()).unwrap();
    big.write(&vec![1u8; 999_999]).unwrap();
    let refused = big.write(&[1, 2]).unwrap_err();
    assert_eq!(
        refused.downcast_ref::<AssetRefusal>(),
        Some(&AssetRefusal::FileTooLarge { limit_mb: 1 })
    );
    drop(big);
    let empty = Incoming::open(dir.path(), limits()).unwrap().finish();
    assert_eq!(
        empty.unwrap_err().downcast_ref::<AssetRefusal>(),
        Some(&AssetRefusal::Empty)
    );
    assert!(names(&dir.path().join(INCOMING)).is_empty());
}

#[test]
fn a_disk_that_would_be_too_full_is_refused_before_a_byte_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let asked = AssetLimits {
        min_free_mb: u32::MAX,
        ..limits()
    };
    let refused = Incoming::open(dir.path(), asked).err().unwrap();
    assert!(matches!(
        refused.downcast_ref::<AssetRefusal>(),
        Some(AssetRefusal::DiskFull { .. })
    ));
    assert!(names(&dir.path().join(INCOMING)).is_empty());
}

#[test]
fn a_file_is_named_by_its_content_and_a_damaged_one_is_repaired() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = b"\x89PNG\r\n\x1a\nrest";
    let take = || Received::from_reader(dir.path(), limits(), &mut &bytes[..]).unwrap();
    let first = take();
    first.place().unwrap();
    let path = path_of(dir.path(), &first.sha256).unwrap();
    assert_eq!(first.recognised, Some("image/png"));
    drop(first);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    // Cut short, or damaged with its size unchanged.
    for damaged in [&b"cut"[..], b"\x89PNG\r\n\x1a\nresX"] {
        std::fs::write(&path, damaged).unwrap();
        let again = take();
        again.place().unwrap();
        // For another space: the bytes are in place already.
        again.place().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    assert!(names(&dir.path().join(INCOMING)).is_empty());
}

#[test]
fn a_hash_never_names_a_path_outside_the_library() {
    for bad in ["", "../../etc/passwd", &"A".repeat(64), &"0".repeat(63)] {
        assert!(path_of(Path::new("/x"), bad).is_err(), "{bad}");
    }
}

#[test]
fn what_a_browser_could_run_is_never_shown_in_place() {
    for (head, kind) in [
        (&b"<svg xmlns="[..], None),
        (b"<!DOCTYPE html>", None),
        (b"%PDF-1.7", Some("application/pdf")),
        (b"glTF\x02\0\0\0", Some("model/gltf-binary")),
        (b"\0\0\0\x20ftypisom", Some("video/mp4")),
        (b"RIFF\0\0\0\0WEBPVP8 ", Some("image/webp")),
        (b"\xff\xfb\x90\x00", Some("audio/mpeg")),
        (b"", None),
    ] {
        assert_eq!(recognise(head), kind);
    }
    for never in [
        "image/svg+xml",
        "text/html",
        "application/pdf",
        "application/octet-stream",
        "text/plain",
    ] {
        assert!(!shown_in_place(never), "{never}");
    }
    assert!(shown_in_place("image/png") && shown_in_place("video/mp4"));
}
