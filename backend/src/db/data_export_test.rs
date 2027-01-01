use super::*;
use serde_json::json;

fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO live_pages (id, title, slug, current_revision_id, created_at, updated_at)
         VALUES ('p', 'Board', 'board', 'r', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
         INSERT INTO live_page_datasets (id, page_id, name, kind, current_json, max_points, updated_at)
         VALUES ('d', 'p', 'sales', 'snapshot', '{\"clients\": {\"Acme\": 3}}', 10, '2026-01-01T00:00:00Z');",
    )
    .unwrap();
    conn
}

fn choice(values: bool, maps: &[&str]) -> ExportDataChoice {
    ExportDataChoice {
        page_id: "p".into(),
        dataset: "sales".into(),
        values,
        maps: maps.iter().map(|path| (*path).to_owned()).collect(),
    }
}

fn bundle(export: &DatasetExport) -> Value {
    json!({"artifact": {"id": "p", "title": "Board", "datasets": [{"name": "sales",
        "kind": "snapshot", "schema": export.schema, "has_current": export.current.is_some(),
        "points": []}]}})
}

#[test]
fn nothing_read_in_the_values_leaves_unless_a_person_sees_it() {
    let conn = conn();
    let blind = read(&conn, "p", "sales", None).unwrap();
    assert!(blind.schema.is_none() && blind.current.is_none());
    let seen = read(&conn, "p", "sales", Some(&[])).unwrap();
    assert!(seen.schema.as_ref().unwrap().to_string().contains("Acme"));
    assert!(seen.current.is_none());
    let row = offered(&conn, &bundle(&seen)).unwrap().remove(0);
    assert!(row.filled && !row.values && !row.declared);
    assert!(row.fields.iter().any(|field| field.path == "clients/Acme"));
    let map = read(&conn, "p", "sales", Some(&[choice(true, &["clients"])])).unwrap();
    assert!(!map.schema.as_ref().unwrap().to_string().contains("Acme"));
    assert_eq!(map.current.unwrap()["clients"]["Acme"], 3);
}

#[test]
fn a_format_is_kept_once_accepted_and_only_the_one_that_was_shown() {
    let conn = conn();
    let chosen = choice(false, &["clients"]);
    let shown = read(&conn, "p", "sales", Some(std::slice::from_ref(&chosen))).unwrap();
    let seen = offered(&conn, &bundle(&shown)).unwrap().remove(0).seen;
    let declared = || read(&conn, "p", "sales", None).unwrap().schema;
    conn.execute(
        "UPDATE live_page_datasets SET current_json = '{\"other\": 1}'",
        [],
    )
    .unwrap();
    assert!(!accept(&conn, &chosen, &seen).unwrap());
    assert!(declared().is_none());
    // Another client: the same format, since none of them is in it.
    conn.execute(
        "UPDATE live_page_datasets SET current_json = '{\"clients\": {\"Globex\": 4}}'",
        [],
    )
    .unwrap();
    assert!(accept(&conn, &chosen, &seen).unwrap());
    assert_eq!(declared(), shown.schema);
    assert!(!accept(&conn, &chosen, &seen).unwrap());
}
