use super::*;
use crate::db::migrations::{run, run_through};
use crate::models::{GraphDefinition, GraphOutput};

fn version(name: &str) -> SavedGraph {
    SavedGraph {
        name: name.into(),
        description: String::new(),
        needs: String::new(),
        definition: GraphDefinition {
            graph: serde_json::json!({"1": {"class_type": "SaveGLB", "inputs": {}}}),
            inputs: vec![],
            outputs: vec![GraphOutput {
                name: "result".into(),
                node: "1".into(),
                kind: MediaModality::File,
                default: true,
            }],
            endpoint: None,
            timeout_secs: 60,
        },
    }
}

#[test]
fn a_generation_running_during_the_update_goes_on_and_a_file_can_be_made() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    run_through(&conn, "350_audit_requested_model").unwrap();
    let insert = |id: &str, modality: &str| {
        conn.execute(
            "INSERT INTO media_jobs(id, modality, status, connection_id, model, prompt,
                 provider_job_id, scheduled_at, deadline_at, created_at, updated_at)
             VALUES (?1, ?2, 'running', 'local:comfyui', 'model', 'a wall', 'run-1',
                 '2026-12-31T05:00:00+00:00', '2026-12-31T06:00:00+00:00', '2026-12-31T05:00:00+00:00',
                 '2026-12-31T05:00:00+00:00')",
            [id, modality],
        )
    };
    insert("before", "image").unwrap();
    assert!(insert("too-early", "file").is_err());

    run(&conn).unwrap();

    let kept: (String, String, String) = conn
        .query_row(
            "SELECT modality, status, provider_job_id FROM media_jobs WHERE id = 'before'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(kept, ("image".into(), "running".into(), "run-1".into()));
    insert("mesh", "file").unwrap();
    assert!(insert("sound", "audio").is_err());
}

#[test]
fn a_backup_approves_nothing_and_replaces_nothing() {
    let source = Connection::open_in_memory().unwrap();
    run(&source).unwrap();
    let origin = Origin {
        by: "a person".into(),
        ..Origin::default()
    };
    let now = Utc::now();
    for id in ["mesh", "sound"] {
        save_draft(&source, id, &version(id), &origin, now).unwrap();
        assert!(approve(&source, id, &version(id), "digest", now).unwrap());
    }
    save_draft(&source, "sound", &version("changed"), &origin, now).unwrap();
    let archived = exported(&source).unwrap();
    assert_eq!(archived[1].version.name, "sound", "the one that ran");
    assert_eq!(archived[1].change.as_ref().unwrap().name, "changed");

    let target = Connection::open_in_memory().unwrap();
    run(&target).unwrap();
    save_draft(&target, "mesh", &version("mine"), &origin, now).unwrap();
    import(&target, &archived, now).unwrap();
    let mesh = get(&target, "mesh").unwrap().unwrap();
    assert_eq!(mesh.draft.unwrap().name, "mine");
    let sound = get(&target, "sound").unwrap().unwrap();
    assert_eq!(sound.draft.unwrap().name, "sound");
    assert!(sound.approved.is_none());
    let change = get(&target, "sound-draft").unwrap().unwrap();
    assert_eq!(change.draft.unwrap().name, "changed");
    assert!(change.approved.is_none());

    import(&target, &archived, now).unwrap();
    assert_eq!(list(&target).unwrap().len(), 3, "read twice, added once");
}
