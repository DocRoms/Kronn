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
