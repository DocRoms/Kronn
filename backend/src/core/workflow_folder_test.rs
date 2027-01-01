use serde_json::{json, Value};

use super::workflow_folder::{pack, unpack, DEFINITION};

fn definition() -> Value {
    json!({
        "name": "Nightly",
        "steps": [
            {"name": "Collecter les PR", "exec_command": "/usr/bin/python3.13", "exec_args": ["-u", "-c", "print('a')\n", "--day", "1"]},
            {"name": "Collecter les PR", "exec_command": "bash", "exec_args": ["-euo", "pipefail", "-c", "echo hi"],
             "exec_setup_command": "node", "exec_setup_args": ["--eval", "1"]},
            {"name": "Écrire", "prompt_template": "Résumez {{steps.a.data}}\r\nfin"},
            {"name": "écrire", "prompt_template": "autre"},
            {"name": "con", "exec_command": "python3", "exec_args": ["-u", "job.py", "-c", "conf.ini"], "prompt_template": "x"},
            {"name": "Lire", "exec_command": "git", "exec_args": ["-c", "core.pager=cat", "log"], "prompt_template": ""},
        ],
        "on_failure": [{"name": "«»", "exec_command": "sh", "exec_args": ["-c", "true"]}],
    })
}

#[test]
fn scripts_and_prompts_become_files_named_after_their_step() {
    let files = pack(definition()).expect("pack");
    let names: Vec<_> = files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "prompts/ecrire-2.md",
            "prompts/ecrire.md",
            "prompts/step-con.md",
            "scripts/collecter-les-pr-setup.js",
            "scripts/collecter-les-pr.py",
            "scripts/collecter-les-pr.sh",
            "scripts/step.sh",
            DEFINITION,
        ]
    );
    assert_eq!(files["scripts/collecter-les-pr.py"], "print('a')\n");
    let kept: Value = serde_json::from_str(&files[DEFINITION]).expect("json");
    assert_eq!(
        kept["steps"][0]["exec_args"],
        json!(["-u", "-c", {"file": "scripts/collecter-les-pr.py"}, "--day", "1"])
    );
    assert_eq!(
        kept["steps"][4]["exec_args"],
        json!(["-u", "job.py", "-c", "conf.ini"]),
        "the options of a script file are its own"
    );
    assert_eq!(
        kept["steps"][5],
        definition()["steps"][5],
        "`git -c` runs no code, and an empty prompt needs no file"
    );
}

#[test]
fn the_folder_gives_back_the_definition_it_was_made_from() {
    let files = pack(definition()).expect("pack");
    assert_eq!(unpack(&files).expect("unpack"), definition());
    assert_eq!(pack(definition()).expect("again"), files);
}

#[test]
fn a_folder_that_lost_a_file_or_was_edited_into_nonsense_is_refused() {
    let mut files = pack(definition()).expect("pack");
    files.remove("scripts/step.sh");
    let error = unpack(&files).expect_err("a file is missing").to_string();
    assert!(error.contains("scripts/step.sh"), "{error}");

    for (text, said) in [
        ("[]", "not an object"),
        ("{", "not valid JSON"),
        (
            r#"{"steps":[{"exec_args":[{"file":"a","b":1}]}]}"#,
            "an object where",
        ),
        (
            r#"{"steps":[{"prompt_template":{"file":"../../etc/passwd"}}]}"#,
            "not in the folder",
        ),
    ] {
        let files = [(DEFINITION.to_string(), text.to_string())].into();
        let error = unpack(&files).expect_err(text).to_string();
        assert!(error.contains(said), "{error}");
    }
}
