use super::*;
use base64::Engine as _;

fn picture(size: usize, fill: u8) -> String {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(size, fill);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn a_heavy_page_is_split_once_and_its_old_revision_stays() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("assets");
    let limits = AssetLimits {
        min_free_mb: 0,
        ..Default::default()
    };
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let shown = format!("data:image/png;base64,{}", picture(20_000, 1));
    let html = format!("<img src=\"{shown}\">");
    conn.execute_batch(&format!(
        "INSERT INTO live_pages (id, title, slug, current_revision_id, created_at, updated_at)
           VALUES ('page', 'P', 'p', 'r1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
         INSERT INTO live_page_revisions (id, page_id, revision, html, created_at)
           VALUES ('r1', 'page', 1, '{html}', '2026-01-01T00:00:00Z');
         INSERT INTO live_page_datasets (id, page_id, name, kind, current_json, updated_at)
           VALUES ('d1', 'page', 'tracks', 'snapshot',
             '{{\"cover\":\"{shown}\",\"audio_b64\":\"{}\",\"note\":\"kept\"}}', '2026-01-01T00:00:00Z');",
        picture(9_000, 2)
    ))
    .unwrap();
    let split = |seen: Option<&str>, limits, apply, data| {
        split_page(&conn, &root, limits, "p", seen, None, Mode { apply, data })
    };
    let run = |seen: &str, data| split(Some(seen), limits, true, data);

    let seen = split(None, limits, false, false).unwrap();
    assert!(seen.revision.is_none());
    assert_eq!(seen.files.len(), 1);
    assert_eq!(seen.html_before, html.len() as u64);
    let data = &seen.datasets[0];
    assert_eq!((data.name.as_str(), data.files), ("tracks", 1));
    assert_eq!(data.raw_base64_bytes, 12_000, "said, not moved");
    assert!(
        !root.exists()
            || crate::core::asset_store::old_files(&root, std::time::Duration::ZERO).is_empty()
    );

    // Room for the picture of the page, not for the one of its data: nothing stays.
    let rows = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    let tight = AssetLimits {
        file_mb: 0,
        ..limits
    };
    assert!(split(Some(&seen.seen), tight, true, true).is_err());
    assert_eq!((rows("assets"), rows("live_page_revisions")), (0, 1));
    let full = AssetLimits {
        page_mb: 0,
        ..limits
    };
    assert!(split(Some(&seen.seen), full, true, true).is_err());
    assert_eq!((rows("assets"), rows("live_page_revisions")), (0, 1));
    assert!(split(None, limits, true, true).is_err(), "looked at first");
    assert!(run("r1:7", true).is_err(), "the data changed since");

    let done = run(&seen.seen, true).unwrap();
    assert_eq!(done.html_after, seen.html_after);
    assert_eq!(done.datasets[0].bytes_after, seen.datasets[0].bytes_after);
    let revision = done.revision.unwrap();
    assert_eq!(revision.revision, 2);
    assert_eq!(revision.files[0].path, seen.files[0].path);
    let detail = crate::db::live_pages::get_live_page(&conn, "page")
        .unwrap()
        .unwrap();
    let current = detail.datasets[0].dataset.current.clone().unwrap();
    let id = current["cover"]
        .as_str()
        .unwrap()
        .strip_prefix("kronn-asset:")
        .unwrap();
    assert!(crate::db::assets::get(&conn, id).unwrap().is_some());
    assert_eq!(current["note"], "kept");
    assert_eq!(detail.page.data_revision, 1);
    let old = crate::db::live_pages::get_live_page_revision(&conn, "page", "r1")
        .unwrap()
        .unwrap();
    assert_eq!(old.html, html);

    // Nothing is left to move, and a stale look is refused.
    let look = || split(None, limits, false, false).unwrap();
    let again = run(&look().seen, true).unwrap();
    assert!(again.revision.is_none() && again.files.is_empty());
    crate::db::live_pages::update_live_page_html(&conn, "page", &html, None).unwrap();
    let heavy = format!("{{\"cover\":\"{shown}\"}}");
    conn.execute("UPDATE live_page_datasets SET current_json = ?1", [&heavy])
        .unwrap();
    let html_only = run(&look().seen, false).unwrap();
    assert!(html_only.revision.is_some() && html_only.datasets.is_empty());
    let data = "SELECT current_json FROM live_page_datasets";
    let kept: String = conn.query_row(data, [], |row| row.get(0)).unwrap();
    assert_eq!(kept, heavy, "the data moves only when asked");
    let stale = run(&seen.seen, false).unwrap_err();
    assert!(stale.is::<crate::db::live_pages::HtmlRevisionConflict>());
}
