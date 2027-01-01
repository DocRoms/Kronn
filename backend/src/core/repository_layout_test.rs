use serde_json::{json, Value};

use super::repository_layout::{base_of, files, files_as, main_path};
use super::repository_resources::{
    approval_hash, load_lock, publish, read_resource, render_artifact, render_quick_exec,
    render_workflow, RenderedRepositoryResource, RepositoryLockResource,
};

fn workflow(code: &str) -> RenderedRepositoryResource {
    let workflow = serde_json::from_value(json!({
        "id": "wf", "name": "Relève", "project_id": "p", "trigger": {"type": "Manual"},
        "steps": [
            {"id": "s1", "name": "Lire", "step_type": {"type": "Exec"}, "exec_command": "python3", "exec_args": ["-u", "-c", code]},
            {"id": "s2", "name": "Résumer", "prompt_template": "Résume\r\n{{steps.lire.data}}"},
        ],
        "actions": [], "enabled": true, "safety": {"sandbox": false, "require_approval": false},
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z",
    }))
    .unwrap();
    render_workflow(&workflow, "releve").unwrap()
}

fn artifact() -> RenderedRepositoryResource {
    let page = serde_json::from_value(json!({
        "id": "p1", "slug": "suivi", "title": "Suivi", "html": "<h1>Suivi</h1>", "datasets": [],
        "files": [{"path": "css/a.css", "base64": "YXtjb2xvcjpyZWR9Cg=="}],
    }))
    .unwrap();
    render_artifact(&page, "2026-12-02T00:00:00Z".parse().unwrap(), "suivi").unwrap()
}

fn exec() -> RenderedRepositoryResource {
    let exec = serde_json::from_value(json!({
        "id": "e", "name": "Date", "icon": "terminal", "description": "", "command": "sh", "args": ["-c", "date"],
        "project_id": null, "timeout_secs": 60, "variables": [], "pinned": false, "output_format": "text",
        "created_at": "2026-12-01T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z",
    }))
    .unwrap();
    render_quick_exec(&exec, "date").unwrap()
}

fn git(root: &std::path::Path) {
    let done = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(root)
        .status();
    assert!(done.unwrap().success());
}

/// Written as files to review, read back as the same resource: its approval holds.
#[test]
fn a_published_resource_is_files_and_reads_back_as_itself() {
    for base in [
        "kronn/",
        "",
        "team/shared/",
        "old/workflows/releve/",
        "artifacts/suivi/",
    ] {
        for (rendered, expected) in [
            (workflow("print(1)"), "workflows/releve/scripts/lire.py"),
            (artifact(), "artifacts/suivi/page/css/a.css"),
            (exec(), "quick-execs/date/script.sh"),
        ] {
            let root = tempfile::tempdir().unwrap();
            git(root.path());
            let entry = publish(root.path(), "repo", rendered.clone(), base, false).unwrap();
            assert!(root.path().join(format!("{base}{expected}")).is_file());
            assert_eq!(base_of(&entry), Some(base));
            let (read, hash) = read_resource(root.path(), &entry).unwrap();
            assert_eq!(hash, entry.sha256);
            let text = |document: &Value| document.to_string().replace("\\r\\n", "\\n");
            assert_eq!(text(&read.resource), text(&rendered.document.resource));
            if !rendered.document.resource.to_string().contains("\\r\\n") {
                assert_eq!(approval_hash(&read), approval_hash(&rendered.document));
                assert_eq!(hash, rendered.hash);
            }
            assert!(!main_path(&entry).unwrap().contains("scripts/"));
        }
    }
}

/// An entry of before stays as it is until it is published, then leaves no file behind.
#[test]
fn a_one_file_entry_becomes_a_folder_when_it_is_published() {
    let root = tempfile::tempdir().unwrap();
    git(root.path());
    let rendered = exec();
    let entry = publish(root.path(), "repo", rendered.clone(), "kronn/", false).unwrap();
    let mut lock = load_lock(root.path()).unwrap().unwrap();
    for path in &entry.paths {
        std::fs::remove_file(root.path().join(path)).unwrap();
        lock.files.remove(path);
    }
    let (path, bytes) = rendered.files.iter().next().unwrap();
    let old = RepositoryLockResource {
        paths: vec![path.clone()],
        sha256: rendered.hash.clone(),
        ..entry.clone()
    };
    lock.files
        .insert(path.clone(), super::repository_resources::sha256(bytes));
    lock.resources = vec![old.clone()];
    std::fs::create_dir_all(root.path().join("kronn/quick-execs")).unwrap();
    std::fs::write(root.path().join(path), bytes).unwrap();
    std::fs::write(
        root.path().join("kronn/kronn.lock"),
        serde_json::to_vec(&lock).unwrap(),
    )
    .unwrap();

    assert_eq!(read_resource(root.path(), &old).unwrap().1, rendered.hash);
    assert_eq!(files_as(&rendered, &old).unwrap(), *rendered.files);

    let new = publish(root.path(), "repo", rendered.clone(), "elsewhere/", false).unwrap();
    assert!(!root.path().join(path).exists());
    assert_eq!(base_of(&new), Some("kronn/"), "it stays where it is");
    assert_eq!(new.sha256, rendered.hash);
}

/// Git may check the files out with CRLF.
#[test]
fn line_ends_change_neither_the_resource_nor_the_right_to_replace_it() {
    let root = tempfile::tempdir().unwrap();
    git(root.path());
    let entry = publish(root.path(), "repo", workflow("a\nb"), "kronn/", false).unwrap();
    for path in entry.paths.iter().chain([&"kronn/INDEX.md".to_string()]) {
        let path = root.path().join(path);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace('\n', "\r\n")).unwrap();
    }
    assert_eq!(read_resource(root.path(), &entry).unwrap().1, entry.sha256);
    publish(root.path(), "repo", workflow("a\nc"), "kronn/", false).unwrap();
    std::fs::write(
        root.path().join("kronn/workflows/releve/scripts/lire.py"),
        "x",
    )
    .unwrap();
    assert!(publish(root.path(), "repo", workflow("d"), "kronn/", false).is_err());
}

#[test]
fn a_folder_that_lacks_a_file_is_refused_by_its_name() {
    let root = tempfile::tempdir().unwrap();
    git(root.path());
    let rendered = workflow("print(1)");
    let mut entry = publish(root.path(), "repo", rendered.clone(), "kronn/", false).unwrap();
    entry.paths.retain(|path| !path.ends_with("lire.py"));
    let error = read_resource(root.path(), &entry).unwrap_err();
    assert!(error.contains("lire.py"), "{error}");
    let all = files(&rendered, "kronn/").unwrap();
    assert!(all
        .keys()
        .all(|path| path.starts_with("kronn/workflows/releve/")));
}
