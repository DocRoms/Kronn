use serde_json::{json, Value};

use super::bundle_folder::{manifests, outermost, pack, unpack, Files};

const SUIVI: &str = "suivi/kronn-artifact.json";

fn exec_workflow(id: &str, code: &str) -> Value {
    json!({"id": id, "name": "Collecte", "steps": [
        {"name": "Lire", "exec_command": "python3", "exec_args": ["-u", "-c", code]},
        {"name": "Résumer", "prompt_template": "Résumez {{steps.lire.data}}"},
    ], "on_failure": []})
}

fn artifact() -> Value {
    json!({
        "kind": "kronn.artifact", "version": 3, "exported_at": "2027-01-01T10:00:00Z",
        "artifact": {
            "id": "p1", "slug": "suivi", "title": "Suivi", "html": "<h1>Suivi</h1>\n",
            "files": [
                {"path": "css/a.css", "base64": "YXtjb2xvcjpyZWR9Cg=="},
                {"path": "artifact.json", "base64": "e30="},
                {"path": "img/a.png", "base64": "iVBORw0KGgoA"},
            ],
            "datasets": [
                {"name": "État", "has_current": true, "current": {"file": "x"}, "schema": {"type": "object"}, "points": []},
                {"name": "etat", "has_current": false, "current": null, "schema": null, "points": [{"payload": 1}]},
            ],
        },
        "referenced_artifacts": [{"id": "p2", "slug": "suivi", "html": "<p>", "datasets": []}],
        "referenced_workflows": [exec_workflow("w1", "print(1)\n"), exec_workflow("w2", "print(2)\n")],
        "referenced_quick_prompts": [{"id": "q1", "name": "Relire", "prompt_template": "Relis"}],
        "referenced_quick_execs": [
            {"id": "e1", "name": "Date", "command": "sh", "args": ["-c", "date"]},
            {"id": "e2", "name": "con", "command": "git", "args": ["log"]},
        ],
        "referenced_skills": [{"id": "custom-a", "name": "A", "sha256": "0", "content": "# A"}],
        "redacted_fields": [],
    })
}

/// What a folder leaves out comes back as this.
fn comparable(mut bundle: Value) -> Value {
    for (_, value) in bundle.as_object_mut().unwrap().iter_mut() {
        for object in value.as_array_mut().into_iter().flatten() {
            let object = object.as_object_mut().unwrap();
            for field in [
                "created_at",
                "updated_at",
                "pinned",
                "project_id",
                "project_scope",
                "enabled",
            ] {
                object.remove(field);
            }
        }
    }
    bundle.as_object_mut().unwrap().remove("exported_at");
    bundle
}

#[test]
fn an_export_becomes_files_and_comes_back() {
    let (root, files) = pack(artifact()).unwrap();
    assert_eq!(root, "suivi");
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "suivi/artifact.json",
            "suivi/artifacts/suivi/artifact.json",
            "suivi/artifacts/suivi/page/index.html",
            "suivi/data/etat-2.json",
            "suivi/data/etat-2.points.json",
            "suivi/data/etat-2.schema.json",
            "suivi/data/etat.json",
            "suivi/data/etat.schema.json",
            "suivi/kronn-artifact.json",
            "suivi/page/artifact.json",
            "suivi/page/css/a.css",
            "suivi/page/img/a.png",
            "suivi/page/index.html",
            "suivi/quick-execs/date/exec.json",
            "suivi/quick-execs/date/script.sh",
            "suivi/quick-execs/step-con/exec.json",
            "suivi/quick-prompts/relire/prompt.json",
            "suivi/quick-prompts/relire/prompt.md",
            "suivi/skills/a/SKILL.md",
            "suivi/skills/a/skill.json",
            "suivi/workflows/collecte-2/prompts/resumer.md",
            "suivi/workflows/collecte-2/scripts/lire.py",
            "suivi/workflows/collecte-2/workflow.json",
            "suivi/workflows/collecte/prompts/resumer.md",
            "suivi/workflows/collecte/scripts/lire.py",
            "suivi/workflows/collecte/workflow.json",
        ]
    );
    for (path, bytes) in files.iter().filter(|(path, _)| path.ends_with(".json")) {
        let text = String::from_utf8_lossy(bytes);
        for content in ["<h1>", "print(", "Résumez {{", "Relis"] {
            assert!(!text.contains(content), "{path} holds {content}");
        }
    }
    assert_eq!(manifests(&files), [SUIVI]);
    let back = unpack(&files, SUIVI).unwrap();
    assert_eq!(comparable(back.clone()), comparable(artifact()));
    assert_eq!(pack(back).unwrap().1, files, "the same bytes again");
}

#[test]
fn a_workflow_export_has_the_same_shape() {
    let export = json!({"kind": "kronn.workflow", "version": 4, "exported_at": "x",
        "workflow": exec_workflow("w", "print(1)"), "referenced_workflows": [exec_workflow("c", "1")]});
    let (root, files) = pack(export).unwrap();
    assert_eq!(root, "collecte");
    let back = unpack(&files, "collecte/kronn-workflow.json").unwrap();
    assert_eq!(back["workflow"]["steps"][0]["exec_args"][2], "print(1)");
    assert_eq!(back["workflow"]["enabled"], false);
    assert_eq!(back["referenced_workflows"][0]["id"], "c");
}

/// Git may check a text out with CRLF; a picture is never touched.
#[test]
fn line_ends_are_no_change() {
    let (_, files) = pack(artifact()).unwrap();
    let crlf: Files = files
        .iter()
        .map(|(path, bytes)| match std::str::from_utf8(bytes) {
            Ok(text) => (path.clone(), text.replace('\n', "\r\n").into_bytes()),
            Err(_) => (path.clone(), bytes.clone()),
        })
        .collect();
    assert_ne!(crlf, files);
    assert_eq!(
        unpack(&crlf, SUIVI).unwrap(),
        unpack(&files, SUIVI).unwrap()
    );
    let mut picture = artifact();
    picture["artifact"]["files"][2]["base64"] = json!("AA0KAA==");
    let (_, files) = pack(picture).unwrap();
    let back = unpack(&files, SUIVI).unwrap();
    assert_eq!(back["artifact"]["files"][2]["base64"], "AA0KAA==");
}

#[test]
fn a_folder_that_lacks_a_file_or_points_outside_is_refused_by_name() {
    let (_, files) = pack(artifact()).unwrap();
    for lost in [
        "suivi/page/css/a.css",
        "suivi/workflows/collecte/scripts/lire.py",
        "suivi/skills/a/SKILL.md",
    ] {
        let mut files = files.clone();
        files.remove(lost);
        let error = format!("{:#}", unpack(&files, SUIVI).unwrap_err());
        assert!(error.contains(lost.rsplit('/').next().unwrap()), "{error}");
    }
    let mut outside = files.clone();
    let manifest = String::from_utf8(files[SUIVI].clone()).unwrap();
    let manifest = manifest.replace("skills/a\"", "../skills/a\"");
    outside.insert(SUIVI.into(), manifest.into_bytes());
    assert!(unpack(&outside, SUIVI).is_err());
}

/// Few bytes that would become many once read.
#[test]
fn an_export_that_names_one_large_file_many_times_is_refused() {
    let large = "x".repeat(20 * 1024 * 1024);
    let (_, mut files) = pack(json!({
        "kind": "kronn.workflow", "version": 4,
        "workflow": {"id": "w", "name": "W", "steps": [{"name": "a", "prompt_template": large}]},
    }))
    .unwrap();
    let manifest = manifests(&files)[0].to_string();
    assert!(unpack(&files, &manifest).is_ok());
    let definition = "w/workflow.json";
    let mut value: Value = serde_json::from_slice(&files[definition]).unwrap();
    let step = value["steps"][0].clone();
    value["steps"] = vec![step; 12].into();
    files.insert(definition.into(), serde_json::to_vec(&value).unwrap());
    let error = format!("{:#}", unpack(&files, &manifest).unwrap_err());
    assert!(error.contains("too many times"), "{error}");
}

/// A page may hold a file named like a manifest.
#[test]
fn what_an_export_holds_is_not_another_export() {
    let paths = [
        "b/kronn-workflow.json",
        "suivi/data/kronn-workflow.json",
        "suivi/kronn-artifact.json",
        "suivi/page/js/kronn-artifact.json",
        "suivi-2/kronn-artifact.json",
        "x/artifact.json",
    ];
    let found = outermost(paths.into_iter());
    assert_eq!(found, [paths[0], paths[2], paths[4]]);
    let flat = ["kronn-workflow.json", "scripts/kronn-workflow.json"];
    assert_eq!(outermost(flat.into_iter()), ["kronn-workflow.json"]);
}

/// KT-1820 — without values, a folder still says what to fill, and filling it by hand works.
#[test]
fn a_dataset_without_values_leaves_an_empty_file_to_fill() {
    let mut export = artifact();
    export["artifact"]["datasets"] = json!([
        {"name": "rows", "kind": "collection", "has_current": false, "current": null, "schema": null, "points": []},
        {"name": "days", "kind": "time_series", "has_current": false, "current": null, "schema": null, "points": []},
        {"name": "total", "kind": "snapshot", "has_current": true, "current": null, "schema": null, "points": []}]);
    let (_, mut files) = pack(export.clone()).unwrap();
    let text = |files: &Files, path: &str| {
        String::from_utf8_lossy(&files[&format!("suivi/data/{path}")])
            .trim()
            .to_owned()
    };
    assert_eq!(text(&files, "rows.json"), "[]");
    assert_eq!(text(&files, "days.points.json"), "[]");
    assert_eq!(text(&files, "total.json"), "null");
    assert!(text(&files, "rows.schema.json").contains("$comment"));
    let back = unpack(&files, SUIVI).unwrap();
    assert_eq!(back["artifact"]["datasets"], export["artifact"]["datasets"]);
    files.insert("suivi/data/rows.json".into(), b"[{\"id\": 1}]".to_vec());
    let rows = unpack(&files, SUIVI).unwrap()["artifact"]["datasets"][0].clone();
    assert_eq!(
        (&rows["has_current"], &rows["current"]),
        (&json!(true), &json!([{"id": 1}]))
    );
}
