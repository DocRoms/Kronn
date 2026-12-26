use super::*;
use crate::core::export_secrets::REDACTED;
use crate::models::{NotifyConfig, StepType, Workflow, WorkflowStep};

const FIRST: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
const SECOND: &str = "ghp_ZYXWVUTSRQPONMLKJIHGFEDCBA9876543210";
const HOOK: &str = "https://example.test/hooks/ada";

fn exec(name: &str, script: &str) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::Exec,
        exec_command: Some("bash".into()),
        exec_args: vec!["-c".into(), script.into()],
        ..WorkflowStep::default()
    }
}

fn notify(name: &str) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::Notify,
        notify_config: Some(NotifyConfig {
            url: HOOK.into(),
            method: "POST".into(),
            headers: Default::default(),
            body_template: "done".into(),
        }),
        ..WorkflowStep::default()
    }
}

/// The masked file of a workflow of `steps`, rolled back by `rollback`.
fn export(steps: &[WorkflowStep], rollback: &[WorkflowStep]) -> (Value, Originals) {
    let mut workflow: Workflow = serde_json::from_value(serde_json::json!({
        "id": "wf-1", "name": "Nightly", "trigger": {"type": "Manual"}, "steps": [],
        "actions": [], "safety": {"sandbox": false, "require_approval": false},
        "enabled": true, "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    workflow.steps = steps.to_vec();
    workflow.on_failure = rollback.to_vec();
    let (mut originals, mut found) = (Originals::default(), Vec::new());
    originals.mask_workflow(&mut workflow, &mut found).unwrap();
    let file = serde_json::json!({
        "kind": "kronn.workflow", "exported_at": "2026-01-01T00:00:00Z",
        "workflow": workflow, "referenced_workflows": [], "redacted_fields": found,
    });
    (file, originals)
}

fn ids(offer: &ExportKeepOffer) -> Vec<String> {
    offer
        .choices
        .iter()
        .filter_map(|choice| choice.id.clone())
        .collect()
}

fn asked(ids: &[&String]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn none() -> BTreeSet<String> {
    BTreeSet::new()
}

/// Two values on one line, one of them at a second place: one choice keeps one
/// occurrence, named by its place in the file and nowhere else.
#[test]
fn one_choice_keeps_one_occurrence() {
    let script = format!("echo start\nlogin --token {FIRST} --token {SECOND} now");
    let steps = [
        exec("push", &script),
        exec("again", &format!("login --token {FIRST}")),
    ];
    let (masked, originals) = export(&steps, &[]);
    assert!(!masked.to_string().contains("ghp_"), "{masked}");

    let offered = offer(&masked, &originals, &none());
    let places: Vec<_> = offered
        .choices
        .iter()
        .map(|choice| {
            (
                choice.name.as_str(),
                choice.field.as_str(),
                choice.step,
                choice.line,
                choice.before.as_str(),
                choice.after.as_str(),
                choice.refused.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        places,
        [
            (
                "Nightly › push",
                "exec_args.1",
                Some(1),
                Some(2),
                "login --token ",
                " --token ••• now",
                None
            ),
            (
                "Nightly › push",
                "exec_args.1",
                Some(1),
                Some(2),
                "login --token ••• --token ",
                " now",
                None
            ),
            (
                "Nightly › again",
                "exec_args.1",
                Some(2),
                None,
                "login --token ",
                "",
                None
            ),
        ]
    );
    // The file masks each script whole: a choice shows the text it opens.
    let opens: Vec<_> = offered.choices.iter().map(|choice| choice.opens).collect();
    assert_eq!(opens, [Some(0), Some(0), Some(1)]);
    assert_eq!(
        offered.opened,
        [
            "echo start\nlogin --token ••• --token ••• now",
            "login --token •••"
        ]
    );
    let shown = serde_json::to_string(&offered).unwrap();
    assert!(!shown.contains("ghp_"), "{shown}");

    let ids = ids(&offered);
    let chosen = asked(&[&ids[0]]);
    let approved = offer(&masked, &originals, &chosen);
    assert_eq!(approved.kept, [ids[0].clone()]);
    let mut file = masked.clone();
    keep(&mut file, &originals, &chosen, &approved.approval).unwrap();
    let args = |file: &Value, step: usize| {
        file["workflow"]["steps"][step]["exec_args"][1]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(
        args(&file, 0),
        format!("echo start\nlogin --token {FIRST} --token {REDACTED} now")
    );
    assert_eq!(args(&file, 1), args(&masked, 1));
    assert_eq!(file.to_string().matches("ghp_").count(), 1);
    assert_eq!(
        file["kept_fields"],
        serde_json::json!([{"kind": "workflow_step", "resource_id": "wf-1",
            "name": "Nightly › push", "field": "exec_args.1", "step": 1, "rollback": false,
            "line": 2, "occurrence": 1}])
    );
    // The line still holds a masked value: it stays listed as such.
    assert_eq!(file["redacted_fields"], masked["redacted_fields"]);

    // Kept, the other value of the line has its own place.
    let second = asked(&[&ids[1]]);
    let approval = offer(&masked, &originals, &second).approval;
    let mut file = masked.clone();
    keep(&mut file, &originals, &second, &approval).unwrap();
    assert_eq!(file["kept_fields"][0]["occurrence"], 2);
    assert_eq!(file["kept_fields"][0]["line"], 2);

    // Both kept: only the other step is still listed.
    let chosen = asked(&[&ids[0], &ids[1]]);
    let approval = offer(&masked, &originals, &chosen).approval;
    let mut file = masked.clone();
    keep(&mut file, &originals, &chosen, &approval).unwrap();
    assert_eq!(args(&file, 0), script);
    let listed = file["redacted_fields"].as_array().unwrap();
    assert!(!listed.is_empty());
    assert!(
        listed.iter().all(|row| row["name"] == "Nightly › again"),
        "{listed:?}"
    );
}

/// What the masks still read in the rest of a script keeps it masked whole:
/// no choice, and nothing of that rest is shown.
#[test]
fn a_script_with_a_value_left_in_it_stays_closed() {
    for script in [
        // Only the export reads a value given to a comparing function.
        format!("login --token {FIRST}\nphp -r 'hash_equals(\"hunter2secret\", $token);'; echo ok"),
        // A mask already typed in the text: which one hides a value is not certain.
        format!("echo {REDACTED} hunter2secret\nlogin --token {FIRST}"),
    ] {
        let (masked, originals) = export(&[exec("push", &script)], &[]);
        let offered = offer(&masked, &originals, &none());
        let shown = serde_json::to_string(&offered).unwrap();
        assert!(
            !shown.contains("hunter2secret") && !shown.contains("echo"),
            "{shown}"
        );
        assert!(offered.opened.is_empty(), "{shown}");
        assert!(
            offered.choices.iter().all(|choice| choice.id.is_none()),
            "{shown}"
        );
    }
}

/// An approval stands for one content and one selection.
#[test]
fn an_approval_ends_with_what_it_showed() {
    let steps = [notify("tell"), notify("warn")];
    let (masked, originals) = export(&steps, &[]);
    let offered = offer(&masked, &originals, &none());
    let ids = ids(&offered);
    assert_eq!(ids.len(), 2);
    let one = asked(&[&ids[0]]);
    let approval = offer(&masked, &originals, &one).approval;
    let refused = |file: &Value, originals: &Originals, asked: &BTreeSet<String>| {
        let mut written = file.clone();
        let refusal = keep(&mut written, originals, asked, &approval).unwrap_err();
        assert_eq!(&written, file, "nothing is written");
        refusal
    };
    // Another selection, none, or one that names nothing.
    assert_eq!(
        refused(&masked, &originals, &asked(&[&ids[1]])),
        KeepRefusal::Changed
    );
    let both = asked(&[&ids[0], &ids[1]]);
    assert_eq!(refused(&masked, &originals, &both), KeepRefusal::Changed);
    assert_eq!(refused(&masked, &originals, &none()), KeepRefusal::Nothing);
    let unknown = asked(&[&ids[0], &"0".repeat(64)]);
    assert_eq!(refused(&masked, &originals, &unknown), KeepRefusal::Changed);
    // The same masked file over another value, then a change beside it.
    let mut other = steps.clone();
    other[0].notify_config.as_mut().unwrap().url = "https://example.test/hooks/eve".into();
    let (same_mask, changed) = export(&other, &[]);
    assert_eq!(same_mask, masked);
    assert_eq!(refused(&same_mask, &changed, &one), KeepRefusal::Changed);
    assert!(offer(&same_mask, &changed, &one).kept.is_empty());
    let mut renamed = masked.clone();
    renamed["workflow"]["name"] = "Weekly".into();
    assert_eq!(refused(&renamed, &originals, &one), KeepRefusal::Changed);
    // Read again at another time, nothing changed.
    let mut later = masked.clone();
    later["exported_at"] = "2026-01-02T00:00:00Z".into();
    keep(&mut later, &originals, &one, &approval).unwrap();
    assert_eq!(later.to_string().matches(HOOK).count(), 1);
}

/// Steps of the same name are told apart, the rollback ones too.
#[test]
fn a_step_is_named_by_its_number_and_its_list() {
    let (masked, originals) = export(&[notify("tell"), notify("tell")], &[notify("tell")]);
    let offered = offer(&masked, &originals, &none());
    let places: Vec<_> = offered
        .choices
        .iter()
        .map(|choice| (choice.step, choice.rollback, choice.field.as_str()))
        .collect();
    let url = "notify_config.url";
    assert_eq!(
        places,
        [
            (Some(1), false, url),
            (Some(2), false, url),
            (Some(1), true, url)
        ]
    );
    let ids = ids(&offered);
    let chosen = asked(&[&ids[2]]);
    let approval = offer(&masked, &originals, &chosen).approval;
    let mut file = masked.clone();
    keep(&mut file, &originals, &chosen, &approval).unwrap();
    let url = |list: &str, at: usize| file["workflow"][list][at]["notify_config"]["url"].clone();
    assert_eq!(url("on_failure", 0), HOOK);
    assert_eq!([url("steps", 0), url("steps", 1)], [REDACTED, REDACTED]);
    let kept = &file["kept_fields"][0];
    assert_eq!(
        (&kept["step"], &kept["rollback"]),
        (&1.into(), &true.into())
    );
}

/// A value whose bounds are uncertain is listed with the reason, and no entry.
#[test]
fn an_uncertain_value_is_listed_and_cannot_be_kept() {
    let (mut masked, originals) = export(&[exec("push", "run abcabc")], &[]);
    let two = format!("run {REDACTED}{REDACTED}");
    masked["workflow"]["steps"][0]["exec_args"][1] = two.into();
    let offered = offer(&masked, &originals, &none());
    assert!(!offered.choices.is_empty());
    for choice in &offered.choices {
        assert_eq!(choice.refused.as_deref(), Some("uncertain_bounds"));
        assert!(choice.id.is_none());
    }
}

/// Past the limit the values are counted, and none of them can be kept.
#[test]
fn the_values_past_the_limit_are_counted() {
    let steps: Vec<_> = (0..MAX_CHOICES + 3).map(|_| notify("tell")).collect();
    let (masked, originals) = export(&steps, &[]);
    let offered = offer(&masked, &originals, &none());
    assert_eq!(
        (offered.choices.len(), offered.not_listed),
        (MAX_CHOICES, 3)
    );
}

/// What the export writes of a python script, and the masked rows.
fn exported(script: &str) -> (String, Vec<RedactedField>) {
    let mut step = exec("sanitize", script);
    step.exec_command = Some("python3".into());
    let (file, _) = export(&[step], &[]);
    (
        file["workflow"]["steps"][0]["exec_args"][1]
            .as_str()
            .unwrap()
            .to_owned(),
        serde_json::from_value(file["redacted_fields"].clone()).unwrap(),
    )
}

/// KT-2126 — only the value goes: the rest of the script is byte for byte the
/// same, and the row names its line.
#[test]
fn a_script_loses_only_the_value_it_holds() {
    for (line, value) in [
        ("password = \"hunter2-literal\"", "hunter2-literal"),
        ("password = 'hunter2-literal';", "hunter2-literal"),
        ("  'pass': 'nouvelle passe',  # label", "nouvelle passe"),
        (&format!("key = '{FIRST}'"), FIRST),
        (&format!("send({{'X': \"{FIRST}\"}})"), FIRST),
    ] {
        let script = format!("import json\nd = {{\n{line}\nprint(d)\n");
        let (written, rows) = exported(&script);
        assert_eq!(written, script.replace(value, REDACTED), "{line}");
        let at: Vec<_> = rows
            .iter()
            .map(|row| (row.name.as_str(), row.field.as_str(), row.line))
            .collect();
        assert_eq!(at, [("Nightly › sanitize", "exec_args.1", Some(3))]);
    }
}

/// KT-2126 — a value joined to another text, repeated, or without a certain
/// end: what is left could still hold it, so the script goes whole.
#[test]
fn a_script_whose_value_has_no_certain_end_goes_whole() {
    for lines in [
        "password = 'hunter2-first' + 'second-half'",
        "password = 'hunter2-first' 'second-half'",
        "password = ('hunter2-first'\n  'second-half')",
        "password = ('hunter2-first'  # one\n  f'second-half')",
        "password = 'hunter2-first' \\\n  'second-half'",
        "password = 'hunter2-first'.replace('-', 'x')",
        "password = 'hunter2-first' % 'second-half'",
        "password = \"\"\"hunter2-first\nsecond-half\"\"\"",
        "password = 'hunter2-first'\nlogin('ada', 'hunter2-first')",
        "password = 'hunter2\\'first'",
    ] {
        let script = format!("import json\n{lines}\nprint(1)\n");
        let (written, rows) = exported(&script);
        assert_eq!(written, REDACTED, "{lines}");
        assert_eq!(rows.len(), 1, "{lines}: {rows:?}");
        assert_eq!(rows[0].line, None, "{lines}");
    }
}

/// KT-2126 — the labels of a review script: words the script also uses.
#[test]
fn a_label_named_like_a_secret_costs_its_own_text_only() {
    let script = "labels = {\n  'new': 'new pass', 'pass': 'pass',\n}\nprint(labels['pass'])\n";
    let (written, rows) = exported(script);
    assert_eq!(
        written,
        script.replace("'pass': 'pass'", &format!("'pass': '{REDACTED}'"))
    );
    assert_eq!(rows[0].line, Some(2));
    // Any other word that shows again would tell the value.
    for told in [
        "password = 'orchid'\nlogin('ada', 'orchid')\n",
        "password = 'orchid'\ncurl -u ada:orchid example.test\n",
        "password = 'orchid'\nprint('user orchid')\n",
        "password = 'passwords'\nprint('passwords')\n",
        "d = {'password': 'passwords12'}\nprint('passwords12')\n",
    ] {
        assert_eq!(exported(told).0, REDACTED, "{told}");
    }
}

/// KT-2126 — no value is left in the whole file nor in what the dialog shows,
/// and one uncertain value among several hides the script.
#[test]
fn several_values_of_a_script_leave_no_trace() {
    let certain = "import json\npassword = 'sentinel-alpha'\ntoken = 'sentinel-bravo'\nprint(1)\n";
    let doubtful = format!("{certain}secret = 'sentinel-charlie' + 'tail'\n");
    for (script, lines) in [(certain, vec![Some(2), Some(3)]), (&doubtful, vec![None])] {
        let (file, originals) = export(&[exec("a", script)], &[exec("b", script)]);
        let offered = serde_json::to_string(&offer(&file, &originals, &none())).unwrap();
        for shown in [file.to_string(), offered] {
            assert!(!shown.contains("sentinel"), "{shown}");
        }
        let rows: Vec<RedactedField> =
            serde_json::from_value(file["redacted_fields"].clone()).unwrap();
        for step in ["Nightly › a", "Nightly › b"] {
            let of_step = rows.iter().filter(|row| row.name == step);
            assert_eq!(of_step.map(|row| row.line).collect::<Vec<_>>(), lines);
        }
    }
}

/// KT-2126 — a one-line argument stays masked whole, whatever its option.
#[test]
fn an_argument_that_is_no_script_goes_whole() {
    let mut step = exec("push", "unused");
    step.exec_args = vec!["--token".into(), "abc123def456ghi789".into()];
    let (file, _) = export(&[step], &[]);
    assert_eq!(file["workflow"]["steps"][0]["exec_args"][1], REDACTED);
}

/// KT-2126 — what was masked in a script is still offered, one value at a time.
#[test]
fn a_value_masked_in_a_script_can_be_kept() {
    let script = "import json\npassword = 'hunter2-literal'\nprint(1)\n";
    let (mut file, originals) = export(&[exec("sanitize", script)], &[]);
    let offered = offer(&file, &originals, &none());
    assert_eq!(offered.choices.len(), 1);
    assert_eq!(offered.choices[0].line, Some(2));
    assert_eq!(offered.choices[0].opens, None);
    let kept = ids(&offered);
    let approved = offer(&file, &originals, &asked(&[&kept[0]])).approval;
    keep(&mut file, &originals, &asked(&[&kept[0]]), &approved).unwrap();
    assert_eq!(file["workflow"]["steps"][0]["exec_args"][1], script);
    assert_eq!(file["redacted_fields"], serde_json::json!([]));
}
