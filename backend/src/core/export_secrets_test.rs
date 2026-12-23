use super::*;
use crate::models::{NotifyConfig, QuickApi, QuickExec, WorkflowStep};
use crate::models::{QuickPrompt, Workflow};
use chrono::Utc;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use ts_rs::TS;

/// A definition about to be written to a repository, of the models.
type RepositoryResource<'a> =
    super::RepositoryResource<'a, Workflow, QuickPrompt, QuickApi, QuickExec>;

/// Steps read as the steps of a workflow are: through [`redact_workflow`], the
/// baseline readers included.
fn redact_steps<'a>(
    workflow_id: &str,
    workflow_name: &str,
    steps: impl Iterator<Item = &'a mut WorkflowStep>,
    found: &mut Vec<RedactedField>,
) {
    let mut steps: Vec<&mut WorkflowStep> = steps.collect();
    let mut workflow = workflow_of(workflow_id, workflow_name, steps.iter().map(|step| &**step));
    redact_workflow(&mut workflow, found).unwrap();
    for (step, redacted) in steps.iter_mut().zip(workflow.steps) {
        **step = redacted;
    }
}

/// A workflow holding `steps` and nothing else to redact.
pub(crate) fn workflow_of<'a>(
    id: &str,
    name: &str,
    steps: impl Iterator<Item = &'a WorkflowStep>,
) -> Workflow {
    let steps: Vec<Value> = steps
        .map(|step| serde_json::to_value(step).unwrap())
        .collect();
    serde_json::from_value(json!({
        "id": id, "name": name, "project_id": null,
        "trigger": { "type": "Manual" },
        "steps": steps,
        "actions": [],
        "safety": { "sandbox": false, "require_approval": false },
        "concurrency_limit": null,
        "enabled": true,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap()
}

fn api(
    headers: &[(&str, &str)],
    query: &[(&str, &str)],
    body: Option<serde_json::Value>,
) -> QuickApi {
    let map = |pairs: &[(&str, &str)]| {
        (!pairs.is_empty()).then(|| {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<HashMap<_, _>>()
        })
    };
    QuickApi {
        id: "qa-1".into(),
        pinned: false,
        name: "Chartbeat".into(),
        icon: String::new(),
        description: String::new(),
        project_id: None,
        api_plugin_slug: "api-chartbeat".into(),
        api_config_id: "cfg-1".into(),
        api_endpoint_path: "/live".into(),
        api_method: Some("GET".into()),
        api_query: map(query),
        api_path_params: None,
        api_headers: map(headers),
        api_body: body,
        api_extract: None,
        api_pagination: None,
        api_timeout_ms: None,
        api_max_retries: None,
        variables: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }
}

fn exec(args: &[&str]) -> QuickExec {
    QuickExec {
        approved_by_trust: None,
        id: "qe-1".into(),
        name: "Deploy".into(),
        icon: String::new(),
        description: String::new(),
        project_id: None,
        command: "deploy".into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        timeout_secs: 30,
        output_format: Default::default(),
        variables: vec![],
        pinned: false,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        unmodelled_args_approved: None,
        agent_written: None,
    }
}

#[test]
fn masks_credential_headers_and_keeps_ordinary_ones_and_references() {
    let mut qa = api(
        &[
            ("Authorization", "Bearer sk-live-1234567890abcdefghij"),
            ("Accept", "application/json"),
            ("X-Api-Key", "{{connection.key}}"),
        ],
        &[],
        None,
    );
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    let headers = qa.api_headers.unwrap();
    assert_eq!(headers["Authorization"], REDACTED);
    assert_eq!(headers["Accept"], "application/json");
    assert_eq!(
        headers["X-Api-Key"], "{{connection.key}}",
        "a reference is not a secret"
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].field, "api_headers.Authorization");
    assert!(
        !format!("{found:?}").contains("sk-live"),
        "the value never leaves"
    );
}

#[test]
fn a_reference_with_a_scheme_is_kept_but_a_literal_beside_a_reference_is_not() {
    let mut qa = api(
        &[
            ("Authorization", "Bearer {{connection.token}}"),
            (
                "Cookie",
                "session={{vars.session}}; sid=abcdef1234567890abcd",
            ),
        ],
        &[("api_key", "{{vars.key}}")],
        None,
    );
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    let headers = qa.api_headers.unwrap();
    assert_eq!(headers["Authorization"], "Bearer {{connection.token}}");
    assert_eq!(
        headers["Cookie"], REDACTED,
        "a literal next to a placeholder still leaks"
    );
    assert_eq!(qa.api_query.unwrap()["api_key"], "{{vars.key}}");
    assert_eq!(found.len(), 1);
}

#[test]
fn a_literal_secret_in_the_command_itself_is_masked() {
    let mut qe = exec(&[]);
    qe.command = "TOKEN=sk-live-1234567890abcdefghij deploy".into();
    let mut found = vec![];
    redact_quick_exec(&mut qe, &mut found).unwrap();
    assert_eq!(qe.command, REDACTED);
    assert_eq!(found[0].field, "command");
}

#[test]
fn masks_secret_query_values_and_body_leaves_by_their_key() {
    let mut qa = api(
        &[],
        &[("api_key", "0123456789abcdef0123"), ("limit", "10")],
        Some(serde_json::json!({"client_secret": "s3cr3t-value", "page": {"size": "20"}})),
    );
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    assert_eq!(qa.api_query.as_ref().unwrap()["api_key"], REDACTED);
    assert_eq!(qa.api_query.as_ref().unwrap()["limit"], "10");
    let body = qa.api_body.unwrap();
    assert_eq!(body["client_secret"], REDACTED);
    assert_eq!(body["page"]["size"], "20");
    let mut fields: Vec<_> = found.into_iter().map(|f| f.field).collect();
    fields.sort();
    assert_eq!(fields, ["api_body.client_secret", "api_query.api_key"]);
}

#[test]
fn masks_the_value_after_a_secret_flag_and_inline_assignments() {
    let mut qe = exec(&[
        "--region",
        "eu-west-1",
        "--token",
        "abc123",
        "--password=hunter2",
        "--verbose",
    ]);
    let mut found = vec![];
    redact_quick_exec(&mut qe, &mut found).unwrap();
    assert_eq!(
        qe.args,
        [
            "--region",
            "eu-west-1",
            "--token",
            REDACTED,
            REDACTED,
            "--verbose"
        ]
    );
    let fields: Vec<_> = found.into_iter().map(|f| f.field).collect();
    assert_eq!(fields, ["args.3", "args.4"]);
}

#[test]
fn masks_api_call_step_headers_in_workflows() {
    let mut step = WorkflowStep {
        name: "fetch".into(),
        api_headers: Some(HashMap::from([(
            "Authorization".to_string(),
            "Basic dXNlcjpwYXNz".to_string(),
        )])),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(step.api_headers.unwrap()["Authorization"], REDACTED);
    assert_eq!(found[0].kind, "workflow_step");
    assert_eq!(found[0].name, "Nightly › fetch");
}

#[test]
fn masks_notify_and_gate_urls_in_workflows() {
    let mut step = WorkflowStep {
        name: "notify".into(),
        notify_config: Some(NotifyConfig {
            url: "https://hooks.example.test/services/private-token".into(),
            method: "POST".into(),
            headers: HashMap::from([("Authorization".into(), "Bearer literal-token".into())]),
            body_template: "done".into(),
        }),
        gate_notify_url: Some("https://hooks.example.test/gate/private-token".into()),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    let notify = step.notify_config.unwrap();
    assert_eq!(notify.url, REDACTED);
    assert_eq!(notify.headers["Authorization"], REDACTED);
    assert_eq!(step.gate_notify_url.as_deref(), Some(REDACTED));
    let fields = found
        .into_iter()
        .map(|field| field.field)
        .collect::<Vec<_>>();
    assert!(fields.contains(&"notify_config.url".to_string()));
    assert!(fields.contains(&"notify_config.headers.Authorization".to_string()));
    assert!(fields.contains(&"gate_notify_url".to_string()));
}

/// KT-2329 — a step of `step_type` posting to `url`, with an `Authorization`
/// header, a Gate URL and nothing else.
fn notify_step(name: &str, step_type: crate::models::StepType, url: &str) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type,
        notify_config: Some(NotifyConfig {
            url: url.into(),
            method: "POST".into(),
            headers: HashMap::from([("Authorization".into(), "Bearer literal-token".into())]),
            body_template: "done".into(),
        }),
        gate_notify_url: Some("https://example.test/gate/ada".into()),
        ..WorkflowStep::default()
    }
}

/// `steps` exported from the workflow `wf-1` keeping `keep`: the steps as
/// written, the fields listed and the entries answered.
fn exported_keeping(
    steps: &[WorkflowStep],
    keep: &[&str],
) -> (Vec<WorkflowStep>, Vec<RedactedField>, BTreeSet<String>) {
    let mut workflow = workflow_of("wf-1", "Nightly", steps.iter());
    let keep = keep.iter().map(|entry| entry.to_string()).collect();
    let mut found = vec![];
    let answered = redact_workflow_keeping(&mut workflow, &keep, &mut found).unwrap();
    (workflow.steps, found, answered)
}

/// The entry that keeps `url` once the dialog showed it, from the `offered`
/// one: its digest computed here, apart from the export's.
fn shown(offered: &str, url: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(url.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{offered}#{digest}")
}

/// KT-2329 — every Notify URL is masked by default, by these readers and by
/// the baseline's alike, whatever it looks like: an address can be the
/// credential itself. A Gate URL too. Its listed field offers to keep it.
#[test]
fn every_notify_url_is_masked_by_default_by_both_readers() {
    use crate::core::baseline::export_secrets as baseline;
    for url in [
        "https://example.test/hooks/ada",
        "http://localhost:8080/notify",
        "https://example.test/api/v10/webhooks/1234/abc-def_ghi.jkl+mno",
        "https://example.test/notify;key=abc123",
        "https://{{steps.fetch.data.host}}/hooks/ada",
        "https://m.pipedream.test/ada",
        "",
    ] {
        let step = notify_step("notify", crate::models::StepType::Notify, url);
        let extended = || {
            let mut workflow = workflow_of("wf-1", "Nightly", std::iter::once(&step));
            let tables: &[Fields] = &[WORKFLOW];
            redact_as(
                &mut workflow,
                "workflow",
                ("wf-1", "Nightly"),
                tables,
                false,
                &mut vec![],
            )
            .unwrap();
            workflow.steps.remove(0)
        };
        let based = || {
            let mut workflow = workflow_of("wf-1", "Nightly", std::iter::once(&step));
            baseline::redact_workflow(&mut workflow, &mut vec![]).unwrap();
            workflow.steps.remove(0)
        };
        for (reader, written) in [("live", extended()), ("baseline", based())] {
            assert_eq!(
                written.notify_config.unwrap().url,
                REDACTED,
                "{reader}: {url}"
            );
            assert_eq!(
                written.gate_notify_url.as_deref(),
                Some(REDACTED),
                "{reader}: {url}"
            );
        }
        let (steps, found, answered) = exported_keeping(std::slice::from_ref(&step), &[]);
        assert_eq!(
            steps[0].notify_config.as_ref().unwrap().url,
            REDACTED,
            "{url}"
        );
        assert!(answered.is_empty());
        let listed = found
            .iter()
            .find(|field| field.field == "notify_config.url")
            .unwrap();
        let place = "wf-1.steps.0.notify_config.url";
        assert_eq!(listed.keep, Some(notify_url_keep(place, url)), "{url}");
        assert_eq!(listed.place.as_deref(), Some(place), "{url}");
        assert!(found
            .iter()
            .filter(|field| field.field != "notify_config.url")
            .all(|field| field.keep.is_none()
                && field.keep_refused.is_none()
                && field.place.is_none()));
    }
}

/// KT-2329 — a Notify URL is written as typed only when its entry is in the
/// keep list, and is then no longer listed; the step of the same name before
/// it, its headers and the Gate URL stay masked.
#[test]
fn a_notify_url_is_kept_only_when_its_entry_is_listed() {
    use crate::models::StepType;
    let steps = [
        notify_step(
            "notify",
            StepType::Notify,
            "https://example.test/hooks/first",
        ),
        notify_step("notify", StepType::Notify, "https://example.test/hooks/ada"),
    ];
    let ada = shown(
        &notify_url_keep(
            "wf-1.steps.1.notify_config.url",
            "https://example.test/hooks/ada",
        ),
        "https://example.test/hooks/ada",
    );
    let (written, found, answered) = exported_keeping(&steps, &[&ada]);
    assert_eq!(written[0].notify_config.as_ref().unwrap().url, REDACTED);
    let kept = written[1].notify_config.as_ref().unwrap();
    assert_eq!(kept.url, "https://example.test/hooks/ada");
    assert_eq!(kept.headers["Authorization"], REDACTED);
    assert_eq!(written[1].gate_notify_url.as_deref(), Some(REDACTED));
    assert_eq!(answered, BTreeSet::from([ada]));
    let urls: Vec<_> = found
        .iter()
        .filter(|field| field.field == "notify_config.url")
        .map(|field| field.keep.clone())
        .collect();
    assert_eq!(
        urls,
        [Some(notify_url_keep(
            "wf-1.steps.0.notify_config.url",
            "https://example.test/hooks/first"
        ))]
    );
    assert_eq!(
        found
            .iter()
            .filter(|field| field.field == "gate_notify_url")
            .count(),
        2
    );
}

/// KT-2329 — a Gate step carrying a notify URL keeps its own row: a Notify
/// step of the same name after it is offered on its own row, not the Gate's.
#[test]
fn a_notify_step_after_a_same_name_gate_is_offered_on_its_own_row() {
    use crate::models::StepType;
    let steps = [
        notify_step("notify", StepType::Gate, "https://example.test/hooks/gate"),
        notify_step("notify", StepType::Notify, "https://example.test/hooks/ada"),
    ];
    let rows = |found: &[RedactedField]| -> Vec<Option<String>> {
        found
            .iter()
            .filter(|field| field.field == "notify_config.url")
            .map(|field| field.keep.clone())
            .collect()
    };
    let ada = notify_url_keep(
        "wf-1.steps.1.notify_config.url",
        "https://example.test/hooks/ada",
    );
    let (_, found, _) = exported_keeping(&steps, &[]);
    assert_eq!(rows(&found), [None, Some(ada.clone())]);
    let keep_ada = shown(&ada, "https://example.test/hooks/ada");
    let (written, found, _) = exported_keeping(&steps, &[&keep_ada]);
    assert_eq!(written[0].notify_config.as_ref().unwrap().url, REDACTED);
    assert_eq!(
        written[1].notify_config.as_ref().unwrap().url,
        "https://example.test/hooks/ada"
    );
    assert_eq!(rows(&found), [None]);
}

/// KT-2329 — a rollback Notify step is offered too, on its own entry, read
/// after the steps: a step and a rollback step of the same name keep apart.
#[test]
fn a_rollback_notify_url_is_offered_on_its_own_entry() {
    use crate::models::StepType;
    let step = notify_step("notify", StepType::Notify, "https://example.test/hooks/ada");
    let rollback = notify_step(
        "notify",
        StepType::Notify,
        "https://example.test/hooks/rollback",
    );
    let exported = |keep: &[&str]| {
        let mut workflow = workflow_of("wf-1", "Nightly", std::iter::once(&step));
        workflow.on_failure = vec![rollback.clone()];
        let keep = keep.iter().map(|entry| entry.to_string()).collect();
        let mut found = vec![];
        let answered = redact_workflow_keeping(&mut workflow, &keep, &mut found).unwrap();
        (workflow, found, answered)
    };
    let offered = |found: &[RedactedField]| -> Vec<Option<String>> {
        found
            .iter()
            .filter(|field| field.field == "notify_config.url")
            .map(|field| field.keep.clone())
            .collect()
    };
    let step_entry = notify_url_keep(
        "wf-1.steps.0.notify_config.url",
        "https://example.test/hooks/ada",
    );
    let rollback_entry = notify_url_keep(
        "wf-1.on_failure.0.notify_config.url",
        "https://example.test/hooks/rollback",
    );
    let (workflow, found, _) = exported(&[]);
    assert_eq!(
        workflow.on_failure[0].notify_config.as_ref().unwrap().url,
        REDACTED
    );
    assert_eq!(
        offered(&found),
        [Some(step_entry.clone()), Some(rollback_entry.clone())]
    );
    let keep_rollback = shown(&rollback_entry, "https://example.test/hooks/rollback");
    let (workflow, found, answered) = exported(&[&keep_rollback]);
    assert_eq!(
        workflow.steps[0].notify_config.as_ref().unwrap().url,
        REDACTED
    );
    let kept = workflow.on_failure[0].notify_config.as_ref().unwrap();
    assert_eq!(kept.url, "https://example.test/hooks/rollback");
    assert_eq!(kept.headers["Authorization"], REDACTED);
    assert_eq!(answered, BTreeSet::from([keep_rollback]));
    assert_eq!(offered(&found), [Some(step_entry)]);
}

/// KT-2329 — an entry naming anything but the URL of a Notify step of this
/// workflow keeps nothing and is not answered (the export refuses it): a
/// header, a Gate URL, the notify URL a Gate step carries, another workflow.
#[test]
fn a_keep_entry_for_anything_but_a_notify_url_keeps_nothing() {
    use crate::models::StepType;
    let steps = [
        notify_step("notify", StepType::Notify, "https://example.test/hooks/ada"),
        notify_step("gate", StepType::Gate, "https://example.test/hooks/gate"),
    ];
    let ada = notify_url_keep(
        "wf-1.steps.0.notify_config.url",
        "https://example.test/hooks/ada",
    );
    let tag = ada.split_once('#').unwrap().1;
    let keep_ada = shown(&ada, "https://example.test/hooks/ada");
    let digest = &keep_ada[ada.len()..];
    let offers = [
        "wf-1.steps.0.notify_config.headers.Authorization".to_string(),
        "wf-1.steps.0.gate_notify_url".to_string(),
        "wf-1.steps.0.notify_config.url".to_string(),
        notify_url_keep(
            "wf-1.steps.1.notify_config.url",
            "https://example.test/hooks/gate",
        ),
        format!("wf-1.steps.1.gate_notify_url#{tag}"),
        format!("wf-1.steps.2.notify_config.url#{tag}"),
        format!("wf-2.steps.0.notify_config.url#{tag}"),
        format!("wf-1.steps.00.notify_config.url#{tag}"),
        format!("{ada} "),
        format!("{ada}0"),
        ada.to_uppercase(),
        format!("wf-1.on_failure.0.notify_config.url#{tag}"),
        format!("wf-1.on_failure..notify_config.url#{tag}"),
        notify_url_keep(
            "wf-1.steps.0.notify_config.url",
            "https://example.test/hooks/eve",
        ),
    ];
    // Each with and without the digest of Ada's URL; Ada's own entry without
    // a value shown, or with a digest that is not one.
    let forged: Vec<String> = offers
        .iter()
        .flat_map(|offer| [offer.clone(), format!("{offer}{digest}")])
        .chain([
            ada.clone(),
            format!("{ada}#"),
            format!("{ada}{}", digest.to_uppercase()),
            format!("{ada}{}", &digest[..64]),
            format!("{keep_ada}0"),
            format!("{keep_ada} "),
            format!("{keep_ada}{digest}"),
        ])
        .collect();
    let forged: Vec<&str> = forged.iter().map(String::as_str).collect();
    let (written, found, answered) = exported_keeping(&steps, &forged);
    assert!(answered.is_empty(), "{answered:?}");
    for step in &written {
        let notify = step.notify_config.as_ref().unwrap();
        assert_eq!(notify.url, REDACTED);
        assert_eq!(notify.headers["Authorization"], REDACTED);
        assert_eq!(step.gate_notify_url.as_deref(), Some(REDACTED));
    }
    let offered: Vec<_> = found
        .iter()
        .filter_map(|field| field.keep.as_deref())
        .collect();
    assert_eq!(offered, [ada.as_str()]);
}

/// KT-2329 — an entry keeps only the URL it was offered for: steps reordered
/// since (another tab, an agent's update) put another step's URL at its
/// place, which stays masked, and the export tells a changed URL from an
/// entry that names nothing.
#[test]
fn a_keep_entry_keeps_only_the_url_it_was_offered_for() {
    use crate::models::StepType;
    let ada = notify_step("ada", StepType::Notify, "https://example.test/hooks/ada");
    let eve = notify_step("eve", StepType::Notify, "https://example.test/hooks/eve");
    let (_, found, _) = exported_keeping(&[ada.clone(), eve.clone()], &[]);
    let offered: Vec<String> = found
        .iter()
        .filter_map(|field| field.keep.clone())
        .collect();
    assert_eq!(offered.len(), 2);
    let keep_ada = &shown(&offered[0], "https://example.test/hooks/ada");

    // Eve's step moved first: Ada's entry names its place, Eve's URL is there.
    let (written, found, answered) = exported_keeping(&[eve, ada], &[keep_ada]);
    for step in &written {
        assert_eq!(step.notify_config.as_ref().unwrap().url, REDACTED);
    }
    assert!(answered.is_empty(), "{answered:?}");
    let keep = BTreeSet::from([keep_ada.to_string()]);
    assert_eq!(
        keep_refusal(&keep, &answered, ["wf-1"]),
        Some(KeepRefusal::Changed)
    );
    // Ada's URL is offered again at its new place, under another entry.
    let now: Vec<String> = found
        .iter()
        .filter_map(|field| field.keep.clone())
        .collect();
    assert!(!now.contains(&offered[0]), "{now:?}");
    assert!(
        now[1].starts_with("wf-1.steps.1.notify_config.url#"),
        "{now:?}"
    );
}

/// KT-2329 — the dialog reads a URL apart from the file that offers it: a
/// step's URL flipped and back around that read (U→V→U) shows the user a
/// URL the entry does not keep. The entry carries the digest of the value
/// shown: Ada's URL stays masked when the user was shown Eve's.
#[test]
fn a_keep_entry_keeps_only_the_url_the_user_was_shown() {
    use crate::models::StepType;
    let (ada_url, eve_url) = (
        "https://example.test/hooks/ada",
        "https://example.test/hooks/eve",
    );
    let ada = notify_step("ada", StepType::Notify, ada_url);
    let (_, found, _) = exported_keeping(std::slice::from_ref(&ada), &[]);
    let offered = found.iter().find_map(|field| field.keep.clone()).unwrap();
    let refusal = |entry: &str, answered: &BTreeSet<String>| {
        keep_refusal(&BTreeSet::from([entry.to_string()]), answered, ["wf-1"])
    };

    let seen_eve = shown(&offered, eve_url);
    let (written, _, answered) = exported_keeping(std::slice::from_ref(&ada), &[&seen_eve]);
    assert_eq!(written[0].notify_config.as_ref().unwrap().url, REDACTED);
    assert!(answered.is_empty(), "{answered:?}");
    assert_eq!(refusal(&seen_eve, &answered), Some(KeepRefusal::Changed));

    // No value shown: the entry names nothing it may keep.
    let (written, _, answered) = exported_keeping(std::slice::from_ref(&ada), &[&offered]);
    assert_eq!(written[0].notify_config.as_ref().unwrap().url, REDACTED);
    assert_eq!(refusal(&offered, &answered), Some(KeepRefusal::Unknown));

    let seen_ada = shown(&offered, ada_url);
    let (written, _, answered) = exported_keeping(std::slice::from_ref(&ada), &[&seen_ada]);
    assert_eq!(written[0].notify_config.as_ref().unwrap().url, ada_url);
    assert_eq!(answered, BTreeSet::from([seen_ada.clone()]));
    assert_eq!(refusal(&seen_ada, &answered), None);
}

/// KT-2329 — a workflow's id may hold a `#`: its entries are read from the
/// end, kept when answered and told « changed » when not, like any other.
#[test]
fn a_keep_entry_of_a_workflow_whose_id_holds_a_hash_is_read_from_the_end() {
    use crate::models::StepType;
    let url = "https://example.test/hooks/ada";
    let place = notify_url_place("wf#1", "steps", 0);
    let entry = shown(&notify_url_keep(&place, url), url);
    let keep = BTreeSet::from([entry.clone()]);
    assert_eq!(
        keep_refusal(&keep, &BTreeSet::new(), ["wf#1"]),
        Some(KeepRefusal::Changed)
    );
    let step = notify_step("notify", StepType::Notify, url);
    let mut workflow = workflow_of("wf#1", "Nightly", std::iter::once(&step));
    let mut found = vec![];
    let answered = redact_workflow_keeping(&mut workflow, &keep, &mut found).unwrap();
    assert_eq!(workflow.steps[0].notify_config.as_ref().unwrap().url, url);
    assert_eq!(answered, keep);
    assert_eq!(keep_refusal(&keep, &answered, ["wf#1"]), None);
}

/// KT-2329 — the refusal of a `keep` list: none once every entry is
/// answered; « changed » for a well-formed entry of a workflow of the export
/// none answered; « unknown » as soon as one entry names nothing.
#[test]
fn keep_refusal_tells_a_changed_url_from_an_entry_that_names_nothing() {
    let changed = shown(
        &notify_url_keep(
            "wf-1.on_failure.2.notify_config.url",
            "https://example.test/a",
        ),
        "https://example.test/a",
    );
    let answered_entry = shown(
        &notify_url_keep("wf-1.steps.0.notify_config.url", "https://example.test/b"),
        "https://example.test/b",
    );
    let answered = BTreeSet::from([answered_entry.clone()]);
    let refusal = |entries: &[&str]| {
        let keep = entries.iter().map(|entry| entry.to_string()).collect();
        keep_refusal(&keep, &answered, ["wf-0", "wf-1"])
    };
    assert_eq!(refusal(&[]), None);
    assert_eq!(refusal(&[&answered_entry]), None);
    assert_eq!(refusal(&[&changed]), Some(KeepRefusal::Changed));
    assert_eq!(
        refusal(&[&answered_entry, &changed]),
        Some(KeepRefusal::Changed)
    );
    let (offered, digest) = changed.rsplit_once('#').unwrap();
    let tag = offered.rsplit_once('#').unwrap().1;
    for nothing in [
        "wf-1.steps.0.notify_config.url".to_string(),
        format!("wf-1.steps.0.notify_config.url#{tag}"),
        format!("wf-2.steps.0.notify_config.url#{tag}#{digest}"),
        format!("wf-1.steps.0.gate_notify_url#{tag}#{digest}"),
        format!("wf-1.steps.01.notify_config.url#{tag}#{digest}"),
        format!("wf-1.steps.x.notify_config.url#{tag}#{digest}"),
        format!("wf-1.rollback.0.notify_config.url#{tag}#{digest}"),
        format!(
            "wf-1.steps.0.notify_config.url#{}#{digest}",
            tag.to_uppercase()
        ),
        format!("wf-1.steps.0.notify_config.url#{}#{digest}", &tag[1..]),
        format!(
            "wf-1.steps.0.notify_config.url#{tag}#{}",
            digest.to_uppercase()
        ),
        format!("wf-1.steps.0.notify_config.url#{tag}#{}", &digest[1..]),
        format!("wf-1.steps.0.notify_config.url#{tag}#{tag}"),
        format!("wf-1.steps.0.notify_config.url#{digest}#{tag}"),
        format!("wf-1x.steps.0.notify_config.url#{tag}#{digest}"),
    ] {
        assert_eq!(
            refusal(&[&nothing]),
            Some(KeepRefusal::Unknown),
            "{nothing}"
        );
        assert_eq!(
            refusal(&[&changed, &nothing]),
            Some(KeepRefusal::Unknown),
            "{nothing}"
        );
    }
}

/// KT-2329 — the tag of an entry is keyed: a URL's plain digest, which
/// anyone holding the file could compute from a guess, is not it.
#[test]
fn the_tag_of_a_keep_entry_cannot_confirm_a_guess() {
    use sha2::{Digest, Sha256};
    let place = "wf-1.steps.0.notify_config.url";
    let url = "https://ntfy.example.test/atelier";
    let entry = notify_url_keep(place, url);
    assert_eq!(entry, notify_url_keep(place, url));
    let tag = entry.strip_prefix(&format!("{place}#")).unwrap();
    assert_eq!(tag.len(), 16);
    for guess in [
        url.to_string(),
        format!("{place}{url}"),
        format!("{place}\0{url}"),
        format!("{place}#{url}"),
    ] {
        let digest: String = Sha256::digest(guess.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(!digest.contains(tag), "{guess}");
    }
    assert_ne!(
        entry,
        notify_url_keep(place, "https://ntfy.example.test/atelieR")
    );
    assert_ne!(
        entry,
        notify_url_keep("wf-1.steps.1.notify_config.url", url)
    );
    // The key is drawn, not a constant anyone could rebuild: not the zero
    // key, and two draws differ.
    assert_ne!(keep_key()[..32], [0; 32]);
    assert_ne!(draw_key(), draw_key());
    assert_eq!(draw_key()[32..], [0; 32]);
    let zero = hmac_sha256(&[0; 64], &[place.as_bytes(), &[0], url.as_bytes()]);
    assert_ne!(tag, lower_hex(&zero[..8]));
}

/// The HMAC of the tags, against RFC 4231's test case 2, its data given in parts.
#[test]
fn the_tag_is_an_hmac_sha256() {
    let mut key = [0; 64];
    key[..4].copy_from_slice(b"Jefe");
    assert_eq!(
        lower_hex(&hmac_sha256(
            &key,
            &[&b"what do ya "[..], &b"want for nothing?"[..]]
        )),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

/// KT-2329 — a URL the user keeps still goes through the free-text readers:
/// one holding a credential they know stays masked, says why, and offers no
/// entry; an entry asking for it is left unanswered, so the export is refused.
#[test]
fn a_kept_notify_url_holding_a_credential_stays_masked() {
    use crate::models::StepType;
    for url in [
        "https://example.test/hooks?key=sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH",
        "https://example.test/hooks/ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "https://ada:correct-horse-battery@example.test/hooks",
        "https://example.test/hooks?token=4f9c2a7e1b8d3f6a",
    ] {
        let step = notify_step("notify", StepType::Notify, url);
        let place = "wf-1.steps.0.notify_config.url";
        let entry = shown(&notify_url_keep(place, url), url);
        let (written, found, answered) = exported_keeping(std::slice::from_ref(&step), &[&entry]);
        assert_eq!(
            written[0].notify_config.as_ref().unwrap().url,
            REDACTED,
            "{url}"
        );
        assert!(answered.is_empty(), "{url}: {answered:?}");
        assert_eq!(
            keep_refusal(&BTreeSet::from([entry.clone()]), &answered, ["wf-1"]),
            Some(KeepRefusal::Changed),
            "{url}"
        );
        let listed = found
            .iter()
            .find(|field| field.field == "notify_config.url")
            .unwrap();
        assert_eq!(listed.keep_refused.as_deref(), Some("secret"), "{url}");
        assert_eq!(listed.keep, None, "{url}");
        // The row still says where it sits: two refused rows of the same
        // name stay apart.
        assert_eq!(listed.place.as_deref(), Some(place), "{url}");
    }
}

/// An Exec step is a Quick Exec line by another name: its command,
/// arguments and stdin, the JSON a step carries and the variables it hands on
/// are masked like the fields of the other step types.
#[test]
fn masks_literal_secrets_in_every_hand_typed_field_of_a_step() {
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH";
    let mut step = WorkflowStep {
        name: "deploy".into(),
        exec_command: Some("deploy".into()),
        exec_args: vec!["--token".into(), "abc123".into(), "--env={{env}}".into()],
        exec_setup_command: Some("login".into()),
        exec_setup_args: vec!["--password=hunter2".into(), "--quiet".into()],
        exec_stdin: Some(format!("export KEY={key}")),
        json_data_payload: Some(serde_json::json!({
            "api_key": "literal-key", "region": "eu-west-1"
        })),
        quick_prompt_variables: HashMap::from([
            ("password".to_string(), "hunter2".to_string()),
            ("topic".to_string(), "{{steps.plan.output}}".to_string()),
        ]),
        sub_workflow_variables: HashMap::from([("token".to_string(), "abc123".to_string())]),
        notify_config: Some(NotifyConfig {
            url: "https://example.test/hook".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: format!("{{\"key\": \"{key}\"}}"),
        }),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(step.exec_args, ["--token", REDACTED, "--env={{env}}"]);
    assert_eq!(step.exec_setup_args, [REDACTED, "--quiet"]);
    assert_eq!(step.exec_stdin.as_deref(), Some(REDACTED));
    let payload = step.json_data_payload.unwrap();
    assert_eq!(payload["api_key"], REDACTED);
    assert_eq!(payload["region"], "eu-west-1");
    assert_eq!(step.quick_prompt_variables["password"], REDACTED);
    assert_eq!(
        step.quick_prompt_variables["topic"],
        "{{steps.plan.output}}"
    );
    assert_eq!(step.sub_workflow_variables["token"], REDACTED);
    assert_eq!(step.notify_config.unwrap().body_template, REDACTED);
    // The commands themselves hold nothing secret here.
    assert_eq!(step.exec_command.as_deref(), Some("deploy"));
    assert_eq!(step.exec_setup_command.as_deref(), Some("login"));
    let mut fields: Vec<_> = found.into_iter().map(|field| field.field).collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            "exec_args.1",
            "exec_setup_args.0",
            "exec_stdin",
            "json_data_payload.api_key",
            "notify_config.body_template",
            "notify_config.url",
            "quick_prompt_variables.password",
            "sub_workflow_variables.token",
        ]
    );

    let mut command = WorkflowStep {
        name: "inline".into(),
        exec_command: Some(key.into()),
        exec_setup_command: Some(format!("login {key}")),
        api_endpoint_path: Some(format!("/v1/hook/{key}")),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut command), &mut found);
    assert_eq!(command.exec_command.as_deref(), Some(REDACTED));
    assert_eq!(command.exec_setup_command.as_deref(), Some(REDACTED));
    assert_eq!(command.api_endpoint_path.as_deref(), Some(REDACTED));
    let mut plain = WorkflowStep {
        name: "call".into(),
        api_endpoint_path: Some("/repos/{owner}/{repo}/pulls".into()),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut plain), &mut found);
    assert_eq!(
        plain.api_endpoint_path.as_deref(),
        Some("/repos/{owner}/{repo}/pulls")
    );
}

/// A collect source is an Exec line by another name, a transform fallback a
/// JSON literal, and a secret under a key or read on stdin has no shape.
#[test]
fn masks_secrets_no_shape_gives_away_and_the_sibling_fields_of_a_step() {
    use crate::models::{CollectApiDataConfig, TransformDataConfig};
    let source = serde_json::json!({
        "alias": "stats",
        "quick_exec": { "command": "curl", "args": ["--token", "abc123", "{{url}}"] },
        "variables": { "password": "hunter2", "page": "{{page}}" },
    });
    let mut step = WorkflowStep {
        name: "collect".into(),
        exec_command: Some("docker".into()),
        exec_args: vec!["login".into(), "--password-stdin".into()],
        exec_stdin: Some("hunter2".into()),
        notify_config: Some(NotifyConfig {
            url: "{{hook}}".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: r#"{"api_key": "abc123", "text": "done"}"#.into(),
        }),
        collect_api_data: Some(
            serde_json::from_value::<CollectApiDataConfig>(
                serde_json::json!({ "sources": [source] }),
            )
            .unwrap(),
        ),
        transform_data: Some(
            serde_json::from_value::<TransformDataConfig>(serde_json::json!({
                "input_from": "steps.collect.data",
                "fields": [{
                    "target": "t", "source": "$.a",
                    "fallback": {"token": "abc123", "count": 0},
                }],
            }))
            .unwrap(),
        ),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(step.exec_stdin.as_deref(), Some(REDACTED));
    assert_eq!(step.notify_config.unwrap().body_template, REDACTED);
    let source = &step.collect_api_data.unwrap().sources[0];
    assert_eq!(
        source.quick_exec.as_ref().unwrap().args,
        ["--token", REDACTED, "{{url}}"]
    );
    assert_eq!(source.variables["password"], REDACTED);
    assert_eq!(source.variables["page"], "{{page}}");
    let fallback = step.transform_data.unwrap().fields[0]
        .fallback
        .clone()
        .unwrap();
    assert_eq!(fallback["token"], REDACTED);
    assert_eq!(fallback["count"], 0);

    // The fallback of an API extraction, on a step and on a Quick API.
    let extract = || -> crate::models::ExtractSpec {
        serde_json::from_value(serde_json::json!({
            "path": "$.auth",
            "fallback": { "api_key": "abc123", "region": "eu" },
        }))
        .unwrap()
    };
    let mut call = WorkflowStep {
        name: "call".into(),
        api_extract: Some(extract()),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut call), &mut found);
    let fallback = call.api_extract.unwrap().fallback.unwrap();
    assert_eq!(fallback["api_key"], REDACTED);
    assert_eq!(fallback["region"], "eu");
    assert!(found
        .iter()
        .any(|field| field.field.starts_with("api_extract.fallback")));

    // The flag inside a shell line, and a key written twice.
    let mut shell = WorkflowStep {
        name: "shell".into(),
        exec_command: Some("sh".into()),
        exec_args: vec!["-c".into(), "tool --password-stdin".into()],
        exec_stdin: Some("hunter2".into()),
        notify_config: Some(NotifyConfig {
            url: "{{hook}}".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: r#"{"api_key": "abc123", "api_key": "{{KEY}}"}"#.into(),
        }),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut shell), &mut found);
    assert_eq!(shell.exec_stdin.as_deref(), Some(REDACTED));
    assert_eq!(shell.notify_config.unwrap().body_template, REDACTED);

    // A body or a stdin that holds no secret stays as typed.
    let mut plain = WorkflowStep {
        name: "plain".into(),
        exec_args: vec!["--stdin".into()],
        exec_stdin: Some("hello".into()),
        notify_config: Some(NotifyConfig {
            url: "{{hook}}".into(),
            method: "POST".into(),
            headers: HashMap::new(),
            body_template: r#"{"text": "done", "count": 2}"#.into(),
        }),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut plain), &mut found);
    assert_eq!(plain.exec_stdin.as_deref(), Some("hello"));
    assert_eq!(
        plain.notify_config.unwrap().body_template,
        r#"{"text": "done", "count": 2}"#
    );
    // A notify URL is always masked: nothing else of this step is.
    let fields: Vec<_> = found.iter().map(|field| field.field.as_str()).collect();
    assert_eq!(fields, ["notify_config.url"]);
}

#[test]
fn an_export_without_literal_secrets_is_unchanged() {
    let mut qa = api(
        &[("Accept", "application/json")],
        &[("limit", "10")],
        Some(serde_json::json!({"q": "news"})),
    );
    let before = serde_json::to_value(&qa).unwrap();
    let mut qe = exec(&["--region", "eu-west-1"]);
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    redact_quick_exec(&mut qe, &mut found).unwrap();
    assert!(found.is_empty());
    assert_eq!(serde_json::to_value(&qa).unwrap(), before);
}

#[test]
fn masks_a_plain_token_query_parameter() {
    let mut qa = api(&[], &[("token", "synthetic-short-value")], None);
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    assert_eq!(qa.api_query.as_ref().unwrap()["token"], REDACTED);
}

#[test]
fn masks_an_inline_token_flag_and_a_password_value_starting_with_a_hyphen() {
    let mut qe = exec(&[
        "--token=synthetic-short-value",
        "--password",
        "-synthetic-short-value",
        "API_KEY=abc",
    ]);
    let mut found = vec![];
    redact_quick_exec(&mut qe, &mut found).unwrap();
    assert_eq!(qe.args, [REDACTED, "--password", REDACTED, REDACTED]);
}

#[test]
fn names_that_merely_contain_a_secret_word_stay_visible() {
    let mut qe = exec(&[
        "--max-tokens",
        "512",
        "--tokenizer",
        "cl100k",
        "--token={{vars.token}}",
        "--sort-key=date",
    ]);
    let mut found = vec![];
    redact_quick_exec(&mut qe, &mut found).unwrap();
    assert!(found.is_empty(), "{found:?}");
    let body = serde_json::json!({"author": "Ana", "token_type": "Bearer"});
    let mut qa = api(
        &[],
        &[("max_tokens", "512"), ("sort_key", "date")],
        Some(body),
    );
    redact_quick_api(&mut qa, &mut found).unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn secret_names_are_recognised_word_by_word_and_in_camel_case() {
    for name in [
        "token",
        "--auth-token",
        "apiKey",
        "X-Api-Key",
        "client_secret",
        "privateKey",
        "db_password",
    ] {
        assert!(secret_name(name), "{name}");
    }
    for name in [
        "max_tokens",
        "tokenizer",
        "sort_key",
        "author",
        "cacheKey",
        "--verbose",
    ] {
        assert!(!secret_name(name), "{name}");
    }
}

fn step_with_args(command: &str, args: &[&str]) -> WorkflowStep {
    WorkflowStep {
        name: "run".into(),
        exec_command: Some(command.into()),
        exec_args: args.iter().map(|arg| arg.to_string()).collect(),
        ..WorkflowStep::default()
    }
}

fn masked_args(command: &str, args: &[&str]) -> Vec<String> {
    let mut step = step_with_args(command, args);
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    step.exec_args
}

/// KT-2126 — a script argument (`python3 -c`, `node -e`, `bash -c` over
/// several lines) holding a secret-like value: (case, command, flag, script,
/// value). Whatever wraps the value, the argument is masked whole.
const SCRIPT_SECRETS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "literal",
        "python3",
        "-c",
        "import re\npassword = \"hunter2-literal\"\nprint(1)\n",
        "hunter2-literal",
    ),
    (
        "typed",
        "python3",
        "-c",
        "token: str = \"abc123def456\"\n",
        "abc123def456",
    ),
    (
        "url",
        "python3",
        "-c",
        r#"u = "postgres://admin:hunter2-url@db.local:5432/app""#,
        "hunter2-url",
    ),
    (
        "dsn",
        "python3",
        "-c",
        r#"dsn = "host=db password=hunter2-dsn""#,
        "hunter2-dsn",
    ),
    (
        "query",
        "python3",
        "-c",
        r#"u = "https://api.x?api_key=hunter2-query""#,
        "hunter2-query",
    ),
    (
        "header",
        "bash",
        "-c",
        "echo start\ncurl -H \"X-Api-Key: hunter2-header\" https://x\n",
        "hunter2-header",
    ),
    (
        "heredoc",
        "bash",
        "-c",
        "cat <<'EOF' > cfg.yml\npassword: hunter2-heredoc\nEOF\n",
        "hunter2-heredoc",
    ),
    (
        "paren",
        "python3",
        "-c",
        r#"password = ("hunter2-paren")"#,
        "hunter2-paren",
    ),
    (
        "bytes",
        "python3",
        "-c",
        r#"password = bytes("hunter2-bytes","utf-8")"#,
        "hunter2-bytes",
    ),
    (
        "b64",
        "python3",
        "-c",
        "import base64\napi_key = base64.b64decode(\"aHVudGVyMi1iNjQ=\")",
        "aHVudGVyMi1iNjQ=",
    ),
    (
        "concat",
        "python3",
        "-c",
        r#"token = "ab" + "hunter2-concat""#,
        "hunter2-concat",
    ),
    (
        "annotated",
        "python3",
        "-c",
        r#"token: Annotated[str, "x"] = "hunter2-annot""#,
        "hunter2-annot",
    ),
    (
        "node",
        "node",
        "-e",
        r#"const c = {api_key: ("hunter2-node")}"#,
        "hunter2-node",
    ),
    (
        "ruby_q",
        "ruby",
        "-e",
        "token = %q(hunter2-ruby)",
        "hunter2-ruby",
    ),
    (
        "ruby_big_q",
        "ruby",
        "-e",
        "token = %Q(hunter2-ruby-big)",
        "hunter2-ruby-big",
    ),
    (
        "nodemon",
        "nodemon",
        "-e",
        "password=hunter2-nodemon",
        "hunter2-nodemon",
    ),
    (
        "bundle",
        "bundle",
        "-e",
        "token=hunter2-bundle",
        "hunter2-bundle",
    ),
    (
        "perl_q",
        "perl",
        "-e",
        "$password = q{hunter2-perl}",
        "hunter2-perl",
    ),
    (
        "perl_qq",
        "perl",
        "-e",
        "$password = qq{hunter2-perl-qq}",
        "hunter2-perl-qq",
    ),
    (
        "perl_paren",
        "perl",
        "-e",
        "$password = q(hunter2-perl-paren)",
        "hunter2-perl-paren",
    ),
    (
        "perl_bracket",
        "perl",
        "-e",
        "$password = q[hunter2-perl-bracket]",
        "hunter2-perl-bracket",
    ),
    (
        "perl_angle",
        "perl",
        "-e",
        "$password = q<hunter2-perl-angle>",
        "hunter2-perl-angle",
    ),
    (
        "perl_slash",
        "perl",
        "-e",
        "$password = q/hunter2-perl-slash/",
        "hunter2-perl-slash",
    ),
    (
        "perl_dq",
        "perl",
        "-e",
        r#"my $token = "hunter2-perl-dq";"#,
        "hunter2-perl-dq",
    ),
    (
        "php_dq",
        "php",
        "-r",
        r#"$password = "hunter2-php";"#,
        "hunter2-php",
    ),
    // A variable glued to a key is expanded into it, never assigned.
    (
        "glued_braced",
        "bash",
        "-c",
        r#"curl -d "password${ENV}=hunter2-a" https://x"#,
        "hunter2-a",
    ),
    (
        "glued_braced_lines",
        "bash",
        "-c",
        "set -e\ncurl -d \"password${ENV}=hunter2-a\" https://x\n",
        "hunter2-a",
    ),
    (
        "glued_plain",
        "bash",
        "-c",
        r#"eval "api_key$N=hunter2-b""#,
        "hunter2-b",
    ),
    (
        "glued_plain_lines",
        "bash",
        "-c",
        "set -e\neval \"api_key$N=hunter2-b\"\n",
        "hunter2-b",
    ),
    // Compound assignments.
    (
        "php_concat",
        "php",
        "-r",
        r#"$password .= "hunter2-c";"#,
        "hunter2-c",
    ),
    (
        "php_coalesce",
        "php",
        "-r",
        r#"$password ??= "hunter2-d";"#,
        "hunter2-d",
    ),
    (
        "perl_defined_or",
        "perl",
        "-e",
        r#"$password //= "hunter2-e";"#,
        "hunter2-e",
    ),
    (
        "perl_or",
        "perl",
        "-e",
        r#"$password ||= "hunter2-f";"#,
        "hunter2-f",
    ),
    (
        "perl_plus",
        "perl",
        "-e",
        r#"$password += "hunter2-plus";"#,
        "hunter2-plus",
    ),
    (
        "perl_braced",
        "perl",
        "-e",
        r#"${password} = "hunter2-g";"#,
        "hunter2-g",
    ),
    // An escaped sigil: a heredoc or a nested command.
    (
        "heredoc_escaped",
        "bash",
        "-c",
        "set -e\nphp <<EOF\n\\$password = \"hunter2-j\";\nEOF\n",
        "hunter2-j",
    ),
    (
        "nested_escaped",
        "bash",
        "-c",
        r#"ssh prod "perl -e '\$password = \"hunter2-k\";'""#,
        "hunter2-k",
    ),
    // Any statement boundary.
    (
        "chained",
        "php",
        "-r",
        r#"$a=$password="hunter2-l";"#,
        "hunter2-l",
    ),
    (
        "after_paren",
        "php",
        "-r",
        r#"if($x)$password="hunter2-m";"#,
        "hunter2-m",
    ),
    (
        "after_or",
        "perl",
        "-e",
        r#"$x||$password="hunter2-n";"#,
        "hunter2-n",
    ),
    (
        "after_brace",
        "php",
        "-r",
        r#"if($x){}$password="hunter2-o";"#,
        "hunter2-o",
    ),
    (
        "after_comment",
        "php",
        "-r",
        r#"/*c*/$password="hunter2-p";"#,
        "hunter2-p",
    ),
    // One token after a header or a flag.
    (
        "bearer_assigned",
        "bash",
        "-c",
        r#"curl -H "Authorization: Bearer $P=hunter2-q" https://x"#,
        "hunter2-q",
    ),
    (
        "flag_assigned",
        "bash",
        "-c",
        "tool --api-key $P=hunter2-r",
        "hunter2-r",
    ),
    (
        "cookie_assigned",
        "bash",
        "-c",
        r#"curl -H "Cookie: $session_id=hunter2-s" https://x"#,
        "hunter2-s",
    ),
    // A default-value expansion.
    (
        "default_value",
        "bash",
        "-c",
        "echo ${password:=hunter2-t}",
        "hunter2-t",
    ),
    (
        "default_value_lines",
        "bash",
        "-c",
        "set -e\necho ${password:=hunter2-t}\n",
        "hunter2-t",
    ),
    // Glued after a variable glued itself.
    (
        "glued_twice",
        "bash",
        "-c",
        r#"curl -d "password${A}${B}=hunter2-u" https://x"#,
        "hunter2-u",
    ),
];

/// A variable assigned right after a header or a secret option is one token
/// with its value: the argument is masked whole.
#[test]
fn a_variable_assigned_after_a_header_or_a_flag_is_masked() {
    assert_eq!(
        masked_args("tool", &["--api-key", "$P=hunter2-r"]),
        ["--api-key", REDACTED]
    );
    for header in [
        "Cookie: $session_id=hunter2-s",
        "Authorization: Bearer $P=hunter2-q",
    ] {
        assert_eq!(
            masked_args("curl", &["-H", header]),
            ["-H", REDACTED],
            "{header}"
        );
    }
    let glued = r#"curl -d "password_$ENV=hunter2-v" https://x"#;
    assert_eq!(masked_args("bash", &["-c", glued]), ["-c", REDACTED]);
}

/// The reading without variables and the assignment reading: a line either
/// flags is masked whole, as an argument and as a command line.
fn flagged_by(line: &str) -> (bool, bool) {
    let first = literal_part(&without_shell_variables(line));
    (suspicious(&first), assigned_suspicious(line, &first))
}

#[test]
fn a_line_the_reading_without_variables_alone_flags_stays_masked() {
    let line = "echo password $X=hunter2-aa";
    assert_eq!(flagged_by(line), (true, false));
    assert_eq!(masked_args("bash", &["-c", line]), ["-c", REDACTED]);
    assert_eq!(masked_line(line), REDACTED);
}

#[test]
fn a_line_the_assignment_reading_alone_flags_is_masked() {
    let line = "set -e\nphp <<EOF\n\\$password = \"hunter2-j\";\nEOF\n";
    assert_eq!(flagged_by(line), (false, true));
    assert_eq!(masked_args("bash", &["-c", line]), ["-c", REDACTED]);
    assert_eq!(masked_line(line), REDACTED);
}

#[test]
fn a_script_argument_holding_a_secret_is_masked_whole() {
    let kept: Vec<String> = SCRIPT_SECRETS
        .iter()
        .filter_map(|(case, command, flag, script, secret)| {
            let args = masked_args(command, &[flag, script]);
            (args[1] != REDACTED).then(|| format!("{case} ({secret}): {:?}", args[1]))
        })
        .collect();
    assert!(kept.is_empty(), "{kept:#?}");
}

#[test]
fn a_secret_option_in_a_script_line_never_stays_in_clear() {
    let script = "echo start\ncurl -su admin:hunter2 http://x\n";
    assert_eq!(masked_args("sh", &["-c", script])[1], REDACTED);
    let python = "import os\nos.system('mysql -uroot -phunter2')\n";
    assert_eq!(masked_args("python3", &["-c", python])[1], REDACTED);
}

#[test]
fn a_standalone_secret_argument_is_still_masked() {
    assert_eq!(
        masked_args("tool", &["--token", "abc123def456ghi"]),
        ["--token", REDACTED]
    );
    assert_eq!(masked_args("tool", &["TOKEN=abc123def456ghi"]), [REDACTED]);
}

/// KT-2599 — a value beside a secret's name, without a plain assignment.
#[test]
fn a_value_compared_listed_or_under_a_completed_key_is_masked() {
    // The value and the name further apart than a bracket is looked for.
    let far = format!(
        "hash_equals(\"hunter2-x\", f({}), $password);",
        "$a, ".repeat(200)
    );
    for (command, flag, script) in [
        ("perl", "-e", r#"my ($u, $password) = ("a", "hunter2-x");"#),
        ("perl", "-e", "my ($u, $password) = qw(a hunter2-x);"),
        ("perl", "-e", r#"if ($password eq "hunter2-x") {}"#),
        ("php", "-r", r#"if ($password === "hunter2-x") {}"#),
        ("php", "-r", r#"if ("hunter2-x" == $password) {}"#),
        ("php", "-r", r#"if ($cfg["password"] === "hunter2-x") {}"#),
        ("php", "-r", r#"[$u, $password] = ["a", "hunter2-x"];"#),
        (
            "php",
            "-r",
            r#"list($u, $password) = array("a", "hunter2-x");"#,
        ),
        ("php", "-r", r#"hash_equals("hunter2-x", $password);"#),
        ("php", "-r", r#"define("PASSWORD", "hunter2-x");"#),
        ("node", "-e", r#"const [u, password] = ["a", "hunter2-x"]"#),
        ("node", "-e", r#"if (process.env.TOKEN !== "hunter2-x") {}"#),
        ("bash", "-c", r#"[ "$PASSWORD" = "hunter2-x" ] || exit 1"#),
        ("bash", "-c", "[[ $PASSWORD == hunter2-x ]] || exit 1"),
        (
            "bash",
            "-c",
            r#"ssh prod "[ \"\$PASSWORD\" = \"hunter2-x\" ]""#,
        ),
        (
            "bash",
            "-c",
            r#"curl -d "api-key-$ENV=hunter2-x" https://x"#,
        ),
        (
            "bash",
            "-c",
            r#"curl -d "db.password.$ENV=hunter2-x" https://x"#,
        ),
        (
            "bash",
            "-c",
            r#"curl -d "db.password.${ENV}.v2=hunter2-x" https://x"#,
        ),
        ("tool", "run", "--script=$password=hunter2-x"),
        // KT-2638 — a name or a value held in a call, an index or a nested list.
        ("php", "-r", r#"if ("hunter2-x" === getenv("PASSWORD")) {}"#),
        ("php", "-r", r#"if (getenv("PASSWORD") === "hunter2-x") {}"#),
        ("php", "-r", r#"if ("hunter2-x" == $cfg[ "password" ]) {}"#),
        ("php", "-r", r#"if ($cfg[ "password" ] == "hunter2-x") {}"#),
        ("perl", "-e", "if (q(hunter-x) eq $password) {}"),
        ("perl", "-e", "if ($password eq q{hunter-x}) {}"),
        (
            "php",
            "-r",
            r#"[$u, $cfg["password"]] = ["a", "hunter2-x"];"#,
        ),
        (
            "php",
            "-r",
            r#"[$cfg["password"], $u] = ["hunter2-x", "a"];"#,
        ),
        (
            "php",
            "-r",
            "hash_equals(\n  \"hunter2-x\",\n  $password\n);",
        ),
        ("php", "-r", r#"hash_equals(trim("hunter2-x"), $password);"#),
        ("php", "-r", r#"hash_equals(")hunter2-x", $password);"#),
        ("php", "-r", &far),
    ] {
        assert_eq!(
            masked_args(command, &[flag, script])[1],
            REDACTED,
            "{script}"
        );
        assert_eq!(masked_line(script), REDACTED, "{script}");
    }
}

/// Any text is read, in a time that grows with its length.
#[test]
fn the_reading_beside_a_name_takes_any_text() {
    for text in [
        "x\u{a0}$password\u{a0}== \u{a0}\"hunter2-é\"",
        "é\u{2003}token\u{2003}!= hunter2é",
        "\"== '",
        "==",
        "password ==",
        "(password)=é",
        "== \"é",
    ] {
        value_beside_a_name(text);
    }
    assert!(value_beside_a_name("x\u{a0}$password == \"hunter2-é\""));
    let start = std::time::Instant::now();
    for unit in [
        "a==",
        "\"==",
        "token==\"",
        "(a)=",
        "a-$b",
        "define(",
        "[\"a\"]=",
    ] {
        value_beside_a_name(&unit.repeat(100_000));
    }
    assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
}

/// The same shapes with no value to hide stay readable.
#[test]
fn a_comparison_or_a_list_without_a_value_is_kept() {
    for (command, flag, script) in [
        ("php", "-r", "if ($token == null) {}"),
        ("php", "-r", r#"if ($token === "") {}"#),
        ("php", "-r", r#"if ($page === "home-2026") {}"#),
        ("php", "-r", "if ($token === hash256($x)) {}"),
        ("perl", "-e", "my ($u, $password) = @ARGV;"),
        ("perl", "-e", r#"my ($u, $password) = split(":", $x);"#),
        (
            "perl",
            "-e",
            r#"my ($u, $password) = ($ENV{"DB_USER"}, $ENV{"DB_PASS"});"#,
        ),
        ("node", "-e", "const [u, password] = process.argv.slice(2)"),
        ("bash", "-c", r#"[ "$TOKEN" = "" ] && exit 1"#),
        ("bash", "-c", r#"[ "$TOKEN" = "$OTHER" ] && exit 1"#),
        ("bash", "-c", r#"curl -d "page-$ENV=home2026" https://x"#),
        ("bash", "-c", r#"curl -d "api-key-$ENV=$KEY" https://x"#),
        ("tool", "run", "--script=$password"),
        ("php", "-r", r#"if ($token === getenv("EXPECTED")) {}"#),
        (
            "php",
            "-r",
            r#"if ($token === $request->get("x-token")) {}"#,
        ),
        ("php", "-r", "strcmp($a, $b);\necho \"password ok 1\";"),
    ] {
        assert_eq!(masked_args(command, &[flag, script])[1], script);
    }
}

/// A script reading the environment reads as before the `$name =` reading:
/// a reference alone is kept, a line the key-value reader flags is masked.
#[test]
fn an_environment_reference_in_a_script_reads_as_before() {
    for (script, kept) in [
        (r#"curl -H "Authorization: Bearer $TOKEN" https://x"#, true),
        (
            "set -e\ncurl -H \"Authorization: Bearer $TOKEN\" https://x\n",
            true,
        ),
        ("password=$PASSWORD", true),
        ("password=$PASSWORD ./run.sh", false),
        ("set -e\npassword=$PASSWORD ./run.sh\n", false),
    ] {
        let expected = if kept { script } else { REDACTED };
        assert_eq!(
            masked_args("bash", &["-c", script]),
            ["-c", expected],
            "{script}"
        );
    }
    assert_eq!(
        masked_args("tool", &["password=$PASSWORD"]),
        ["password=$PASSWORD"]
    );
}

/// The same reading on a Quick Exec's arguments and a step's setup command.
#[test]
fn a_quick_exec_or_setup_script_holding_a_secret_is_masked_whole() {
    let mut qe = exec(&["-r", r#"$password .= "hunter2-qe";"#]);
    qe.command = "php".into();
    redact_quick_exec(&mut qe, &mut vec![]).unwrap();
    assert_eq!(qe.args, ["-r", REDACTED]);
    let mut step = WorkflowStep {
        name: "run".into(),
        exec_setup_command: Some("perl".into()),
        exec_setup_args: vec!["-e".into(), r#"$password ||= "hunter2-setup";"#.into()],
        ..WorkflowStep::default()
    };
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut vec![]);
    assert_eq!(step.exec_setup_args, ["-e", REDACTED]);
}

/// The redactor a failed plugin call's answer goes through
/// (`tool_trace::safe_excerpt`), on the header and URL shapes it must mask.
#[test]
fn the_audit_redactor_masks_header_and_url_credentials_across_lines() {
    let kept: Vec<String> = [
        ("Authorization: Bearer hunter2-bearer", "hunter2-bearer"),
        (
            "Authorization: Basic aHVudGVyMi1iYXNpYw==",
            "aHVudGVyMi1iYXNpYw==",
        ),
        ("Cookie: sid=hunter2-cookie; theme=dark", "hunter2-cookie"),
        ("X-Api-Key: hunter2-xapikey", "hunter2-xapikey"),
        (
            "GET https://user:hunter2-userinfo@mcp.local/x failed",
            "hunter2-userinfo",
        ),
        ("dial postgres://u:hunter2-pg@db.local/app", "hunter2-pg"),
    ]
    .iter()
    .filter_map(|(line, secret)| {
        let text = format!("### Error\n{line}\nretry later");
        let (out, _) = crate::core::redact::redact_for_audit_artifact(&text);
        out.contains(secret).then(|| format!("{line} -> {out:?}"))
    })
    .collect();
    assert!(kept.is_empty(), "{kept:#?}");
}

/// A shell line held in one argument hides its options from the
/// element-by-element reading: each argument is also read as a line.
#[test]
fn a_secret_flag_inside_one_shell_argument_is_masked() {
    for line in [
        "tool --token abc123",
        "tool --password=hunter2 run",
        "DATABASE_URL=postgres://u:hunter2@db cargo test",
        "DB_PASSWORD=hunter2 make migrate",
    ] {
        assert_eq!(masked_args("sh", &["-c", line]), ["-c", REDACTED], "{line}");
    }
    for line in [
        "tool --token {{vars.token}} run",
        "tool --token $API_TOKEN",
        "cargo test -p kronn",
        "tool --max-tokens 512",
    ] {
        assert_eq!(masked_args("sh", &["-c", line]), ["-c", line], "{line}");
    }
}

/// Short options that take a password: `-p` only for the programs
/// whose `-p` is one (elsewhere it is a port, a package or a parent dir), and
/// `-u user:password`.
#[test]
fn short_password_options_are_masked_and_ordinary_short_options_kept() {
    assert_eq!(
        masked_args("sshpass", &["-p", "hunter2", "ssh", "host"]),
        ["-p", REDACTED, "ssh", "host"]
    );
    assert_eq!(
        masked_args("mysql", &["-uroot", "-pS3cret", "app"]),
        ["-uroot", REDACTED, "app"]
    );
    assert_eq!(
        masked_args("redis-cli", &["-a", "hunter2", "ping"]),
        ["-a", REDACTED, "ping"]
    );
    assert_eq!(
        masked_args("curl", &["-u", "admin:hunter2", "https://example.test"]),
        ["-u", REDACTED, "https://example.test"]
    );
    assert_eq!(
        masked_args("curl", &["--user=admin:hunter2"]),
        [REDACTED],
        "`user` names no secret, `user:password` is one"
    );
    for (command, args) in [
        (
            "docker",
            &["run", "-p", "8080:80", "-u", "1000:1000", "img"][..],
        ),
        ("ssh", &["-p", "22", "host"]),
        ("mkdir", &["-p", "/srv/data"]),
        ("cargo", &["test", "-p", "kronn"]),
        ("mysql", &["-u", "root", "-h", "db", "-P", "3306"]),
    ] {
        assert_eq!(masked_args(command, args), args, "{command} {args:?}");
    }

    let mut found = vec![];
    for line in [
        "sshpass -p hunter2 ssh host",
        "curl -u admin:hunter2 https://example.test",
        "mysql -uroot -pS3cret app",
        "/usr/bin/sshpass -phunter2 ssh host",
    ] {
        let mut step = WorkflowStep {
            name: "hook".into(),
            exec_setup_command: Some(line.into()),
            ..WorkflowStep::default()
        };
        redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
        assert_eq!(step.exec_setup_command.as_deref(), Some(REDACTED), "{line}");
    }
    for line in [
        "docker run -p 8080:80 -u 1000:1000 img",
        "ssh -p 22 host",
        "cargo test -p kronn",
        "mysql -u root -p",
    ] {
        let mut step = WorkflowStep {
            name: "hook".into(),
            exec_setup_command: Some(line.into()),
            ..WorkflowStep::default()
        };
        redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
        assert_eq!(step.exec_setup_command.as_deref(), Some(line), "{line}");
    }
}

/// `scheme://user:password@host` is a credential wherever it is
/// typed: a command, an argument, a prompt, an endpoint path, a JSON leaf.
#[test]
fn credentials_in_urls_are_masked_in_every_kind_of_field() {
    let url = "postgres://app:hunter2@db.example.test:5432/app";
    let https = "https://deploy:hunter2@git.example.test/repo.git";
    let mut step = WorkflowStep {
        name: "everything".into(),
        prompt_template: format!("Read the rows from {url} then summarise"),
        exec_command: Some("psql".into()),
        exec_args: vec![url.into(), "-c".into(), "select 1".into()],
        exec_setup_command: Some(format!("git clone {https}")),
        api_endpoint_path: Some(format!("/proxy/{https}")),
        json_data_payload: Some(json!({ "dsn": url, "rows": 10 })),
        api_query: Some(HashMap::from([("target".to_string(), https.to_string())])),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(step.prompt_template, REDACTED);
    assert_eq!(step.exec_args, [REDACTED, "-c", "select 1"]);
    assert_eq!(step.exec_setup_command.as_deref(), Some(REDACTED));
    assert_eq!(step.api_endpoint_path.as_deref(), Some(REDACTED));
    assert_eq!(step.json_data_payload.unwrap()["dsn"], REDACTED);
    assert_eq!(step.api_query.unwrap()["target"], REDACTED);
    let text = format!("{found:?}");
    assert!(!text.contains("hunter2"), "the value never leaves");

    // A URL without a password is an address, not a secret.
    let mut plain = WorkflowStep {
        name: "plain".into(),
        prompt_template: "Fetch https://api.example.test/v1/items?page=2".into(),
        exec_setup_command: Some("git clone https://git.example.test/repo.git".into()),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut plain), &mut found);
    assert!(found.is_empty(), "{found:?}");
}

/// A Quick API's endpoint path and a Quick Exec's command are read
/// like the same fields of a step.
#[test]
fn a_quick_api_path_and_a_quick_exec_command_are_read_like_a_step() {
    let mut qa = api(&[], &[], None);
    qa.api_endpoint_path = "/v1/hook/sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD".into();
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    assert_eq!(qa.api_endpoint_path, REDACTED);
    assert_eq!(found[0].field, "api_endpoint_path");

    for command in [
        "deploy --token abc123",
        "DATABASE_URL=postgres://u:hunter2@db deploy",
    ] {
        let mut qe = exec(&[]);
        qe.command = command.into();
        let mut found = vec![];
        redact_quick_exec(&mut qe, &mut found).unwrap();
        assert_eq!(qe.command, REDACTED, "{command}");
        assert_eq!(found[0].field, "command");
    }
}

/// Free text is read for the shapes of a secret only: a sentence
/// that names an option keeps its wording.
#[test]
fn ordinary_prompts_and_commands_stay_as_typed() {
    let prompts = [
        "Pass --token to the CLI, never the value itself.",
        "Use `mysql -p` to be prompted for the password.",
        "Run cargo test -p kronn and report the failures.",
        "Summarise {{steps.fetch.output}} for the token budget review.",
        "Set the password field to {{vars.password}} and the auth header to Bearer {{connection.token}}.",
    ];
    for prompt in prompts {
        let mut step = WorkflowStep {
            name: "agent".into(),
            prompt_template: prompt.into(),
            gate_message: Some(prompt.into()),
            ..WorkflowStep::default()
        };
        let mut found = vec![];
        redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
        assert!(found.is_empty(), "{prompt}: {found:?}");
        assert_eq!(step.prompt_template, prompt);
    }
    // A literal after a secret option is masked in a prompt too.
    let mut step = WorkflowStep {
        name: "agent".into(),
        prompt_template: "Call the tool with --token abc123 and report".into(),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(step.prompt_template, REDACTED);
}

/// The fields of the workflow itself, a validation command and a
/// bundled Quick Prompt, with the names the export reports them under.
#[test]
fn workflow_level_fields_validations_and_quick_prompts_are_masked() {
    let mut workflow: Workflow = serde_json::from_value(json!({
        "id": "wf-1", "name": "Nightly", "project_id": null,
        "trigger": {
            "type": "Watch", "api_endpoint_path": "/feed",
            "api_query": { "token": "abc123", "since": "{{last}}" },
            "interval": "*/5 * * * *",
        },
        "steps": [{
            "name": "delegate",
            "delegate_subtasks": {
                "parent_task": "KT-1",
                "validations": [
                    { "command": "DATABASE_URL=postgres://u:hunter2@db cargo test" },
                    { "command": "cargo test -p kronn" },
                ],
            },
        }],
        "actions": [{ "type": "CommentIssue", "body_template": "key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD" }],
        "safety": { "sandbox": false, "require_approval": false },
        "workspace_config": { "hooks": {
            "after_create": "pnpm install",
            "before_run": "npm config set //registry.example.test/:_authToken=npm_abcdefghijklmnopqrstuvwxyz0123456789",
            "after_run": "sshpass -p hunter2 scp out host:",
        } },
        "concurrency_limit": null,
        "variables": [{
            "name": "env", "label": "Env", "placeholder": "--password=hunter2",
            "control": { "type": "select", "options": [{ "value": "prod", "label": "Prod" }], "default_value": "prod" },
        }],
        "enabled": true,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
    }))
    .unwrap();
    let mut found = vec![];
    redact_workflow(&mut workflow, &mut found).unwrap();
    let mut fields: Vec<_> = found
        .iter()
        .map(|field| format!("{}:{}:{}", field.kind, field.name, field.field))
        .collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            "workflow:Nightly:actions.0.body_template",
            "workflow:Nightly:trigger.api_query.token",
            "workflow:Nightly:variables.0.placeholder",
            "workflow:Nightly:workspace_config.hooks.after_run",
            "workflow:Nightly:workspace_config.hooks.before_run",
            "workflow_step:Nightly › delegate:delegate_subtasks.validations.0.command",
        ]
    );
    let hooks = &workflow.workspace_config.as_ref().unwrap().hooks;
    assert_eq!(hooks.after_create.as_deref(), Some("pnpm install"));
    let validations = &workflow.steps[0]
        .delegate_subtasks
        .as_ref()
        .unwrap()
        .validations;
    assert_eq!(validations[1].command, "cargo test -p kronn");
    let text = serde_json::to_string(&workflow).unwrap();
    assert!(!text.contains("hunter2") && !text.contains("abc123") && !text.contains("sk-ant"));
    assert!(text.contains("{{last}}"), "a reference stays as typed");

    let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
    prompt.prompt_template =
        "Audit with key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD".into();
    prompt.description = "Audits {{repo}}".into();
    let mut found = vec![];
    redact_quick_prompt(&mut prompt, &mut found).unwrap();
    assert_eq!(prompt.prompt_template, REDACTED);
    assert_eq!(prompt.description, "Audits {{repo}}");
    assert!(found
        .iter()
        .any(|field| field.kind == "quick_prompt" && field.field == "prompt_template"));
}

// ─── Structural proof ─────────────────────────────────────────────
//
// Fixtures where every field of a Workflow, a Quick Prompt, a Quick API and a
// Quick Exec holds a value (checked against the TypeScript declarations the
// types derive), then every string an export scans replaced by a canary
// secret: none may survive the export redaction.

const DATE: &str = "2026-01-01T00:00:00Z";

fn agent() -> Value {
    json!({ "agent": "Codex", "model": "gpt-5", "connection_id": "conn-1", "reasoning_effort": "low" })
}

fn agent_settings() -> Value {
    json!({
        "model": "claude-opus-4", "tier": "reasoning", "connection_id": "conn-1",
        "reasoning_effort": "high", "max_tokens": 4096, "owner_browser": true,
        "tools": { "cli": ["Read"], "kronn_internal": ["disc_get"] },
        "fallback": [{ "agent": "Codex", "model": "gpt-5", "mode": "standard" }],
    })
}

fn prompt_variables() -> Value {
    json!([{
        "name": "ticket", "label": "Ticket", "placeholder": "ABC-1",
        "description": "Ticket key", "required": true, "pattern": "^[A-Z]+-[0-9]+$",
        "source": "user_input", "source_ref": "<env.TICKET>", "allow_manual_override": true,
        "control": {
            "type": "select",
            "options": [{ "value": "a", "label": "A", "enabled": true }],
            "default_value": "a",
        },
    }])
}

/// The variants of `PaginationSpec` that carry fields.
fn pagination(variant: usize) -> Value {
    [
        json!({ "type": "Offset", "start_param": "start", "limit_param": "limit", "limit": 50, "total_path": "$.total", "max_pages": 3 }),
        json!({ "type": "Cursor", "cursor_param": "cursor", "next_path": "$.next", "max_pages": 3 }),
        json!({ "type": "LinkHeader", "page_size_param": "per_page", "page_size": 100, "max_pages": 3 }),
        json!({ "type": "Page", "page_param": "page", "page_size_param": "size", "page_size": 10, "has_more_path": "$.more", "max_pages": 3 }),
        json!({ "type": "Auto", "max_pages": 3 }),
    ][variant % 5]
        .clone()
}

/// A step with every field set; `variant` picks the variants of its enums.
fn full_step(variant: usize) -> Value {
    let pages = pagination(variant);
    let shadow_prompt = if variant.is_multiple_of(2) {
        json!({ "type": "inline", "template": "Review it" })
    } else {
        json!({ "type": "quick_prompt", "id": "qp-1", "version": 2 })
    };
    let agent_part = json!({
        "id": format!("step-{variant}"), "name": format!("step_{variant}"),
        "step_type": { "type": "Agent" }, "description": "Describe", "agent": "ClaudeCode",
        "prompt_template": "Do it", "mode": { "type": "Normal" },
        "output_format": { "type": "TypedSchema", "schema": { "type": "object", "description": "out" }, "on_invalid": "Fail" },
        "mcp_config_ids": ["mcp-1"], "agent_settings": agent_settings(),
        "on_result": [{ "contains": "DONE", "action": { "type": "Goto", "step_name": "step_0", "max_iterations": 2 } }],
        "on_timeout": { "type": "Goto", "step_name": "step_0", "max_iterations": 1 },
        "stall_timeout_secs": 60, "max_duration_secs": 900, "retry": { "max_retries": 2, "backoff": "linear" }, "delay_after_secs": 5,
        "skill_ids": ["skill-1"], "external_effect": true,
        "shadows": [{
            "id": "sh", "label": "Shadow", "enabled": true, "project_ids": ["proj-1"], "sample_every": 2,
            "agent": agent(), "prompt": shadow_prompt, "skills": { "custom-x": "custom-x@3" },
            "quick_prompt_versions": { "qp-1": 2 },
            "budget": { "max_tokens": 100, "max_duration_secs": 60, "max_cost_usd": 0.5 },
        }],
        "shadow_merge": { "enabled": true, "shadows": ["sh"], "timeout_secs": 60, "agent": agent() },
        "profile_ids": ["prof-1"], "directive_ids": ["dir-1"],
    });
    let batch = json!({
        "batch_quick_prompt_id": "qp-1", "batch_items_from": "{{steps.a.data}}",
        "batch_wait_for_completion": true, "batch_max_items": 3, "batch_workspace_mode": "Isolated",
        "batch_chain_prompt_ids": ["qp-2"], "batch_concurrent_limit": 2,
        "quick_api_id": "qa-1", "quick_prompt_id": "qp-1", "quick_prompt_version": 2,
        "quick_prompt_variables": { "topic": "news" },
    });
    let calls = json!({
        "notify_config": { "url": "https://hooks.example.test/x", "method": "POST", "headers": { "X-Trace": "1" }, "body_template": "done" },
        "api_plugin_slug": "api-github", "api_config_id": "cfg-1", "api_endpoint_path": "/repos",
        "api_method": "GET", "api_path_params": { "owner": "o" }, "api_query": { "q": "x" },
        "api_headers": { "Accept": "application/json" }, "api_body": { "q": "x", "nested": ["y"] },
        "api_extract": { "path": "$.items", "fallback": { "items": ["none"] }, "fail_on_empty": true },
        "api_pagination": pages, "api_timeout_ms": 1000, "api_max_retries": 1,
        "api_output_var": "out", "api_response": { "type": "Binary", "accept": ["image/png"], "max_bytes": 1024 },
        "gate_message": "Approve?", "gate_request_changes_target": "step_0",
        "gate_request_changes_targets": ["step_0", "step_1"],
        "gate_notify_url": "https://hooks.example.test/gate", "gate_checkpoint_before": true,
        "gate_auto_approve_after_secs": 60,
    });
    let exec = json!({
        "exec_command": "tool", "exec_args": ["--flag", "value"], "exec_timeout_secs": 60,
        "exec_setup_command": "setup", "exec_setup_args": ["--quiet"], "exec_stdin": "input",
        "exec_script_files": [{ "path": "scripts/run.sh", "sha256": "abc" }],
        "exec_unmodelled_args_approved": true, "exec_agent_written": true,
        "exec_approved_by_trust": true, "exec_agent_lines": ["main"],
        "json_data_payload": { "k": "v" },
    });
    let data = json!({
        "collect_api_data": {
            "sources": [{
                "alias": "stats", "quick_api_id": "qa-1", "quick_exec_id": "qe-1",
                "quick_exec": { "command": "curl", "args": ["-s"], "timeout_secs": 10, "output_format": "text" },
                "required": true, "variables": { "page": "1" },
            }],
            "concurrent_limit": 2,
        },
        "transform_data": {
            "input_from": "steps.a.data",
            "fields": [{ "target": "t", "source": "$.a", "operation": "sum", "fallback": { "v": "0" }, "value_type": "number" }],
        },
        "page_publish": {
            "page_id": "page-1",
            "writes": [{ "dataset": "ds", "operation": "append", "value_from": "steps.a.data", "observed_at": "steps.a.at", "dedupe_key": "id", "key_field": "id" }],
        },
        "task_board": { "tag": "kt", "operation": "add", "task": "t", "before": "b", "column": "c", "title": "T", "description": "D", "tags": "x", "done_limit": 3 },
        "decide": {
            "state": "s",
            "questions": [{ "id": "q1", "kind": "choice", "instructions": "Pick", "options": { "a": "A" }, "levels": ["low"] }],
            "min_confidence": 0.5, "model": "m", "connection_id": "c",
        },
    });
    let delegation = json!({
        "sub_workflow_id": "wf-2", "sub_workflow_foreach_file": ".kronn/tasks.json",
        "sub_workflow_variables": { "k": "v" },
        "multi_agent_review": { "reviewer_agent": "Codex", "reviewer_tier": "reasoning", "debate_prompt": "Debate", "max_rounds": 2 },
        "room_id": "room-1", "read_only_repos": ["/repo"],
        "delegate_subtasks": {
            "parent_task": "KT-1",
            "worker_map": { "worker:x": { "agent": "Codex", "tier": "economy", "model": "gpt-5" } },
            "default_worker": { "agent": "Codex", "tier": "economy", "model": "gpt-5" },
            "concurrency": 2, "max_review_rounds": 3,
            "validations": [{ "command": "cargo test", "quick_exec_id": "qe-1", "timeout_secs": 60 }],
            "target_branch": "main", "timeout_secs": 60,
        },
    });
    let mut step = Map::new();
    for part in [agent_part, batch, calls, exec, data, delegation] {
        let Value::Object(part) = part else {
            unreachable!()
        };
        step.extend(part);
    }
    Value::Object(step)
}

/// One workflow per trigger variant, every other field set.
fn workflow_fixtures() -> Vec<Value> {
    let triggers = [
        json!({ "type": "Cron", "schedule": "0 7 * * *", "timezone": "Europe/Paris" }),
        json!({ "type": "Tracker", "source": { "type": "GitHub", "owner": "o", "repo": "r" }, "query": "is:open", "labels": ["bug"], "interval": "5m" }),
        json!({ "type": "Manual" }),
        json!({
            "type": "Watch", "quick_api_id": "qa-1", "api_plugin_slug": "api-x", "api_config_id": "cfg",
            "api_endpoint_path": "/feed", "api_query": { "since": "1" }, "interval": "*/5 * * * *",
            "timezone": "UTC", "detection": { "type": "JsonPath", "path": "$.etag" },
        }),
    ];
    triggers
        .into_iter()
        .map(|trigger| {
            json!({
                "id": "wf-1", "name": "Nightly", "project_id": "proj-1", "trigger": trigger,
                "steps": (0..5).map(full_step).collect::<Vec<_>>(),
                "actions": [
                    { "type": "CreatePr", "title_template": "T", "body_template": "B", "branch_template": "br" },
                    { "type": "CommentIssue", "body_template": "B" },
                    { "type": "UpdateTrackerStatus", "status": "done" },
                    { "type": "CreateIssue", "title_template": "T", "body_template": "B" },
                ],
                "safety": { "sandbox": true, "max_files": 10, "max_lines": 100, "require_approval": true },
                "workspace_config": {
                    "hooks": { "after_create": "pnpm install", "before_run": "make prep", "after_run": "make clean", "before_remove": "make purge" },
                    "require_isolation": true, "main_tree_read_only": true, "base_ref": "main",
                },
                "concurrency_limit": 2, "concurrency_key": "{{ticketKey}}",
                "guards": { "timeout_seconds": 60, "max_llm_calls": 5, "loop_detection_max_revisits": 3 },
                "artifacts": { "plan": { "path": ".kronn/plan.md", "format": "markdown" } },
                "on_failure": [full_step(0)], "exec_allowlist": ["tool"],
                "variables": prompt_variables(), "enabled": true, "pinned": true,
                "project_scope": { "type": "Projects", "project_ids": ["proj-2"] },
                "retention": { "no_op_hours": 1, "success_days": 2, "failure_days": 3 },
                "refs": { "page": { "kind": "page", "id": "page-1" } },
                "created_at": DATE, "updated_at": DATE,
            })
        })
        .collect()
}

fn quick_prompt_fixture() -> Value {
    json!({
        "id": "qp-1", "name": "Audit", "icon": "search", "prompt_template": "Audit {{repo}}",
        "variables": prompt_variables(), "agent": "ClaudeCode", "connection_id": "conn-1",
        "project_id": "proj-1", "skill_ids": ["skill-1"], "profile_ids": ["prof-1"],
        "directive_ids": ["dir-1"], "tier": "reasoning", "agent_settings": agent_settings(),
        "description": "Audits a repo", "pinned": true, "created_at": DATE, "updated_at": DATE,
    })
}

/// One Quick API per pagination variant.
fn quick_api_fixtures() -> Vec<Value> {
    (0..5).map(quick_api_fixture).collect()
}

fn quick_api_fixture(variant: usize) -> Value {
    json!({
        "id": "qa-1", "name": "Feed", "icon": "rss", "description": "Feed", "project_id": "proj-1",
        "api_plugin_slug": "api-x", "api_config_id": "cfg-1", "api_endpoint_path": "/feed",
        "api_method": "GET", "api_query": { "q": "x" }, "api_path_params": { "id": "1" },
        "api_headers": { "Accept": "application/json" }, "api_body": { "q": "x" },
        "api_extract": { "path": "$.a", "fallback": { "a": "b" }, "fail_on_empty": true },
        "api_pagination": pagination(variant), "api_timeout_ms": 100, "api_max_retries": 1, "variables": prompt_variables(),
        "profile_ids": ["prof-1"], "directive_ids": ["dir-1"], "pinned": true,
        "created_at": DATE, "updated_at": DATE,
    })
}

fn quick_exec_fixture() -> Value {
    json!({
        "id": "qe-1", "name": "Stats", "icon": "terminal", "description": "Stats", "project_id": "proj-1",
        "command": "tool", "args": ["--format", "json"], "timeout_secs": 30, "output_format": "text",
        "variables": prompt_variables(), "pinned": true, "unmodelled_args_approved": true,
        "agent_written": true, "approved_by_trust": true, "created_at": DATE, "updated_at": DATE,
    })
}

/// TypeScript declarations of `T` and of every type it reaches.
struct Declarations {
    seen: HashSet<std::any::TypeId>,
    decls: Vec<String>,
    config: ts_rs::Config,
}

impl ts_rs::TypeVisitor for Declarations {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if !self.seen.insert(std::any::TypeId::of::<T>()) {
            return;
        }
        if T::output_path().is_some() {
            self.decls.push(T::decl(&self.config));
        }
        T::visit_dependencies(self);
        T::visit_generics(self);
    }
}

fn declarations<T: TS + 'static>() -> Vec<String> {
    let mut visitor = Declarations {
        seen: HashSet::new(),
        decls: Vec::new(),
        config: ts_rs::Config::default(),
    };
    ts_rs::TypeVisitor::visit::<T>(&mut visitor);
    // `Workflow.artifacts` is declared `#[ts(type = "Record<string, ArtifactSpec>")]`,
    // which hides its value type from the dependency walk.
    if std::any::TypeId::of::<T>() == std::any::TypeId::of::<Workflow>() {
        ts_rs::TypeVisitor::visit::<crate::models::ArtifactSpec>(&mut visitor);
    }
    visitor.decls
}

fn without_comments(decl: &str) -> String {
    let mut out = String::new();
    let mut rest = decl;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..]
            .find("*/")
            .map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// The field names a declaration lists.
fn declared_fields(decl: &str) -> BTreeSet<String> {
    let field = regex_lite::Regex::new(r"[{,]\s*([A-Za-z_][A-Za-z0-9_]*)\??:").unwrap();
    field
        .captures_iter(&without_comments(decl))
        .map(|caps| caps[1].to_owned())
        .collect()
}

/// The tags of the enum variants that carry fields (`{ "type": "Cron", …`).
fn declared_tags_with_fields(decl: &str) -> BTreeSet<String> {
    let tag = regex_lite::Regex::new(r#""type": "([^"]+)"(,|\s*\}\s*&)"#).unwrap();
    tag.captures_iter(&without_comments(decl))
        .map(|caps| caps[1].to_owned())
        .collect()
}

fn keys_and_tags(value: &Value, keys: &mut BTreeSet<String>, tags: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                keys.insert(key.clone());
                if let ("type", Value::String(tag)) = (key.as_str(), child) {
                    tags.insert(tag.clone());
                }
                keys_and_tags(child, keys, tags);
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| keys_and_tags(item, keys, tags)),
        _ => {}
    }
}

/// No `null`, empty string, empty list or empty object: every field is set.
fn assert_fully_populated(path: &str, value: &Value) {
    match value {
        Value::Null => panic!("{path} is null"),
        Value::String(text) => assert!(!text.is_empty(), "{path} is empty"),
        Value::Array(items) => {
            assert!(!items.is_empty(), "{path} is an empty list");
            for (index, item) in items.iter().enumerate() {
                assert_fully_populated(&format!("{path}.{index}"), item);
            }
        }
        Value::Object(map) => {
            assert!(!map.is_empty(), "{path} is an empty object");
            for (key, item) in map {
                assert_fully_populated(&format!("{path}.{key}"), item);
            }
        }
        _ => {}
    }
}

/// Fails when a field of `T` (or of a type it reaches) is missing from the
/// fixtures, so a new field must be given a value here to be proven redacted.
fn assert_fixtures_cover<T: TS + Serialize + DeserializeOwned + 'static>(
    fixtures: &[Value],
    roots: impl Fn(&Value) -> Vec<&Value>,
    root_decl: &str,
) {
    let mut keys = BTreeSet::new();
    let mut tags = BTreeSet::new();
    for fixture in fixtures {
        assert_fully_populated("", fixture);
        // Unknown keys are dropped on the way in: the fixture names real fields.
        let typed: T = serde_json::from_value(fixture.clone()).unwrap();
        assert_eq!(
            &serde_json::to_value(&typed).unwrap(),
            fixture,
            "round trip"
        );
        keys_and_tags(fixture, &mut keys, &mut tags);
        for root in roots(fixture) {
            let own: BTreeSet<String> = root.as_object().unwrap().keys().cloned().collect();
            let missing: Vec<_> = declared_fields(root_decl)
                .difference(&own)
                .cloned()
                .collect();
            assert!(missing.is_empty(), "fixture object lacks {missing:?}");
        }
    }
    for decl in declarations::<T>() {
        let missing: Vec<_> = declared_fields(&decl).difference(&keys).cloned().collect();
        assert!(missing.is_empty(), "no fixture sets {missing:?} of {decl}");
        let missing: Vec<_> = declared_tags_with_fields(&decl)
            .difference(&tags)
            .cloned()
            .collect();
        assert!(
            missing.is_empty(),
            "no fixture uses the variants {missing:?} of {decl}"
        );
    }
}

/// Every string an export scans (`Keep` leaves skipped), with the policy that
/// reads it (`None`: free text).
fn scanned_strings(
    tables: &[Fields],
    value: &mut Value,
    visit: &mut dyn FnMut(Option<Policy>, &mut String),
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                scanned_by(lookup(tables, key), child, visit);
            }
        }
        Value::Array(items) => {
            let rule = lookup(tables, "*");
            for item in items {
                scanned_by(rule, item, visit);
            }
        }
        Value::String(text) => visit(None, text),
        _ => {}
    }
}

fn scanned_by(
    rule: Option<Rule>,
    value: &mut Value,
    visit: &mut dyn FnMut(Option<Policy>, &mut String),
) {
    fn every_string(value: &mut Value, visit: &mut dyn FnMut(&mut String)) {
        match value {
            Value::String(text) => visit(text),
            Value::Array(items) => items.iter_mut().for_each(|item| every_string(item, visit)),
            Value::Object(map) => map.values_mut().for_each(|item| every_string(item, visit)),
            _ => {}
        }
    }
    match rule {
        None => scanned_strings(&[], value, visit),
        Some(Node(tables)) => scanned_strings(tables, value, visit),
        Some(Rule::Steps) => match value {
            Value::Array(steps) => steps
                .iter_mut()
                .for_each(|step| scanned_strings(STEP_TABLES, step, visit)),
            other => scanned_strings(&[], other, visit),
        },
        Some(Rule::Variable) => scanned_strings(&[VARIABLE], value, visit),
        Some(Leaf(Policy::Keep)) => {}
        Some(Leaf(policy)) => every_string(value, &mut |text| visit(Some(policy), text)),
    }
}

/// The fixture with a distinct canary secret in every scanned string, and
/// how many there are.
fn with_canaries(tables: &[Fields], fixture: &Value) -> (Value, usize) {
    let mut value = fixture.clone();
    let mut count = 0_usize;
    scanned_strings(tables, &mut value, &mut |_, text| {
        count += 1;
        *text = if count.is_multiple_of(2) {
            format!("sk-ant-api03-CANARY{count:04}xYzAbCdEfGhIjKlMnOpQrStUv")
        } else {
            format!("postgres://kronn:CANARY{count:04}pw@db.example.test:5432/app")
        };
    });
    (value, count)
}

/// The fixture with a `{{reference}}` in every scanned string, and what the
/// export must make of it: unchanged, but for the webhook URLs.
fn with_references(tables: &[Fields], fixture: &Value) -> (Value, Value, usize) {
    let mut value = fixture.clone();
    let mut count = 0;
    scanned_strings(tables, &mut value, &mut |_, text| {
        count += 1;
        *text = format!("{{{{vars.ref_{count}}}}}");
    });
    let mut expected = value.clone();
    let mut masked = 0;
    scanned_strings(tables, &mut expected, &mut |policy, text| {
        if policy == Some(Mask) {
            masked += 1;
            *text = REDACTED.to_owned();
        }
    });
    (value, expected, masked)
}

fn assert_no_canary_survives<T: Serialize + DeserializeOwned>(
    tables: &[Fields],
    fixture: &Value,
    redact: impl Fn(&mut T, &mut Vec<RedactedField>) -> Result<(), RedactionError>,
) {
    let (canaries, count) = with_canaries(tables, fixture);
    assert!(count > 5, "only {count} scanned strings");
    let mut item: T = serde_json::from_value(canaries).unwrap();
    let mut found = vec![];
    redact(&mut item, &mut found).unwrap();
    let text = serde_json::to_string(&item).unwrap();
    let leaked: Vec<_> = text
        .match_indices("CANARY")
        .map(|(at, _)| text.get(at.saturating_sub(80)..at + 12).unwrap_or("?"))
        .collect();
    assert!(
        leaked.is_empty(),
        "{} canaries leaked: {leaked:#?}",
        leaked.len()
    );
    assert_eq!(found.len(), count, "each masked string is listed once");
    assert!(!format!("{found:?}").contains("CANARY"));

    let (references, expected, masked) = with_references(tables, fixture);
    let mut item: T = serde_json::from_value(references).unwrap();
    let mut found = vec![];
    redact(&mut item, &mut found).unwrap();
    assert_eq!(
        serde_json::to_value(&item).unwrap(),
        expected,
        "references are kept as typed"
    );
    assert_eq!(found.len(), masked, "{found:?}");
}

/// Every string of a workflow export is read: a canary secret in
/// any field that is not an identifier is masked, whatever the field.
#[test]
fn no_canary_survives_a_workflow_export() {
    let fixtures = workflow_fixtures();
    let workflow_decl = Workflow::decl(&ts_rs::Config::default());
    assert_fixtures_cover::<Workflow>(&fixtures, |workflow| vec![workflow], &workflow_decl);
    let step_decl = WorkflowStep::decl(&ts_rs::Config::default());
    assert_fixtures_cover::<Workflow>(
        &fixtures,
        |workflow| {
            workflow["steps"]
                .as_array()
                .unwrap()
                .iter()
                .chain(workflow["on_failure"].as_array().unwrap())
                .collect()
        },
        &step_decl,
    );
    for fixture in &fixtures {
        assert_no_canary_survives::<Workflow>(&[WORKFLOW], fixture, redact_workflow);
    }
}

/// The same for the Quick Prompts, Quick APIs and Quick Execs an
/// export bundles.
#[test]
fn no_canary_survives_a_bundled_quick_prompt_api_or_exec() {
    let config = ts_rs::Config::default();
    let prompt = [quick_prompt_fixture()];
    assert_fixtures_cover::<QuickPrompt>(&prompt, |root| vec![root], &QuickPrompt::decl(&config));
    assert_no_canary_survives::<QuickPrompt>(&[QUICK_PROMPT], &prompt[0], redact_quick_prompt);
    let apis = quick_api_fixtures();
    assert_fixtures_cover::<QuickApi>(&apis, |root| vec![root], &QuickApi::decl(&config));
    for api in &apis {
        assert_no_canary_survives::<QuickApi>(QUICK_API, api, redact_quick_api);
    }
    let exec = [quick_exec_fixture()];
    assert_fixtures_cover::<QuickExec>(&exec, |root| vec![root], &QuickExec::decl(&config));
    assert_no_canary_survives::<QuickExec>(&[QUICK_EXEC], &exec[0], redact_quick_exec);
}

fn kept_paths(prefix: &str, tables: &[Fields], out: &mut Vec<String>) {
    for (name, rule) in tables.iter().flat_map(|fields| fields.iter()) {
        let at = join(prefix, name);
        match rule {
            Leaf(Policy::Keep) => out.push(at),
            Node(tables) => kept_paths(&at, tables, out),
            Rule::Variable => kept_paths(&at, &[VARIABLE], out),
            Rule::Steps | Leaf(_) => {}
        }
    }
}

/// The identifiers never scanned. A field joins this list only on
/// purpose: every other field is read as free text by default.
#[test]
fn the_identifiers_an_export_never_scans_are_these() {
    let mut kept = Vec::new();
    for (prefix, tables) in [
        ("workflow", &[WORKFLOW][..]),
        ("step", STEP_TABLES),
        ("quick_prompt", &[QUICK_PROMPT]),
        ("quick_api", QUICK_API),
        ("quick_exec", &[QUICK_EXEC]),
    ] {
        kept_paths(prefix, tables, &mut kept);
    }
    assert_eq!(kept, KEPT, "{kept:#?}");

    // And each names a field that exists: a rule on a misspelt or removed
    // field would keep nothing and hide that the real one is scanned.
    let mut leaves = Vec::new();
    for workflow in workflow_fixtures() {
        string_paths("workflow", &workflow, &mut leaves);
        for step in workflow["steps"].as_array().unwrap() {
            string_paths("step", step, &mut leaves);
        }
    }
    string_paths("quick_prompt", &quick_prompt_fixture(), &mut leaves);
    for api in quick_api_fixtures() {
        string_paths("quick_api", &api, &mut leaves);
    }
    string_paths("quick_exec", &quick_exec_fixture(), &mut leaves);
    for pattern in KEPT {
        let pattern: Vec<&str> = pattern.split('.').collect();
        assert!(
            leaves.iter().any(|leaf| {
                let leaf: Vec<&str> = leaf.split('.').collect();
                leaf.len() == pattern.len()
                    && leaf
                        .iter()
                        .zip(&pattern)
                        .all(|(leaf, want)| *want == "*" || leaf == want)
            }),
            "{} names no string field",
            pattern.join(".")
        );
    }
}

fn string_paths(path: &str, value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(_) => out.push(path.to_owned()),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                string_paths(&join(path, &index.to_string()), item, out);
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                string_paths(&join(path, key), item, out);
            }
        }
        _ => {}
    }
}

/// Reviewed one by one: ids, enum tags, dates, agents, models and tiers,
/// schedules, and the names other fields refer to.
const KEPT: &[&str] = &[
    "workflow.id",
    "workflow.name",
    "workflow.project_id",
    "workflow.trigger.type",
    "workflow.trigger.schedule",
    "workflow.trigger.timezone",
    "workflow.trigger.interval",
    "workflow.trigger.source.type",
    "workflow.trigger.source.owner",
    "workflow.trigger.source.repo",
    "workflow.trigger.quick_api_id",
    "workflow.trigger.api_plugin_slug",
    "workflow.trigger.api_config_id",
    "workflow.trigger.detection.type",
    "workflow.actions.*.type",
    "workflow.variables.*.name",
    "workflow.variables.*.source",
    "workflow.variables.*.control.type",
    "workflow.project_scope.type",
    "workflow.project_scope.project_ids.*",
    "workflow.refs.*.kind",
    "workflow.refs.*.id",
    "workflow.created_at",
    "workflow.updated_at",
    "step.id",
    "step.name",
    "step.step_type.type",
    "step.agent",
    "step.mode.type",
    "step.output_format.type",
    "step.output_format.on_invalid",
    "step.mcp_config_ids.*",
    "step.agent_settings.model",
    "step.agent_settings.tier",
    "step.agent_settings.connection_id",
    "step.agent_settings.reasoning_effort",
    "step.agent_settings.tools.cli.*",
    "step.agent_settings.tools.kronn_internal.*",
    "step.agent_settings.fallback.*.agent",
    "step.agent_settings.fallback.*.model",
    "step.agent_settings.fallback.*.mode",
    "step.on_result.*.action.type",
    "step.on_result.*.action.step_name",
    "step.on_timeout.type",
    "step.on_timeout.step_name",
    "step.skill_ids.*",
    "step.profile_ids.*",
    "step.directive_ids.*",
    "step.shadows.*.id",
    "step.shadows.*.project_ids.*",
    "step.shadows.*.agent.agent",
    "step.shadows.*.agent.model",
    "step.shadows.*.agent.connection_id",
    "step.shadows.*.agent.reasoning_effort",
    "step.shadows.*.prompt.type",
    "step.shadows.*.prompt.id",
    "step.shadows.*.skills.*",
    "step.shadow_merge.shadows.*",
    "step.shadow_merge.agent.agent",
    "step.shadow_merge.agent.model",
    "step.shadow_merge.agent.connection_id",
    "step.shadow_merge.agent.reasoning_effort",
    "step.batch_quick_prompt_id",
    "step.batch_chain_prompt_ids.*",
    "step.quick_api_id",
    "step.quick_prompt_id",
    "step.notify_config.method",
    "step.gate_request_changes_target",
    "step.gate_request_changes_targets.*",
    "step.exec_script_files.*.sha256",
    "step.collect_api_data.sources.*.quick_api_id",
    "step.collect_api_data.sources.*.quick_exec_id",
    "step.collect_api_data.sources.*.quick_exec.output_format",
    "step.transform_data.fields.*.operation",
    "step.transform_data.fields.*.value_type",
    "step.page_publish.page_id",
    "step.page_publish.writes.*.operation",
    "step.task_board.operation",
    "step.decide.model",
    "step.decide.connection_id",
    "step.decide.questions.*.id",
    "step.decide.questions.*.kind",
    "step.sub_workflow_id",
    "step.multi_agent_review.reviewer_agent",
    "step.multi_agent_review.reviewer_tier",
    "step.delegate_subtasks.worker_map.*.agent",
    "step.delegate_subtasks.worker_map.*.tier",
    "step.delegate_subtasks.worker_map.*.model",
    "step.delegate_subtasks.default_worker.agent",
    "step.delegate_subtasks.default_worker.tier",
    "step.delegate_subtasks.default_worker.model",
    "step.delegate_subtasks.validations.*.quick_exec_id",
    "step.api_response.type",
    "step.api_plugin_slug",
    "step.api_config_id",
    "step.api_method",
    "step.api_pagination.type",
    "quick_prompt.id",
    "quick_prompt.name",
    "quick_prompt.project_id",
    "quick_prompt.agent",
    "quick_prompt.connection_id",
    "quick_prompt.tier",
    "quick_prompt.agent_settings.model",
    "quick_prompt.agent_settings.tier",
    "quick_prompt.agent_settings.connection_id",
    "quick_prompt.agent_settings.reasoning_effort",
    "quick_prompt.agent_settings.tools.cli.*",
    "quick_prompt.agent_settings.tools.kronn_internal.*",
    "quick_prompt.agent_settings.fallback.*.agent",
    "quick_prompt.agent_settings.fallback.*.model",
    "quick_prompt.agent_settings.fallback.*.mode",
    "quick_prompt.skill_ids.*",
    "quick_prompt.profile_ids.*",
    "quick_prompt.directive_ids.*",
    "quick_prompt.variables.*.name",
    "quick_prompt.variables.*.source",
    "quick_prompt.variables.*.control.type",
    "quick_prompt.created_at",
    "quick_prompt.updated_at",
    "quick_api.id",
    "quick_api.name",
    "quick_api.project_id",
    "quick_api.variables.*.name",
    "quick_api.variables.*.source",
    "quick_api.variables.*.control.type",
    "quick_api.profile_ids.*",
    "quick_api.directive_ids.*",
    "quick_api.created_at",
    "quick_api.updated_at",
    "quick_api.api_plugin_slug",
    "quick_api.api_config_id",
    "quick_api.api_method",
    "quick_api.api_pagination.type",
    "quick_exec.id",
    "quick_exec.name",
    "quick_exec.project_id",
    "quick_exec.output_format",
    "quick_exec.variables.*.name",
    "quick_exec.variables.*.source",
    "quick_exec.variables.*.control.type",
    "quick_exec.created_at",
    "quick_exec.updated_at",
];

/// Written to a repository, a secret inside free text is left to
/// the render, which replaces it by a named reference and keeps the text; a
/// secret it would not see is still masked here.
#[test]
fn a_repository_render_keeps_free_text_whose_secret_it_names_itself() {
    let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
    let named = "Use password=correct-horse-battery-staple-9 to log in";
    prompt.prompt_template = named.into();
    // r9: the audit reads `--token abc123` too, so the render names it.
    let flagged = "Call the tool with --token abc123";
    prompt.description = flagged.into();
    let mut found = vec![];
    redact_for_repository(RepositoryResource::QuickPrompt(&mut prompt), &mut found).unwrap();
    assert_eq!(prompt.prompt_template, named, "the render names this one");
    assert_eq!(prompt.description, flagged, "the render names this one too");
    assert!(found.is_empty(), "{found:?}");

    // A field an export always masked whole stays so in a repository.
    let mut workflow: Workflow = serde_json::from_value(workflow_fixtures().remove(2)).unwrap();
    workflow.steps[0].api_endpoint_path =
        Some("/hook/sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD".into());
    let mut found = vec![];
    redact_for_repository(RepositoryResource::Workflow(&mut workflow), &mut found).unwrap();
    assert_eq!(
        workflow.steps[0].api_endpoint_path.as_deref(),
        Some(REDACTED)
    );
    assert!(found.iter().any(|field| field.field == "api_endpoint_path"));
}

/// A setup line read as a step reads it.
fn masked_line(line: &str) -> String {
    let mut step = WorkflowStep {
        name: "hook".into(),
        exec_setup_command: Some(line.into()),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    step.exec_setup_command.unwrap_or_default()
}

/// A JSON body under a secret's name, whether it is one argument or
/// written inside a shell line.
#[test]
fn json_under_a_secret_key_inside_an_argument_or_a_line_is_masked() {
    // Keys only a secret's name gives away, which no value pattern knows.
    assert_eq!(
        masked_args(
            "curl",
            &["-d", r#"{"auth": "hunter2"}"#, "https://api.test"]
        ),
        ["-d", REDACTED, "https://api.test"]
    );
    assert_eq!(
        masked_args(
            "curl",
            &["--data-raw", r#"{"user": {"credentials": "hunter2"}}"#]
        ),
        ["--data-raw", REDACTED]
    );
    for line in [
        r#"curl -d '{"auth":"hunter2"}' https://api.test"#,
        r#"curl -d "{\"credentials\": \"hunter2\"}" https://api.test"#,
        r#"curl -d '{"page": 2, "bearer": "abc123"}' https://api.test"#,
        r#"curl -d '{"api_key":"hunter2"}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    for line in [
        r#"curl -d '{"auth": "{{vars.key}}"}' https://api.test"#,
        r#"curl -d '{"page": 2}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), line);
    }
    assert_eq!(
        masked_args("curl", &["-d", r#"{"page": 2}"#]),
        ["-d", r#"{"page": 2}"#]
    );
}

/// `-H` / `--header` hand a header: its value is a secret when its
/// name is one, as in an API call's header map.
#[test]
fn header_options_are_read_as_headers() {
    assert_eq!(
        masked_args("curl", &["-H", "X-Api-Key: hunter2", "https://api.test"]),
        ["-H", REDACTED, "https://api.test"]
    );
    assert_eq!(
        masked_args("curl", &["-H", "Authorization: Bearer abc"]),
        ["-H", REDACTED]
    );
    assert_eq!(
        masked_args("wget", &["--header=X-Auth-Token: hunter2"]),
        [REDACTED]
    );
    for line in [
        "curl -H 'X-Api-Key: hunter2' https://api.test",
        "wget --header=\"Cookie: sid=abc\" https://api.test",
        "curl --header 'Authorization: Bearer abc' https://api.test",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    for args in [
        &["-H", "Accept: application/json"][..],
        &["-H", "Authorization: Bearer {{connection.token}}"],
    ] {
        assert_eq!(masked_args("curl", args), args);
    }
    let line = "curl -H 'Content-Type: application/json' https://api.test";
    assert_eq!(masked_line(line), line);
}

/// `-u :token` (no user), a password option behind a wrapper
/// (`sudo mysql -p`), and `--password-stdin` written in the command itself.
#[test]
fn an_empty_user_a_wrapped_program_and_a_stdin_option_in_the_command() {
    assert_eq!(
        masked_args("curl", &["-u", ":hunter2", "https://api.test"]),
        ["-u", REDACTED, "https://api.test"]
    );
    assert_eq!(masked_line("curl -u :hunter2 https://api.test"), REDACTED);
    for (wrapper, args, masked) in [
        (
            "sudo",
            &["mysql", "-p", "hunter2"][..],
            &["mysql", "-p", REDACTED][..],
        ),
        (
            "env",
            &["redis-cli", "-a", "hunter2"],
            &["redis-cli", "-a", REDACTED],
        ),
        (
            "docker",
            &["exec", "db", "mysql", "-phunter2"],
            &["exec", "db", "mysql", REDACTED],
        ),
        (
            "ssh",
            &["host", "mysql", "-p", "hunter2"],
            &["host", "mysql", "-p", REDACTED],
        ),
    ] {
        assert_eq!(masked_args(wrapper, args), masked, "{wrapper} {args:?}");
    }
    assert_eq!(
        masked_args("sudo", &["mkdir", "-p", "/srv/data"]),
        ["mkdir", "-p", "/srv/data"]
    );

    let command = "docker login -u bot --password-stdin registry.test";
    let mut step = WorkflowStep {
        name: "login".into(),
        exec_command: Some(command.into()),
        exec_stdin: Some("plainvalue".into()),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(step.exec_stdin.as_deref(), Some(REDACTED));
    assert_eq!(
        step.exec_command.as_deref(),
        Some(command),
        "the option takes no value"
    );
}

/// In a repository render, a secret the render names does not
/// cover a second one it cannot see, split by a reference.
#[test]
fn a_repository_render_masks_a_secret_split_by_a_reference() {
    for text in [
        "Use password=correct-horse-battery-staple-9 then clone https://deploy:{{env}}hunter2@git.example.test/repo.git",
        "Use password=correct-horse-battery-staple-9 then read postgres://app:{{env}}hunter2@db.example.test/app",
    ] {
        let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
        prompt.prompt_template = text.into();
        let mut found = vec![];
        redact_for_repository(RepositoryResource::QuickPrompt(&mut prompt), &mut found).unwrap();
        assert_eq!(prompt.prompt_template, REDACTED, "{text}");
    }
}

/// A value that starts with `--`, a quoted reference or an empty
/// quoted value after `=`, and environment references read the same way in
/// a line, an argument and `user:password`.
#[test]
fn option_values_quotes_and_environment_references() {
    assert_eq!(
        masked_args("tool", &["--password", "--secret123"]),
        ["--password", REDACTED]
    );
    assert_eq!(masked_line("tool --password --secret123 run"), REDACTED);
    for line in [
        r#"tool --token="{{vars.token}}" run"#,
        r#"tool --token="" run"#,
        "curl -u user:$PASSWORD https://api.test",
        "curl -u user:${PASSWORD} https://api.test",
    ] {
        assert_eq!(masked_line(line), line);
    }
    for args in [
        &[r#"--token="{{vars.token}}""#][..],
        &["--token", "$TOKEN"],
        &["--token=${TOKEN}"],
        &["-u", "user:$PASSWORD"],
        &["-u", "user:${PASSWORD}"],
    ] {
        assert_eq!(masked_args("tool", args), args, "{args:?}");
    }
}

/// A variable named like a secret holds one in its default and in
/// its options' values; another variable's options are kept.
#[test]
fn a_secret_named_variable_keeps_no_default_or_option_value() {
    let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
    prompt.variables = serde_json::from_value(json!([
        {
            "name": "api_token", "label": "Token", "placeholder": "",
            "control": {
                "type": "select",
                "options": [{"value": "prod", "label": "Prod"}],
                "default_value": "s3cr3tvalue"
            }
        },
        {
            "name": "environment", "label": "Env", "placeholder": "",
            "control": {
                "type": "select",
                "options": [{"value": "production", "label": "Prod"}],
                "default_value": "production"
            }
        }
    ]))
    .unwrap();
    let mut found = vec![];
    redact_quick_prompt(&mut prompt, &mut found).unwrap();
    let variables = serde_json::to_value(&prompt.variables).unwrap();
    assert_eq!(variables[0]["control"]["default_value"], REDACTED);
    // An option is a choice offered to whoever runs it.
    assert_eq!(variables[0]["control"]["options"][0]["value"], "prod");
    assert_eq!(variables[1]["control"]["default_value"], "production");
    assert_eq!(variables[1]["control"]["options"][0]["value"], "production");
    let mut fields: Vec<_> = found.iter().map(|field| field.field.as_str()).collect();
    fields.sort();
    assert_eq!(fields, ["variables.0.control.default_value"]);
}

/// A masked field that cannot take the marker back (a typed value
/// no rule keeps) fails the export with a message, never a panic, and the
/// definition is left as it was.
#[test]
fn a_definition_that_cannot_take_the_marker_back_is_an_error() {
    #[derive(Clone, Serialize, serde::Deserialize)]
    #[serde(try_from = "String", into = "String")]
    struct Https(String);
    impl TryFrom<String> for Https {
        type Error = String;
        fn try_from(value: String) -> Result<Self, String> {
            value
                .starts_with("https://")
                .then(|| Https(value.clone()))
                .ok_or_else(|| format!("not an https URL: {value}"))
        }
    }
    impl From<Https> for String {
        fn from(value: Https) -> String {
            value.0
        }
    }
    #[derive(Serialize, serde::Deserialize)]
    struct Typed {
        endpoint: Https,
    }
    const TABLES: &[Fields] = &[&[]];
    let url = "https://deploy:hunter2@git.example.test/repo.git";
    let mut item = Typed {
        endpoint: Https(url.into()),
    };
    let mut found = vec![];
    let error = redact_as(
        &mut item,
        "workflow",
        ("wf-1", "Nightly"),
        TABLES,
        false,
        &mut found,
    )
    .unwrap_err();
    assert!(
        found.is_empty(),
        "nothing is listed for an export that failed: {found:?}"
    );
    assert!(
        error
            .to_string()
            .starts_with("the workflow \"Nightly\" could not be prepared for export"),
        "{error}"
    );
    assert_eq!(item.endpoint.0, url);
}

/// A free-text prompt read as a step reads it.
fn masked_prompt(text: &str) -> String {
    let mut step = WorkflowStep {
        name: "agent".into(),
        prompt_template: text.into(),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    step.prompt_template
}

/// A JSON pair is read only as JSON: a quoted key and a scalar
/// value. A colon in a URL, a path or a sentence, an object or an array, a jq
/// path and a `$name` reference are kept as typed.
#[test]
fn colons_in_lines_and_jq_programs_are_not_json_pairs() {
    for line in [
        "git config --global credential.helper store && git clone https://github.com/org/repo.git",
        "ssh -i ~/.ssh/id_ed25519_key user@host:/var/www/app",
        "docker run -v /etc/certs/private:/certs:ro nginx:1.25",
        "curl --location --key /etc/ssl/private/client.pem https://api.example.com:8443/v1",
        r#"curl -d '{"auth": {"type":"none"}}' https://api.test"#,
        r#"jq '{"token": .access_token}' response.json"#,
        r#"jq -n --arg t "$t" '{"token": $t}'"#,
        r#"curl -d '{"token": "${token}"}' https://api.test"#,
        r#"curl -d '{"credentials": []}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), line);
    }
    for text in [
        "Note: the session timeout is: 30s",
        "Step 1 - check key: value 42",
        "The private key: see https://docs.example.test/keys/2",
    ] {
        assert_eq!(masked_prompt(text), text);
    }
    for args in [
        &["-d", r#"{"credentials": []}"#][..],
        &["-d", r#"{"auth": {"type":"none"}}"#],
        &[r#"{"token": .access_token}"#],
    ] {
        assert_eq!(masked_args("curl", args), args, "{args:?}");
    }
    // Still a pair under a secret's name.
    for line in [
        r#"curl -d '{"auth": "hunter2"}' https://api.test"#,
        r#"curl -d '{"password": 123456}' https://api.test"#,
        r#"curl -d '{"page": 2, "auth": "s3cret"}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
}

/// `Bearer $TOKEN`: an auth scheme and an environment variable,
/// the canonical curl line, carries no literal.
#[test]
fn a_bearer_header_reading_the_environment_is_kept() {
    for header in [
        "Authorization: Bearer $TOKEN",
        "Authorization: Bearer ${API_TOKEN}",
        "Authorization: Basic $CREDENTIALS",
    ] {
        assert_eq!(masked_args("curl", &["-H", header]), ["-H", header]);
        let line = format!("curl -H \"{header}\" https://api.test");
        assert_eq!(masked_line(&line), line);
    }
    assert_eq!(
        masked_args("curl", &["-H", "Authorization: Bearer abc123def"]),
        ["-H", REDACTED]
    );
}

/// A header held whole in one argument, or attached to `-H`.
#[test]
fn a_header_in_one_argument_or_attached_to_its_option_is_masked() {
    for arg in [
        "--header=Authorization: Bearer abc123def",
        "--header=Cookie: sid=abc def",
        "-HX-Auth-Token: hunter2",
        "-HCookie:sid=abc",
        "-H\"Cookie: sid=abc\"",
    ] {
        assert_eq!(masked_args("curl", &[arg]), [REDACTED], "{arg}");
    }
    for line in [
        "curl -H\"Cookie: sid=abc\" https://api.test",
        "curl -HCookie:sid=abc https://api.test",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    for arg in ["--header=Accept: application/json", "-HAccept:text/plain"] {
        assert_eq!(masked_args("curl", &[arg]), [arg]);
    }
}

fn select(name: &str, options: &[&str], default: &str) -> Value {
    json!({
        "name": name, "label": name, "placeholder": "",
        "control": {
            "type": "select",
            "options": options.iter().map(|value| json!({"value": value, "label": "a choice"})).collect::<Vec<_>>(),
            "default_value": default
        }
    })
}

fn masked_variables(variables: Value) -> (Value, Vec<String>) {
    let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
    prompt.variables = serde_json::from_value(variables).unwrap();
    let mut found = vec![];
    redact_quick_prompt(&mut prompt, &mut found).unwrap();
    let mut fields: Vec<_> = found.into_iter().map(|field| field.field).collect();
    fields.sort();
    (serde_json::to_value(&prompt.variables).unwrap(), fields)
}

/// A variable named like a secret: a default that is none of its
/// options is one, whatever its length; options are kept unless one is shaped
/// like a secret. A name whose last word is an ordinary noun
/// (`auth_provider`, `token_type`) names no secret.
#[test]
fn a_secret_variable_masks_its_own_default_and_keeps_ordinary_options() {
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD";
    let (variables, fields) = masked_variables(json!([
        select("api_token", &["staging", "production"], "hunter"),
        select("api_token", &["staging", key], "staging"),
        select("api_token", &["staging", key], key),
        select("auth_provider", &["github", "gitlab"], "github"),
        select("token_type", &["bearer", "basic"], "bearer"),
        select("key_name", &["primary", "secondary"], "primary"),
    ]));
    assert_eq!(variables[0]["control"]["default_value"], REDACTED);
    assert_eq!(variables[0]["control"]["options"][0]["value"], "staging");
    assert_eq!(variables[1]["control"]["default_value"], "staging");
    assert_eq!(variables[1]["control"]["options"][1]["value"], REDACTED);
    assert_eq!(variables[2]["control"]["default_value"], REDACTED);
    for (index, first, second) in [
        (3, "github", "gitlab"),
        (4, "bearer", "basic"),
        (5, "primary", "secondary"),
    ] {
        let control = &variables[index]["control"];
        assert_eq!(control["default_value"], first, "{index}");
        assert_eq!(control["options"][0]["value"], first, "{index}");
        assert_eq!(control["options"][1]["value"], second, "{index}");
    }
    assert_eq!(
        fields,
        [
            "variables.0.control.default_value",
            "variables.1.control.options.1.value",
            "variables.2.control.default_value",
            "variables.2.control.options.1.value",
        ]
    );
    for name in [
        "auth_provider",
        "token_type",
        "key_name",
        "auth_url",
        "token_count",
        "password_mode",
        "secret_id",
    ] {
        assert!(!secret_name(name), "{name}");
    }
    for name in [
        "auth_token",
        "api_key",
        "token_file",
        "password_hash",
        "access_keys",
    ] {
        assert!(secret_name(name), "{name}");
    }
}

/// After a secret option, the next word is its value whatever it
/// looks like, unless it is a flag every program shares (`--http2`).
#[test]
fn the_word_after_a_secret_option_is_its_value_unless_a_known_flag() {
    for value in ["--hunter", "--correct-horse-battery-staple", "--s3cret"] {
        assert_eq!(
            masked_args("tool", &["--password", value]),
            ["--password", REDACTED],
            "{value}"
        );
        assert_eq!(
            masked_line(&format!("tool --password {value} run")),
            REDACTED
        );
    }
    for flag in ["--http2", "--ipv6", "--tlsv1.3", "--verbose", "--insecure"] {
        assert_eq!(
            masked_args("curl", &["--oauth2-bearer", flag]),
            ["--oauth2-bearer", flag]
        );
        let line = format!("curl --oauth2-bearer {flag} https://api.test");
        assert_eq!(masked_line(&line), line);
    }
}

/// A password program named by its path, and a program word that
/// ends the password option of the one before (`docker run -p 8080:80`
/// publishes a port).
#[test]
fn a_program_path_is_read_by_its_name_and_a_new_program_resets_its_options() {
    assert_eq!(
        masked_args("sudo", &["/usr/bin/mysql", "-p", "hunter2"]),
        ["/usr/bin/mysql", "-p", REDACTED]
    );
    assert_eq!(masked_line("sudo /usr/bin/mysql -p hunter2"), REDACTED);
    let args = ["run", "-p", "8080:80", "mysql"];
    assert_eq!(masked_args("docker", &args), args);
    let line = "mysql -u root -p ; ls -p /srv";
    assert_eq!(masked_line(line), line);
    assert_eq!(
        masked_args("sudo", &["-u", "root", "mysql", "-p", "hunter2"]),
        ["-u", "root", "mysql", "-p", REDACTED]
    );
    assert_eq!(
        masked_args("mysql", &["-u", "root", "-p", "hunter2"]),
        ["-u", "root", "-p", REDACTED]
    );
}

/// An array under a secret's name: every item is a secret.
#[test]
fn an_array_under_a_secret_key_is_masked_item_by_item() {
    let mut step = WorkflowStep {
        name: "payload".into(),
        json_data_payload: Some(json!({ "api_keys": ["hunter2", "{{vars.key}}"], "tags": ["a1"] })),
        ..WorkflowStep::default()
    };
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    let payload = step.json_data_payload.unwrap();
    assert_eq!(payload["api_keys"][0], REDACTED);
    assert_eq!(payload["api_keys"][1], "{{vars.key}}");
    assert_eq!(payload["tags"][0], "a1");
    assert_eq!(
        masked_args("curl", &["-d", r#"{"api_keys": ["hunter2"]}"#]),
        ["-d", REDACTED]
    );
    assert_eq!(
        masked_line(r#"curl -d '{"api_keys": ["hunter2"]}' https://api.test"#),
        REDACTED
    );
}

/// In a repository render, a value the render names itself is
/// left to it: the definition is not rewritten and nothing is listed.
#[test]
fn a_repository_render_leaves_what_it_names_to_the_render() {
    let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
    prompt.prompt_template = "Use password=correct-horse-battery-staple-9 to log in".into();
    let before = serde_json::to_value(&prompt).unwrap();
    let mut found = vec![];
    redact_for_repository(RepositoryResource::QuickPrompt(&mut prompt), &mut found).unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(serde_json::to_value(&prompt).unwrap(), before);
}

fn masked_body(body: Value) -> (Value, Vec<String>) {
    let mut qa = api(&[], &[], Some(body));
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    let mut fields: Vec<_> = found.into_iter().map(|field| field.field).collect();
    fields.sort();
    (qa.api_body.unwrap(), fields)
}

/// A variable reference under one secret key does not hide a
/// literal under the next one.
#[test]
fn a_reference_under_one_secret_key_does_not_hide_the_next_literal() {
    let body = r#"{"token": "$TOKEN", "password": "hunter2"}"#;
    assert_eq!(
        masked_line(&format!("curl -d '{body}' https://api.test")),
        REDACTED
    );
    assert_eq!(masked_args("curl", &["-d", body]), ["-d", REDACTED]);
    let line = r#"curl -d '{"token": "$TOKEN", "page": 2}' https://api.test"#;
    assert_eq!(masked_line(line), line);
}

/// An object under a secret's name holds the secret: its values
/// are masked unless their own key names something ordinary (`type`, `user`).
#[test]
fn an_object_under_a_secret_key_is_masked_but_its_ordinary_fields() {
    for body in [
        r#"{"auth": {"token": "abc123secret"}}"#,
        r#"{"secret": {"value": "x"}}"#,
        r#"{"credentials": {"value": "hunter2"}}"#,
        r#"{"auth": {"user": "admin", "val": "hunter2"}}"#,
    ] {
        assert_eq!(
            masked_line(&format!("curl -d '{body}' https://api.test")),
            REDACTED,
            "{body}"
        );
        assert_eq!(
            masked_args("curl", &["-d", body]),
            ["-d", REDACTED],
            "{body}"
        );
    }
    let (body, fields) = masked_body(json!({
        "secret": {"value": "x"},
        "auth": {"type": "none", "user": "admin", "val": "hunter2", "scheme": {"id": "k1"},
                 "scopes": ["read"], "basic": {"data": "s3"}},
        "page": {"value": "2"},
    }));
    assert_eq!(body["secret"]["value"], REDACTED);
    assert_eq!(body["auth"]["val"], REDACTED);
    assert_eq!(body["auth"]["type"], "none");
    assert_eq!(body["auth"]["user"], "admin");
    assert_eq!(body["auth"]["scheme"]["id"], "k1");
    assert_eq!(body["auth"]["scopes"][0], "read");
    assert_eq!(body["auth"]["basic"]["data"], REDACTED);
    assert_eq!(body["page"]["value"], "2");
    assert_eq!(
        fields,
        [
            "api_body.auth.basic.data",
            "api_body.auth.val",
            "api_body.secret.value"
        ]
    );
    for line in [
        r#"curl -d '{"auth": {"type": "none", "user": "admin"}}' https://api.test"#,
        r#"curl -d '{"auth": {"token": "$TOKEN"}}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), line);
    }
}

/// Arrays of numbers or booleans, and booleans, before a secret
/// key do not hide it.
#[test]
fn scalars_and_arrays_before_a_secret_key_do_not_hide_it() {
    for body in [
        r#"{"ids": [1, 2], "token": "abc123"}"#,
        r#"{"flags": [true, false], "password": "hunter2"}"#,
        r#"{"ok": true, "nested": [[1], [2]], "api_key": "k9"}"#,
        r#"{"list": [{"a": 1}], "secret": "s3"}"#,
    ] {
        assert_eq!(
            masked_line(&format!("curl -d '{body}' https://api.test")),
            REDACTED,
            "{body}"
        );
    }
}

/// Escaped quotes: JSON escaped inside a double-quoted shell
/// word, and a quote escaped inside the value itself.
#[test]
fn escaped_quotes_do_not_hide_a_secret_value() {
    for line in [
        r#"curl -d "{\"auth\": \"hunter2\"}" https://api.test"#,
        r#"curl -d "{\"api_keys\": [\"a1\", \"hunter2\"]}" https://api.test"#,
        r#"curl -d '{"password": "\"hunter2\""}' https://api.test"#,
        r#"curl -d '{"password": "pa\"ss1"}' https://api.test"#,
        r#"curl -d "{\"secret\": {\"value\": \"x\"}}" https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_prompt(r#"Log in with {"password": "\"hunter2\""} first"#),
        REDACTED
    );
}

/// Header spellings: `--header=` with quotes, `-H=`, any case.
#[test]
fn header_spellings_with_equals_or_case_are_masked() {
    for line in [
        r#"curl --header="Authorization: Bearer abc123" https://api.test"#,
        "curl -H=X-Api-Key: secret https://api.test",
        r#"curl -H "authorization: bearer abc123" https://api.test"#,
        r#"curl --header "X-API-KEY: abc123" https://api.test"#,
        r#"curl --HEADER "Authorization: Bearer abc123" https://api.test"#,
        r#"curl -H "Authorization: Bearer abc123" "$URL""#,
        r#"curl -H "X-Trace: $TRACE" -H "Authorization: Bearer abc123" https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    for arg in [
        "-H=X-Api-Key: secret",
        r#"--header="Authorization: Bearer abc123""#,
        "--Header=Authorization: Bearer abc123",
        "--HEADER=X-Api-Key: abc123",
    ] {
        assert_eq!(masked_args("curl", &[arg]), [REDACTED], "{arg}");
    }
}

/// Only a select carries a default; a text control has none to
/// leak, and a stray `default_value` is not exported at all.
#[test]
fn a_secret_variable_without_a_select_has_no_default_to_leak() {
    let (variables, fields) = masked_variables(json!([
        {"name": "api_token", "label": "Token", "placeholder": "",
         "control": {"type": "text", "default_value": "hunter2"}},
        {"name": "db_password", "label": "Password", "placeholder": "",
         "control": {"type": "textarea"}},
    ]));
    assert!(!variables.to_string().contains("hunter2"), "{variables}");
    assert!(fields.is_empty(), "{fields:?}");
}

/// An id names a key, it does not hold it: kept unless the value
/// itself is shaped like a secret.
#[test]
fn a_key_id_is_kept_unless_shaped_like_a_secret() {
    for name in [
        "client_secret_id",
        "api_key_id",
        "secret_key_id",
        "access_key_id",
    ] {
        assert!(!secret_name(name), "{name}");
    }
    let mut qa = api(
        &[],
        &[
            ("client_secret_id", "f81d4fae-7dec-11d0-a765-00a0c91e6bf6"),
            ("api_key_id", "key_01HABC"),
            ("secret_key_id", "kid-42"),
            (
                "access_key_id",
                "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD",
            ),
        ],
        None,
    );
    let mut found = vec![];
    redact_quick_api(&mut qa, &mut found).unwrap();
    let query = qa.api_query.unwrap();
    assert_eq!(
        query["client_secret_id"],
        "f81d4fae-7dec-11d0-a765-00a0c91e6bf6"
    );
    assert_eq!(query["api_key_id"], "key_01HABC");
    assert_eq!(query["secret_key_id"], "kid-42");
    assert_eq!(query["access_key_id"], REDACTED);
}

/// The program a wrapper runs has options of its own:
/// `sshpass -p $PASS ssh -p 2222` hands `ssh` a port.
#[test]
fn a_wrapped_program_ends_the_password_option_of_its_wrapper() {
    for line in [
        "sshpass -p $PASS ssh -p 2222 host",
        "sshpass -p \"$PASS\" ssh -p 2222 user@host",
        "sshpass -p $PASS docker run -p 8080:80 nginx",
        "sshpass -e ssh -p 2222 host",
        "sudo -u root ssh -p 2222 host",
    ] {
        assert_eq!(masked_line(line), line, "{line}");
    }
    for args in [
        &["-p", "$PASS", "ssh", "-p", "2222", "host"][..],
        &["-p", "$PASS", "docker", "run", "-p", "8080:80", "nginx"],
        &["-e", "ssh", "-p", "2222", "host"],
    ] {
        assert_eq!(masked_args("sshpass", args), args, "{args:?}");
    }
    for line in [
        "sshpass -p hunter2 ssh -p 2222 host",
        "sshpass -p $PASS mysql -p hunter2",
        "mysql db -phunter2",
        "sudo mysql -p hunter2",
        "sudo -E mysql -p hunter2",
        "timeout 30 mysql -phunter2",
        "mysql -u root -p hunter2; ls -p /srv",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_args("sshpass", &["-p", "$PASS", "mysql", "-p", "hunter2"]),
        ["-p", "$PASS", "mysql", "-p", REDACTED]
    );
}

/// A shell line keeps every free-text detector: credentials in
/// a URL, a vendor token, a private key, whatever variables stand around.
#[test]
fn a_command_line_is_read_with_every_free_text_detector() {
    for line in [
        "git clone https://deploy:hunter2@git.example.test/repo.git",
        "git clone https://$GIT_USER:hunter2@git.example.test/repo.git",
        "export GH=ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "echo $HOME ghp_abcdefghijklmnopqrstuvwxyz0123456789",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
        let mut qe = exec(&[]);
        qe.command = line.into();
        let mut found = vec![];
        redact_for_repository(RepositoryResource::QuickExec(&mut qe), &mut found).unwrap();
        assert_eq!(qe.command, REDACTED, "repository: {line}");
        assert_eq!(found.len(), 1, "{line}");
    }
    let line = "git clone https://$GIT_USER:$GIT_TOKEN@git.example.test/repo.git";
    assert_eq!(masked_line(line), line);
}

/// A number under a secret key in a JSON body is a literal.
#[test]
fn a_number_under_a_secret_key_in_a_body_is_masked() {
    let (body, fields) = masked_body(json!({"password": 123456, "page": 2}));
    assert_eq!(body["password"], REDACTED);
    assert_eq!(body["page"], 2);
    assert_eq!(fields, ["api_body.password"]);
}

const RSA_KEY: &str = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gunVTLw\n7onLRnrq0/IzW7yWR7QkrmBL7jTKEn5u+qKhbwKfBstIs+bMY2Zkp18gnTxKLxoS2tFc\n-----END RSA PRIVATE KEY-----";
const OPENSSH_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW\n-----END OPENSSH PRIVATE KEY-----";
const EC_KEY: &str = "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIIrYSSNQFaA2Hwf1duRSxKtLYX5CB04fSeQ6tF1aY/PuoAoGCCqGSM49\n-----END EC PRIVATE KEY-----";
const ENCRYPTED_KEY: &str = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIFHDBOBgkqhkiG9w0BBQ0wQTApBgkqhkiG9w0BBQwwHAQIq5Vzd6r9FQYCAggA\n-----END ENCRYPTED PRIVATE KEY-----";
const PGP_KEY: &str = "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nlQOYBF0eGzkBCADQ3pZ0w2Ewh5fTGl2HfIZ6CgJ5KQEcy0uNdbLq0D0jKHKCHUZ\n-----END PGP PRIVATE KEY BLOCK-----";
const PUBLIC_KEY: &str = "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu1SU1LfVLPHCozMxH2Mo\n-----END PUBLIC KEY-----";
const CERTIFICATE: &str = "-----BEGIN CERTIFICATE-----\nMIIDdzCCAl+gAwIBAgIEAgAAuTANBgkqhkiG9w0BAQUFADBaMQswCQYDVQQGEwJJ\n-----END CERTIFICATE-----";

/// A PEM private key is masked wherever the shared detector
/// runs: a prompt, a command heredoc, a JSON value, a repository render and
/// the audit pass, which masks the whole block. A public key and a
/// certificate are no secret.
#[test]
fn a_pem_private_key_is_masked_and_a_public_key_or_certificate_kept() {
    let keys = [RSA_KEY, OPENSSH_KEY, EC_KEY, ENCRYPTED_KEY, PGP_KEY];
    for key in keys {
        let prompt = format!("Deploy with this key:\n{key}\nthen restart.");
        assert_eq!(masked_prompt(&prompt), REDACTED, "{key}");
        let heredoc = format!("cat > deploy.pem <<'EOF'\n{key}\nEOF\nchmod 600 deploy.pem");
        assert_eq!(masked_line(&heredoc), REDACTED, "{key}");
        let (body, fields) = masked_body(json!({"tls": {"cert_key": key}, "host": "a.test"}));
        assert_eq!(body["tls"]["cert_key"], REDACTED, "{key}");
        assert_eq!(body["host"], "a.test");
        assert_eq!(fields, ["api_body.tls.cert_key"]);

        // The audit pass, which the repository render also uses: the whole
        // block goes, the text around it stays.
        let (audited, count) = crate::core::redact::redact_for_audit_artifact(&prompt);
        assert!(count > 0);
        assert_eq!(
            audited,
            "Deploy with this key:\n***REDACTED***\nthen restart."
        );
        let document = json!({"key": key, "cut": &key[..60]}).to_string();
        let (audited, _) = crate::core::redact::redact_for_audit_artifact(&document);
        let parsed: Value = serde_json::from_str(&audited).expect("still JSON");
        assert_eq!(parsed["key"], "***REDACTED***");
        assert_eq!(parsed["cut"], "***REDACTED***");

        let mut qe = exec(&[]);
        qe.command = heredoc.clone();
        let mut prompt_item: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
        prompt_item.prompt_template = prompt.clone();
        let mut found = vec![];
        redact_for_repository(RepositoryResource::QuickExec(&mut qe), &mut found).unwrap();
        redact_for_repository(
            RepositoryResource::QuickPrompt(&mut prompt_item),
            &mut found,
        )
        .unwrap();
        assert_eq!(qe.command, REDACTED);
        // A free text is left to the render, whose audit pass names the block.
        let rendered = crate::core::redact::redact_for_audit_artifact(&prompt_item.prompt_template);
        assert!(!rendered.0.contains("PRIVATE KEY"), "{}", rendered.0);
    }
    for kept in [PUBLIC_KEY, CERTIFICATE] {
        let prompt = format!("Pin this:\n{kept}\nfor the client.");
        assert_eq!(masked_prompt(&prompt), prompt);
        let heredoc = format!("cat > ca.pem <<'EOF'\n{kept}\nEOF");
        assert_eq!(masked_line(&heredoc), heredoc);
        let (body, fields) = masked_body(json!({"tls": {"ca": kept}}));
        assert_eq!(body["tls"]["ca"], kept);
        assert!(fields.is_empty(), "{fields:?}");
        assert_eq!(crate::core::redact::redact_for_audit_artifact(&prompt).1, 0);
    }
}

fn variable(name: &str, placeholder: &str) -> Value {
    json!({"name": name, "label": name, "placeholder": placeholder, "control": {"type": "text"}})
}

/// The placeholder of a secret variable is masked like its
/// default, unless it is a hint: words with no digit or symbol that ask for
/// or name what is asked. A reference is kept, and so is any placeholder of
/// an ordinary variable.
#[test]
fn a_secret_variable_masks_a_placeholder_that_is_no_hint() {
    let masked = [
        "hunter2",
        "hunter",
        "correct horse battery staple",
        "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD",
        "Bearer abc123",
        "<hunter2>",
    ];
    let kept = [
        "",
        "Your API token",
        "Paste the token here",
        "e.g. production",
        "API key",
        "<your-token>",
        "$API_TOKEN",
        "{{env.API_TOKEN}}",
    ];
    let mut variables: Vec<Value> = masked
        .iter()
        .chain(kept.iter())
        .map(|placeholder| variable("api_token", placeholder))
        .collect();
    variables.push(variable("ticket", "ABC-1"));
    let (variables, fields) = masked_variables(Value::Array(variables));
    for (index, placeholder) in masked.iter().enumerate() {
        assert_eq!(variables[index]["placeholder"], REDACTED, "{placeholder}");
    }
    for (index, placeholder) in kept.iter().enumerate() {
        let index = masked.len() + index;
        assert_eq!(
            variables[index]["placeholder"], *placeholder,
            "{placeholder}"
        );
    }
    assert_eq!(variables[masked.len() + kept.len()]["placeholder"], "ABC-1");
    let mut expected: Vec<String> = (0..masked.len())
        .map(|index| format!("variables.{index}.placeholder"))
        .collect();
    expected.sort();
    assert_eq!(fields, expected);
}

/// In an argument, a JSON value that reads the environment is
/// kept, as in a line.
#[test]
fn json_reading_the_environment_in_an_argument_is_kept() {
    for body in [
        r#"{"token": "$TOKEN"}"#,
        r#"{"auth": "Bearer ${API_TOKEN}"}"#,
        r#"{"api_keys": ["$API_KEY"]}"#,
        r#"{"secret": {"value": "$SECRET"}}"#,
    ] {
        assert_eq!(masked_args("curl", &["-d", body]), ["-d", body], "{body}");
        assert_eq!(masked_args("curl", &[body]), [body], "{body}");
    }
    for body in [
        r#"{"token": "abc123"}"#,
        r#"{"token": "$TOKEN", "password": "hunter2"}"#,
    ] {
        assert_eq!(
            masked_args("curl", &["-d", body]),
            ["-d", REDACTED],
            "{body}"
        );
    }
}

/// A PEM block cut short does not run across JSON fields to a
/// later complete block: the fields between are kept.
#[test]
fn a_cut_private_key_masks_what_follows_it_and_keeps_the_document() {
    // Rule A: a key with no END runs to the end of its value, whatever lies
    // between; the document stays valid and keeps every key.
    let cut = &RSA_KEY[..60];
    let document = format!(
        r#"{{"a": "{}", "b": "keep me", "c": "{}"}}"#,
        cut.replace('\n', "\\n"),
        EC_KEY.replace('\n', "\\n")
    );
    for text in [document.clone(), format!("payload {document} sent")] {
        let (audited, _) = crate::core::redact::redact_for_audit_artifact(&text);
        assert!(!audited.contains("PRIVATE KEY"), "{audited}");
        assert!(!audited.contains("MIIEowIBAAKCAQEAu1SU1"), "{audited}");
    }
    let parsed: Value =
        serde_json::from_str(&crate::core::redact::redact_for_audit_artifact(&document).0).unwrap();
    assert_eq!(parsed.as_object().map(Map::len), Some(3));
    assert_eq!(parsed["b"], "***REDACTED***");
    // A whole key after the cut one ends the run with its own END line.
    let sorted = json!({"key": RSA_KEY, "cut": cut, "note": "keep me"}).to_string();
    let (audited, _) = crate::core::redact::redact_for_audit_artifact(&sorted);
    let parsed: Value = serde_json::from_str(&audited).unwrap();
    assert_eq!(parsed["note"], "keep me");
    assert_eq!(parsed["cut"], "***REDACTED***");
    assert_eq!(parsed["key"], "***REDACTED***");
}

/// `--` ends the options: the program after it is read.
#[test]
fn the_program_after_a_double_dash_is_read() {
    assert_eq!(
        masked_line("kubectl exec -it mysql-0 -- mysql -uroot -phunter2"),
        REDACTED
    );
    assert_eq!(
        masked_args("kubectl", &["exec", "mysql-0", "--", "mysql", "-phunter2"]),
        ["exec", "mysql-0", "--", "mysql", REDACTED]
    );
    // `db` is taken for the program: only `--` says `mysql` is one, not a value.
    assert_eq!(
        masked_line("docker compose exec db -- mysql -uroot -phunter2"),
        REDACTED
    );
    assert_eq!(
        masked_args(
            "docker",
            &["compose", "exec", "db", "--", "mysql", "-phunter2"]
        ),
        ["compose", "exec", "db", "--", "mysql", REDACTED]
    );
    for line in [
        "sshpass -p $PASS -- ssh -p 2222 host",
        "kubectl exec -it mysql-0 -- psql -p 5432",
    ] {
        assert_eq!(masked_line(line), line);
    }
}

/// Braces inside a string do not end the object around it.
#[test]
fn a_brace_inside_a_string_does_not_end_a_secret_object() {
    for line in [
        r#"curl -d '{"credentials":{"value":"pa}ss1"}}' https://api.test"#,
        r#"curl -d '{"auth": {"note": "}", "value": "hunter2"}}' https://api.test"#,
        r#"curl -d "{\"credentials\":{\"value\":\"pa}ss1\"}}" https://api.test"#,
        r#"curl -d '{"auth": {"basic": {"data": "hunter2"}}}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
}

/// A name/value pair whose name is a secret's: the value is
/// that secret (`env: [{name: DB_PASSWORD, value: …}]`).
#[test]
fn a_value_named_by_a_secret_name_is_masked() {
    let (body, fields) = masked_body(json!({
        "env": [{"name": "DB_PASSWORD", "value": "hunter2"}, {"name": "LOG_LEVEL", "value": "debug"}],
        "vars": {"key": "API_TOKEN", "value": "abc", "type": "encrypted"},
    }));
    assert_eq!(body["env"][0]["value"], REDACTED);
    assert_eq!(body["env"][0]["name"], "DB_PASSWORD");
    assert_eq!(body["env"][1]["value"], "debug");
    assert_eq!(body["vars"]["value"], REDACTED);
    assert_eq!(body["vars"]["key"], "API_TOKEN");
    assert_eq!(body["vars"]["type"], "encrypted");
    assert_eq!(fields, ["api_body.env.0.value", "api_body.vars.value"]);
    for line in [
        r#"curl -d '{"env":[{"name":"DB_PASSWORD","value":"hunter2"}]}' https://api.test"#,
        r#"curl -d '{"key":"API_TOKEN","value":"abc","type":"encrypted"}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    let line = r#"curl -d '{"env":[{"name":"LOG_LEVEL","value":"debug"}]}' https://api.test"#;
    assert_eq!(masked_line(line), line);
}

/// A setting about a secret (`token_ttl`, `auth_timeout`) is no
/// secret; a value shaped like one is masked whatever its name.
#[test]
fn settings_about_a_secret_are_kept() {
    let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD";
    let (body, fields) = masked_body(json!({
        "token_ttl": 3600, "auth_timeout": 30, "password_min_length": 12,
        "token_expires_at": "2026-12-01", "api_key_max": 5, "token_version": "2",
        "auth_retries": 3, "session_token_limit": 10, "token_expiry": key,
    }));
    assert_eq!(body["token_ttl"], 3600);
    assert_eq!(body["auth_timeout"], 30);
    assert_eq!(body["password_min_length"], 12);
    assert_eq!(body["token_expires_at"], "2026-12-01");
    assert_eq!(body["token_expiry"], REDACTED);
    assert_eq!(fields, ["api_body.token_expiry"]);
    for line in [
        r#"curl -d '{"token_expiry":3600}' https://api.test"#,
        "vault write auth/approle/role/ci token_ttl=1h token_max_ttl=4h",
    ] {
        assert_eq!(masked_line(line), line);
    }
}

/// Under a secret's name every value is the secret unless its
/// own key names something ordinary; arrays and objects below carry it.
#[test]
fn under_a_secret_key_every_value_is_masked_but_ordinary_fields() {
    let (body, fields) = masked_body(json!({
        "credentials": {"text": "hunter2", "items": [{"value": "x"}], "host": "db.test", "port": "5432"},
        "secret": {"plain": "x", "kind": "static"},
        "auth": {"type": "none", "user": "admin", "scopes": ["read"], "bearer": "hunter2",
                 "provider": "github", "expires": "1h"},
    }));
    assert_eq!(body["credentials"]["text"], REDACTED);
    assert_eq!(body["credentials"]["items"][0]["value"], REDACTED);
    // r9: a `credentials` container masks every leaf, ordinary fields too.
    assert_eq!(body["credentials"]["host"], REDACTED);
    assert_eq!(body["credentials"]["port"], REDACTED);
    assert_eq!(body["secret"]["plain"], REDACTED);
    assert_eq!(body["secret"]["kind"], "static");
    assert_eq!(body["auth"]["bearer"], REDACTED);
    for (field, value) in [
        ("type", "none"),
        ("user", "admin"),
        ("provider", "github"),
        ("expires", "1h"),
    ] {
        assert_eq!(body["auth"][field], value, "{field}");
    }
    assert_eq!(body["auth"]["scopes"][0], "read");
    assert_eq!(
        fields,
        [
            "api_body.auth.bearer",
            "api_body.credentials.host",
            "api_body.credentials.items.0.value",
            "api_body.credentials.port",
            "api_body.credentials.text",
            "api_body.secret.plain",
        ]
    );
    for line in [
        r#"curl -d '{"credentials":{"text":"hunter2"}}' https://api.test"#,
        r#"curl -d '{"secret":{"plain":"x"}}' https://api.test"#,
        r#"curl -d '{"auth":{"bearer":"hunter2"}}' https://api.test"#,
        r#"curl -d '{"credentials":{"items":[{"value":"x"}]}}' https://api.test"#,
        r#"curl -d '{"secret": {"value": 123456}}' https://api.test"#,
        r#"curl -d '{"secret": [123456]}' https://api.test"#,
        r#"curl -d '{"password": 123456}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_prompt(r#"Send {"password": 123456} to it"#),
        REDACTED
    );
    for line in [
        r#"curl -d '{"auth":{"type":"none","user":"admin","scopes":["read"]}}' https://api.test"#,
        r#"curl -d '{"auth":{"timeout":30}}' https://api.test"#,
    ] {
        assert_eq!(masked_line(line), line);
    }
    let args = [
        "-d",
        r#"{"auth":{"type":"none","user":"admin","scopes":["read"]}}"#,
    ];
    assert_eq!(masked_args("curl", &args), args);
}

/// A program word that is not a password program ends the
/// password option of the one before. The nearest program word decides, so a
/// host, image or container named like a password program is read as one:
/// accepted over-mask.
#[test]
fn a_new_program_or_a_host_ends_a_password_option() {
    for line in [
        "docker exec mysql psql -p 5432",
        "docker compose exec mysql psql -p 5432",
        "docker exec db sshpass -p $PASS ssh -p 2222 host",
        "podman exec db sshpass -p $PASS ssh -p 2222 host",
        "FOO=bar sshpass -p $PASS ssh -p 2222 host",
        // Round 10 (Y-A): after `docker run`, an option's value names a
        // container.
        "docker run --name mysql -p 3306:3306 mysql:8",
        "docker run --name mysql -p 127.0.0.1:3306:3306 mysql",
    ] {
        assert_eq!(masked_line(line), line, "{line}");
    }
    let args = [
        "VAR=1", "sshpass", "-p", "$PASS", "ssh", "-p", "2222", "host",
    ];
    assert_eq!(masked_args("env", &args), args);
    for line in [
        "env VAR=1 mysql -p hunter2",
        "sudo VAR=val mysql -p hunter2",
        "docker exec -it db mysql -u root -phunter2",
        "docker exec db mysql -p hunter2",
        "ssh host mysql -phunter2",
        "mysql db -phunter2",
        // Accepted over-mask: `mysql` here names a host, an image or a container.
        "ssh mysql -p 2222",
        "ssh -F /etc/ssh_config mysql -p 2222",
        "ssh -l admin mysql -p 2222",
        "docker run -d mysql -p 3306:3306",
        "docker run mysql -p 3306:3306",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    let args = ["run", "--name", "mysql", "-p", "3306:3306", "mysql:8"];
    assert_eq!(masked_args("docker", &args), args);
}

/// A lowercase `$name` in JSON read from a prompt or an argument
/// is a literal: only an environment variable (`$TOKEN`) is read at run time.
#[test]
fn a_lowercase_dollar_value_in_json_is_a_literal() {
    let body = r#"{"password": "$hunter2"}"#;
    assert_eq!(masked_prompt(body), REDACTED);
    assert_eq!(masked_args("curl", &["-d", body]), ["-d", REDACTED]);
}

/// A private key written as quoted lines, or split over the
/// strings of a JSON document, is masked whole.
#[test]
fn a_private_key_written_as_quoted_lines_or_split_strings_is_masked_whole() {
    let body = "MIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gunVTLw";
    let quoted = format!(
        "Use this fixture:\nkey = (\"-----BEGIN RSA PRIVATE KEY-----\\n\"\n       \"{body}\\n\"\n       \"-----END RSA PRIVATE KEY-----\\n\")"
    );
    let lines = format!(
        r#"{{"lines": ["-----BEGIN RSA PRIVATE KEY-----", "{body}", "-----END RSA PRIVATE KEY-----"], "note": "keep me"}}"#
    );
    for text in [quoted.clone(), format!("{lines} trailing"), lines.clone()] {
        let (audited, count) = crate::core::redact::redact_for_audit_artifact(&text);
        assert!(count > 0 && !audited.contains(body), "{audited}");
        assert!(!audited.contains("PRIVATE KEY"), "{audited}");
    }
    let (audited, _) = crate::core::redact::redact_for_audit_artifact(&lines);
    let parsed: Value = serde_json::from_str(&audited).unwrap();
    assert_eq!(parsed["note"], "keep me");
    // Written to a repository, the render leaves nothing of the key either.
    let mut prompt: QuickPrompt = serde_json::from_value(quick_prompt_fixture()).unwrap();
    prompt.prompt_template = quoted;
    let mut found = vec![];
    redact_for_repository(RepositoryResource::QuickPrompt(&mut prompt), &mut found).unwrap();
    let rendered = crate::core::redact::redact_for_audit_artifact(&prompt.prompt_template).0;
    assert!(!rendered.contains(body), "{rendered}");
}

/// The keys of a name/value pair are read whatever their case
/// (AWS `Name`/`Value`, `Tags`, CloudFormation `ParameterKey`).
#[test]
fn capitalised_name_value_pairs_are_masked() {
    let (body, fields) = masked_body(json!({
        "a": {"Name": "DB_PASSWORD", "Value": "hunter2"},
        "b": {"Key": "DB_PASSWORD", "Value": "hunter2"},
        "Tags": [{"Key": "api_token", "Value": "hunter2"}, {"Key": "team", "Value": "core"}],
        "c": {"NAME": "DB_PASSWORD", "VALUE": "hunter2"},
        "Parameters": [{"ParameterKey": "DBPassword", "ParameterValue": "hunter2"}],
    }));
    assert_eq!(
        fields,
        [
            "api_body.Parameters.0.ParameterValue",
            "api_body.Tags.0.Value",
            "api_body.a.Value",
            "api_body.b.Value",
            "api_body.c.VALUE",
        ]
    );
    assert_eq!(body["Tags"][1]["Value"], "core");
    assert_eq!(body["a"]["Name"], "DB_PASSWORD");
    for line in [
        r#"curl -d '{"Name":"DB_PASSWORD","Value":"hunter2"}' https://x.test"#,
        r#"aws ssm put-parameter --cli-input-json '{"Name":"/prod/db/password","Value":"hunter2","Type":"SecureString"}'"#,
        r#"aws cloudformation deploy --parameters '[{"ParameterKey":"DBPassword","ParameterValue":"hunter2"}]'"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    let input = r#"{"Name":"DB_PASSWORD","Value":"hunter2"}"#;
    assert_eq!(
        masked_args("aws", &["ssm", "put-parameter", "--cli-input-json", input]),
        ["ssm", "put-parameter", "--cli-input-json", REDACTED]
    );
}

/// JSON escaped in a shell word is read unescaped: an escaped
/// quote opens no string, so it hides no object end.
#[test]
fn escaped_json_in_a_shell_word_is_read_like_json() {
    for line in [
        r#"curl -d "{\"auth\":{\"type\":\"none\"},\"note\":\"bob1\"}" https://x.test"#,
        r#"curl -d "[{\"name\":\"DB_PASSWORD\",\"value\":\"{{pw}}\"},{\"name\":\"LOG\",\"value\":\"debug1\"}]" https://x.test"#,
    ] {
        assert_eq!(masked_line(line), line);
    }
    let line = r#"curl -d "{\"auth\":{\"type\":\"none\",\"value\":\"bob1\"}}" https://x.test"#;
    assert_eq!(masked_line(line), REDACTED);
}

/// A database named like a program (`mysql docker -p…`) keeps
/// the password option of the program that runs.
#[test]
fn a_database_named_like_a_program_keeps_the_password_option() {
    for line in [
        "mysql docker -phunter2",
        "mysqldump -h localhost scp -phunter2",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_args("mysql", &["docker", "-phunter2"]),
        ["docker", REDACTED]
    );
}

/// A JSON Schema is structure, read string by string as free
/// text: its keys never mask it, so it still imports. A value shaped like a
/// secret in it is still masked.
#[test]
fn a_json_schema_is_never_masked_by_its_keys() {
    let schema = json!({"properties": {"token": {
        "type": "string", "description": "Session token", "pattern": "^[a-z]+$",
        "maxItems": 5, "$ref": "#/defs/T", "enum": ["a", "b"],
    }}});
    let typed = |schema: &Value| WorkflowStep {
        name: "s".into(),
        output_format: serde_json::from_value(json!({"type": "TypedSchema", "schema": schema}))
            .unwrap(),
        ..WorkflowStep::default()
    };
    let mut step = typed(&schema);
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(step.output_format, typed(&schema).output_format);
    let leaked = json!({"properties": {"key": {"default": "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCD"}}});
    let mut step = typed(&leaked);
    let mut found = vec![];
    redact_steps("wf-1", "Nightly", std::iter::once(&mut step), &mut found);
    assert_eq!(
        found
            .iter()
            .map(|field| field.field.as_str())
            .collect::<Vec<_>>(),
        ["output_format.schema.properties.key.default"]
    );
    // Settings and labels beside a secret's name are no secret either.
    let (_, fields) = masked_body(json!({
        "token": {"expires_in": 3600},
        "embeds": [{"fields": [{"name": "Token status", "value": "expired"}]}],
    }));
    assert!(fields.is_empty(), "{fields:?}");
}

/// `user:password` under any name ending in `user`.
#[test]
fn a_user_and_password_under_a_user_name_is_masked() {
    assert_eq!(masked_line("tool --auth-user admin:hunter2"), REDACTED);
    assert_eq!(masked_line("tool --auth-user=admin:hunter2"), REDACTED);
    assert_eq!(
        masked_args("tool", &["--auth-user", "admin:hunter2"]),
        ["--auth-user", REDACTED]
    );
    let (body, fields) = masked_body(json!({"auth_user": "admin:hunter2", "db_user": "admin"}));
    assert_eq!(fields, ["api_body.auth_user"]);
    assert_eq!(body["db_user"], "admin");
    for line in ["docker run --user 1000:1000 app", "tool --auth-user admin"] {
        assert_eq!(masked_line(line), line);
    }
}

/// A secret's name/value pair holding an object, or a default.
#[test]
fn a_name_value_pair_holding_an_object_or_a_default_is_masked() {
    let line = r#"curl -d '{"name":"DB_PASSWORD","value":{"plain":"hunter2"}}' https://x.test"#;
    assert_eq!(masked_line(line), REDACTED);
    let (body, fields) = masked_body(json!({"name": "DB_PASSWORD", "default": "hunter2"}));
    assert_eq!(fields, ["api_body.default"]);
    assert_eq!(body["name"], "DB_PASSWORD");
}

/// A shell's command string, `docker login -p` and an
/// `Authorization` value in a JSON body, plain or as a name/value pair.
#[test]
fn a_shell_command_string_a_registry_login_and_an_authorization_body_are_masked() {
    for line in [
        r#"sh -c "mysql -uroot -phunter2""#,
        r#"docker exec -it db bash -c "mysql -phunter2""#,
        r#"bash -o pipefail -c "mysql -phunter2""#,
        "docker login -u bot -p hunter2 registry.test",
        "podman login -p hunter2 registry.test",
        r#"curl -d '{"Authorization":"Bearer abc123def"}' https://x.test"#,
        r#"curl -d '{"name":"Authorization","value":"Bearer abc123def"}' https://x.test"#,
        r#"curl -d '{"key":"Cookie","value":"sid=abc123"}' https://x.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_args("docker", &["login", "-u", "bot", "-p", "hunter2"]),
        ["login", "-u", "bot", "-p", REDACTED]
    );
    let (body, fields) = masked_body(json!({
        "Authorization": "Bearer abc123def",
        "headers": [{"name": "Authorization", "value": "Bearer abc123def"}],
        "proxy": {"Authorization": "Bearer {{connection.token}}"},
    }));
    assert_eq!(
        fields,
        ["api_body.Authorization", "api_body.headers.0.value"]
    );
    assert_eq!(
        body["proxy"]["Authorization"],
        "Bearer {{connection.token}}"
    );
    for line in [
        r#"bash -c "psql -p 5432""#,
        "docker run -p 8080:80 nginx",
        "docker exec login mysql -p $DB_PASS",
    ] {
        assert_eq!(masked_line(line), line, "{line}");
    }
}

const KEY_BODY: &str = "MIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gunVTLw";
const KEY_BEGIN: &str = "-----BEGIN RSA PRIVATE KEY-----";
const KEY_END: &str = "-----END RSA PRIVATE KEY-----";

/// Round 7, rule A — a private key split over the strings of a JSON value
/// is masked from its BEGIN line through its END line at any depth, whatever
/// order its parts are stored in; in plain text, from BEGIN through its END
/// whatever lies between. The structure stays and no key is dropped.
#[test]
fn rule_a_a_private_key_is_masked_through_its_end_at_any_depth() {
    let documents = [
        json!({"pem": [KEY_BEGIN, KEY_BODY, KEY_END]}),
        json!({"tls": {"key_lines": [KEY_BEGIN, KEY_BODY, KEY_END]}}),
        json!({"a": [KEY_BEGIN, KEY_BODY], "b": KEY_END}),
        json!({"header": [KEY_BEGIN], "body": KEY_BODY, "footer": KEY_END}),
        json!({"chunks": [{"text": KEY_BEGIN}, KEY_BODY, KEY_END]}),
    ];
    for document in documents {
        let (body, _) = masked_body(document.clone());
        assert!(
            !body.to_string().contains("MIIEowIBAAKCAQEAu1SU1"),
            "{body}"
        );
        let text = document.to_string();
        let (audited, _) = crate::core::redact::redact_for_audit_artifact(&text);
        assert!(!audited.contains("MIIEowIBAAKCAQEAu1SU1"), "{audited}");
        serde_json::from_str::<Value>(&audited).unwrap();
    }
    let begun = format!("{KEY_BEGIN}\\n{KEY_BODY}");
    let ended = format!("{KEY_BODY}\\n{KEY_END}");
    let typed =
        format!(r#"{{"pem_begin": "{begun}", "note": "x", "pem_end": "{ended}", "keep": "me"}}"#);
    let (audited, _) = crate::core::redact::redact_for_audit_artifact(&typed);
    let parsed: Value = serde_json::from_str(&audited).unwrap();
    assert_eq!(parsed.as_object().map(Map::len), Some(4));
    // r9 container rule: BEGIN and END sit in this object, so all of it is
    // masked, `keep` included: key order no longer decides what is masked.
    assert_eq!(parsed["keep"], "***REDACTED***");
    assert_eq!(parsed["note"], "***REDACTED***");
    let (body, _) = masked_body(serde_json::from_str(&typed).unwrap());
    assert_eq!(body["keep"], REDACTED);
    assert!(
        !body.to_string().contains("MIIEowIBAAKCAQEAu1SU1"),
        "{body}"
    );
    for text in [
        format!(r#"printf -- "%s\n" "{KEY_BEGIN}" -- "{KEY_BODY}" "{KEY_END}""#),
        format!("key = (\"{KEY_BEGIN}\\n\" # -- key body --\n       \"{KEY_BODY}\\n\"\n       \"{KEY_END}\\n\")"),
    ] {
        let (audited, _) = crate::core::redact::redact_for_audit_artifact(&text);
        assert!(!audited.contains("MIIEowIBAAKCAQEAu1SU1"), "{audited}");
        assert!(!audited.contains(KEY_END), "{audited}");
        assert_eq!(masked_line(&text), REDACTED);
    }
}

/// Round 7, rule B — once a password program or a registry `login` has
/// appeared on a command line, its short option takes a password wherever it
/// comes; only a port is kept. No operand is counted.
#[test]
fn rule_b_a_password_option_after_a_password_program_or_login() {
    for line in [
        "docker --config /tmp/cfg login -u bot -p hunter2 registry.test",
        "docker --tlscacert ca.pem login -u bot -p hunter2 registry.test",
        "docker --log-level debug login -u bot -p hunter2 registry.test",
        "helm registry login -u x -p hunter2 r",
        "nerdctl login -u bot -p hunter2 registry.test",
        "buildah login -u bot -p hunter2 registry.test",
        r#"docker compose -f prod.yml exec db sh -c "mysql -phunter2""#,
        r#"sh -c "VAR=val mysql -phunter2""#,
        r#"bash -c "psql -p 5432; mysql -phunter2""#,
        r#"sh -c "cd /app && mysql -phunter2""#,
        "mysql -p123456",
        // The nearest known program decides: a password program's or a
        // `login`'s option takes a password whatever it looks like.
        "mysql -p12345",
        "docker exec db mysql -p12345",
        "docker login -u bot -p 12345 r",
        "sshpass -p 1234 ssh -p 2222 host",
        "mysqldump -h localhost scp -phunter2",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    for (program, args) in [
        (
            "docker",
            &[
                "--config", "/tmp/cfg", "login", "-u", "bot", "-p", "hunter2", "r",
            ][..],
        ),
        (
            "docker",
            &[
                "--tlscacert",
                "ca.pem",
                "login",
                "-u",
                "bot",
                "-p",
                "hunter2",
                "r",
            ],
        ),
        (
            "docker",
            &[
                "--log-level",
                "debug",
                "login",
                "-u",
                "bot",
                "-p",
                "hunter2",
                "r",
            ],
        ),
    ] {
        let masked = masked_args(program, args);
        assert_eq!(masked[6], REDACTED, "{args:?}");
        assert_eq!(masked[..6], args[..6]);
    }
    assert_eq!(
        masked_args("sshpass", &["-p", "1234", "ssh", "-p", "2222", "host"]),
        ["-p", REDACTED, "ssh", "-p", "2222", "host"]
    );
    assert_eq!(masked_args("mysql", &["-p12345"]), [REDACTED]);
    assert_eq!(
        masked_args("sh", &["-c", "mysql -uroot -phunter2"]),
        ["-c", REDACTED]
    );
    assert_eq!(
        masked_args(
            "bash",
            &["-c", "docker login -u bot -p hunter2 registry.test"]
        ),
        ["-c", REDACTED]
    );
    for line in [
        "docker compose -f x.yml exec mysql psql -p 5432",
        "docker-compose exec mysql psql -p 5432",
        "docker compose exec mysql psql -p 5432",
        "docker run -p 8080:80 nginx",
        "ssh -p 2222 host",
        r#"bash -c "psql -p 5432""#,
        r#"sh -c "docker run -p 8080:80 nginx""#,
        "bash deploy.sh -p 8080",
        "mysql -P 3306",
        "redis-cli -p 6379",
    ] {
        assert_eq!(masked_line(line), line, "{line}");
    }
}

/// Round 7, rule C — `user:secret` under any name holding user, username,
/// login, auth or cred, wherever it sits; `1000:1000` is kept.
#[test]
fn rule_c_user_and_password_under_any_user_name() {
    for body in [
        json!({"auth": {"user": "admin:hunter2"}}),
        json!({"auth": {"username": "admin:hunter2"}}),
        json!({"credentials": {"login": "admin:hunter2"}}),
        json!({"db_username": "admin:hunter2"}),
        json!({"name": "auth_user", "value": "admin:hunter2"}),
        json!({"Name": "DB_USER", "Value": "admin:hunter2"}),
    ] {
        let (masked, fields) = masked_body(body.clone());
        assert_eq!(fields.len(), 1, "{body} -> {masked}");
        assert!(!masked.to_string().contains("hunter2"), "{masked}");
    }
    for line in [
        "tool --auth-username admin:hunter2",
        r#"curl -d '{"name":"auth_user","value":"admin:hunter2"}' https://x.test"#,
        r#"curl -d '{"credentials":{"login":"admin:hunter2"}}' https://x.test"#,
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_args("tool", &["--auth-username", "admin:hunter2"]),
        ["--auth-username", REDACTED]
    );
    assert_eq!(
        masked_line("docker run --user 1000:1000 app"),
        "docker run --user 1000:1000 app"
    );
    let (_, fields) = masked_body(json!({
        "user": "1000:1000",
        "login_url": "https://x.test/login",
        "name": "auth_user", "value": "admin",
    }));
    assert!(fields.is_empty(), "{fields:?}");
}

// ── Round 9: one generic mechanism per finding ──────────────────

const LINE_1: &str = "MIIEpAIBAAKCAQEAs3cr3tbodyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const LINE_2: &str = "Zm9vYmFyYmF6cXV4cXV1eHh5enp5eHd2dXRzcnFwb25tbGtqaWhnZmVkY2JhAAAA";

/// Whether a secret of the round-9 inputs is still visible in `out`.
fn leaks(out: &str) -> bool {
    let low = out.to_ascii_lowercase();
    [
        "hunter2",
        "12345",
        "miieowibaak",
        "caqeau1su1l",
        "s3cr3tbody",
        "zm9vymfy",
        "proc-type",
        "abc123def",
    ]
    .iter()
    .any(|secret| low.contains(secret))
}

fn audited(text: &str) -> String {
    crate::core::redact::redact_for_audit_artifact(text).0
}

/// A Quick Exec's argv as a repository render writes it.
fn repository_args(args: &[&str]) -> Vec<String> {
    let mut quick = exec(args);
    quick.command = "printf".into();
    let mut found = vec![];
    redact_for_repository(RepositoryResource::QuickExec(&mut quick), &mut found).unwrap();
    quick.args
}

/// Round 9, rule A — a private key's BEGIN and its END mask every string of
/// the smallest container holding both (an object, an array, an argv),
/// whatever order the members are stored in; strings outside that container
/// are kept. No guess about what key material looks like.
#[test]
fn rule_a_the_smallest_container_holding_begin_and_end_is_masked() {
    let proc_type =
        format!("Proc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,ABCDEF\n\n{LINE_1}\n{LINE_2}");
    for document in [
        // Argon RED-1: the chunks sort before the header.
        json!({"header": KEY_BEGIN, "chunks": ["MIIEowIBAAK", "CAQEAu1SU1L"], "footer": KEY_END}),
        json!({"header": KEY_BEGIN, "body": format!("Proc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,0123456789ABCDEF\n\n{KEY_BODY}"), "footer": KEY_END}),
        // Claude Y1: spaces, indentation, a short last line, Proc-Type lines.
        json!({"header": KEY_BEGIN, "body": format!("{LINE_1} {LINE_2}"), "footer": KEY_END}),
        json!({"header": KEY_BEGIN, "body": format!("  {LINE_1}\n  {LINE_2}"), "footer": KEY_END}),
        json!({"header": KEY_BEGIN, "body": "s3cr3tbody==", "footer": KEY_END}),
        json!({"header": KEY_BEGIN, "body": proc_type, "footer": KEY_END}),
        // Argon RED-2: the END sorts before the BEGIN.
        json!({"header": [KEY_BEGIN], "body": KEY_BODY, "footer": KEY_END, "name": "my-workflow", "z_keep": "me"}),
        // Round 7.
        json!({"pem": [KEY_BEGIN, KEY_BODY, KEY_END]}),
        json!({"tls": {"key_lines": [KEY_BEGIN, KEY_BODY, KEY_END]}}),
        json!({"a": [KEY_BEGIN, KEY_BODY], "b": KEY_END}),
        json!({"header": [KEY_BEGIN], "body": KEY_BODY, "footer": KEY_END}),
        json!({"a_body": {"l": KEY_BODY}, "b_key": {"h": KEY_BEGIN}, "c": KEY_END}),
        json!({"chunks": [{"text": KEY_BEGIN}, KEY_BODY, KEY_END]}),
        json!({"a": format!("{KEY_BEGIN}\n{KEY_BODY}"), "b": "next", "z": "last"}),
        json!({"body": json!({"pem": [KEY_BEGIN, KEY_BODY, KEY_END]}).to_string()}),
        json!([
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            KEY_BODY,
            "-----END OPENSSH PRIVATE KEY-----"
        ]),
        json!([
            "-----BEGIN PGP PRIVATE KEY BLOCK-----",
            KEY_BODY,
            "-----END PGP PRIVATE KEY BLOCK-----"
        ]),
        // A BEGIN line split over two strings: its END masks what precedes it.
        json!({"a": "-----BEGIN RSA PRIV", "b": format!("ATE KEY-----\n{KEY_BODY}"), "c": KEY_END}),
        // The container rule masks what sits in it, not what follows it.
        json!({"pem_begin": format!("{KEY_BEGIN}\n{KEY_BODY}"), "note": "x", "pem_end": format!("{KEY_BODY}\n{KEY_END}"), "keep": "me"}),
    ] {
        let (body, _) = masked_body(document.clone());
        assert!(!leaks(&body.to_string()), "{document} -> {body}");
        assert_eq!(
            body.as_object().map(Map::len),
            document.as_object().map(Map::len),
            "{body}"
        );
        let audit = audited(&document.to_string());
        assert!(!leaks(&audit), "{document} -> {audit}");
        serde_json::from_str::<Value>(&audit).unwrap();
    }
    // What lies outside the smallest container is kept, whatever it looks like.
    for (document, kept) in [
        (
            json!({"pem": [KEY_BEGIN, KEY_BODY, KEY_END], "keep": "ordinaryWord1234"}),
            "/keep",
        ),
        (
            json!({"pem": [KEY_BEGIN, KEY_BODY, KEY_END], "x": {"y": "deploymentTarget"}}),
            "/x/y",
        ),
        (
            json!({"k": format!("{KEY_BEGIN}\n{KEY_BODY}\n{KEY_END}"), "keep": "me"}),
            "/keep",
        ),
        (
            json!({"pem": [KEY_BEGIN, KEY_BODY, KEY_END], "id": "wf-abcdefghijklmnop"}),
            "/id",
        ),
    ] {
        let (body, _) = masked_body(document.clone());
        assert_eq!(body.pointer(kept), document.pointer(kept), "{body}");
        assert!(!leaks(&body.to_string()), "{body}");
        let audit: Value = serde_json::from_str(&audited(&document.to_string())).unwrap();
        assert_eq!(audit.pointer(kept), document.pointer(kept), "{audit}");
        assert!(!leaks(&audit.to_string()), "{audit}");
    }
    for kept in [
        json!({"keep": "ordinaryWord1234", "other": "deploymentTarget"}),
        json!([
            "-----BEGIN CERTIFICATE-----",
            KEY_BODY,
            "-----END CERTIFICATE-----"
        ]),
    ] {
        assert_eq!(masked_body(kept.clone()), (kept.clone(), vec![]));
        assert_eq!(audited(&kept.to_string()), kept.to_string());
    }
    // Claude R4: an argv is a container, in the export and in a repository render.
    for args in [
        &["%s\n", KEY_BEGIN, LINE_1, LINE_2, "s3cr3tbody==", KEY_END][..],
        &["-c", "cat > key.pem", KEY_BEGIN, LINE_1, KEY_END],
        &["--", "%s\n", KEY_BEGIN, "--", KEY_BODY, KEY_END],
    ] {
        let exported = masked_args("printf", args);
        assert!(exported.iter().all(|arg| arg == REDACTED), "{exported:?}");
        let rendered = repository_args(args);
        assert!(!leaks(&rendered.join(" ")), "{rendered:?}");
        assert!(
            !rendered.iter().any(|arg| arg.contains(KEY_BEGIN)),
            "{rendered:?}"
        );
    }
    // Accepted: a private key used as an object key stays in the export, which
    // masks its value but keeps the keys a document is imported by.
    let certificate = [
        "-----BEGIN CERTIFICATE-----",
        "MIIcert",
        "-----END CERTIFICATE-----",
    ];
    assert_eq!(masked_args("printf", &certificate), certificate);
    // Plain text keeps its BEGIN-to-END rule: the lines around stay.
    let text = format!("line one\n\"{KEY_BEGIN}\",\n\"{KEY_BODY}\",\n\"{KEY_END}\"\nafter");
    let audit = audited(&text);
    assert!(!leaks(&audit) && audit.starts_with("line one\n") && audit.ends_with("\nafter"));
}

/// Round 9, rule B — an option's value is never a program word: the word
/// after a value-taking option (`-h docker`) or an `--opt=value` word. A quote
/// escaped inside a `-c` string is a quote.
#[test]
fn rule_b_the_value_of_an_option_is_never_the_program() {
    for line in [
        "mysql -h docker -p12345",
        "mysql --defaults-extra-file=/etc/mysql/docker -p12345",
        r#"sh -c "sh -c \"mysql -phunter2\"""#,
        // Round 7.
        "docker --config /tmp/cfg login -u bot -p hunter2 registry.test",
        "docker --tlscacert ca.pem login -u bot -p hunter2 registry.test",
        "docker --log-level debug login -u bot -p hunter2 registry.test",
        "helm registry login -u x -p hunter2 r",
        "nerdctl login -u bot -p hunter2 registry.test",
        "buildah login -u bot -p hunter2 registry.test",
        r#"docker compose -f prod.yml exec db sh -c "mysql -phunter2""#,
        r#"sh -c "VAR=val mysql -phunter2""#,
        r#"bash -c "psql -p 5432; mysql -phunter2""#,
        r#"sh -c "cd /app && mysql -phunter2""#,
        // Round 6.
        r#"sh -c "mysql -uroot -phunter2""#,
        r#"docker exec -it db bash -c "mysql -phunter2""#,
        "mysql docker -phunter2",
        "mysqldump -h localhost scp -phunter2",
        // A password program after an option is still read: `-S` takes no
        // value for sudo.
        "echo x | sudo -S mysql -p12345",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
        assert_eq!(masked_prompt(line), REDACTED, "{line}");
    }
    for (program, args, masked) in [
        ("mysql", &["-h", "docker", "-p12345"][..], 2),
        (
            "mysql",
            &["--defaults-extra-file=/etc/mysql/docker", "-p12345"],
            1,
        ),
        ("sh", &["-c", r#"sh -c \"mysql -phunter2\""#], 1),
        ("sh", &["-c", "mysql -uroot -phunter2"], 1),
        ("mysql", &["docker", "-phunter2"], 1),
    ] {
        let out = masked_args(program, args);
        assert_eq!(out[masked], REDACTED, "{args:?}");
        assert_eq!(out[..masked], args[..masked], "{args:?}");
    }
    for line in [
        "docker compose exec mysql psql -p 5432",
        "docker compose -f x.yml exec mysql psql -p 5432",
        "docker-compose exec mysql psql -p 5432",
        "docker run -p 8080:80 nginx",
        "ssh -p 2222 host",
        r#"bash -c "psql -p 5432""#,
        r#"sh -c "docker run -p 8080:80 nginx""#,
        "bash deploy.sh -p 8080",
        "mysql -P 3306",
        "redis-cli -p 6379",
        "psql -h mysql-host -p 5432",
        // Round 10 (Y-A): `mysql` is the value of `psql -h`, a host.
        "psql -h mysql -p 5432",
    ] {
        assert_eq!(masked_line(line), line, "{line}");
        assert_eq!(masked_prompt(line), line, "{line}");
    }
    assert_eq!(
        masked_args("psql", &["-h", "pg", "-p", "5432"]),
        ["-h", "pg", "-p", "5432"]
    );
}

/// Round 9, rule C — `{"user": "node:node"}` and a `username` of
/// `system:serviceaccount:default:builder` are names, a user agent is no user,
/// and a URL after `--login` is no password. Plural user words count. Round 10
/// narrows the exemptions: `rule_c_user_secret_splits_at_the_first_colon`.
#[test]
fn rule_c_a_user_and_password_is_two_different_parts() {
    for body in [
        json!({"user": "node:node"}),
        json!({"user_agent": "curl:8"}),
        json!({"useragent": "curl:8"}),
        json!({"username": "system:serviceaccount:default:builder"}),
        json!({"user": "1000:1000"}),
        json!({"login_url": "https://x.test/login"}),
    ] {
        assert_eq!(masked_body(body.clone()), (body.clone(), vec![]));
        assert_eq!(audited(&body.to_string()), body.to_string());
    }
    for line in [
        "tool --login https://x.test/login",
        "docker run --user node:node img",
        "docker run --user 1000:1000 img",
    ] {
        assert_eq!(masked_line(line), line);
    }
    assert_eq!(
        masked_args("tool", &["--login", "https://x.test/login"]),
        ["--login", "https://x.test/login"]
    );
    assert_eq!(
        masked_args("docker", &["run", "--user", "node:node", "img"]),
        ["run", "--user", "node:node", "img"]
    );
    for body in [
        json!({"user": "admin:hunter2"}),
        json!({"users": ["admin:hunter2"]}),
        json!({"auth": {"user": "admin:hunter2"}}),
        json!({"auth": {"username": "admin:hunter2"}}),
        json!({"credentials": {"login": "admin:hunter2"}}),
        json!({"db_username": "admin:hunter2"}),
        json!({"name": "auth_user", "value": "admin:hunter2"}),
        json!({"Name": "DB_USER", "Value": "admin:hunter2"}),
    ] {
        let (masked, fields) = masked_body(body.clone());
        assert_eq!(fields.len(), 1, "{body} -> {masked}");
        assert!(!leaks(&masked.to_string()), "{masked}");
        assert!(!leaks(&audited(&body.to_string())), "{body}");
    }
    for line in [
        "tool --auth-username admin:hunter2",
        "curl -u admin:hunter2 https://x.test",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
    }
    assert_eq!(
        masked_args("curl", &["-u", "admin:hunter2"]),
        ["-u", REDACTED]
    );
}

/// Round 9, shared gaps — a secret word ending any word of a name
/// (`PGPASSWORD`, `MYSQL_PWD`, `DB_PASS`), a secrets container, a name/value
/// pair written as a two-item array, `Set-Cookie`, a `Cookie:` line.
#[test]
fn compound_names_containers_pairs_and_cookies_are_secrets() {
    for body in [
        json!({"name": "PGPASSWORD", "value": "hunter2"}),
        json!({"PGPASSWORD": "hunter2"}),
        json!({"name": "MYSQL_PWD", "value": "hunter2"}),
        json!({"name": "DB_PASS", "value": "hunter2"}),
        json!({"DB_PASS": "hunter2"}),
        json!({"secrets": {"DB": "hunter2"}}),
        json!({"secrets": {"DB": {"port": 12345, "type": "hunter2"}}}),
        json!({"aws_credentials": {"region": "hunter2"}}),
        json!([["Authorization", "Bearer abc123def"]]),
        json!({"headers": [["Authorization", "Bearer abc123def"]]}),
        json!([["DB_PASSWORD", "hunter2"]]),
        json!({"Set-Cookie": "session=abc123def; Path=/"}),
    ] {
        let (masked, _) = masked_body(body.clone());
        assert!(!leaks(&masked.to_string()), "{body} -> {masked}");
        let audit = audited(&body.to_string());
        assert!(!leaks(&audit), "{body} -> {audit}");
    }
    for body in [
        json!({"name": "passenger", "value": "bob"}),
        json!({"compass": "north"}),
        json!({"bypass_cache": "yes"}),
        json!({"grant_types": ["password", "refresh_token"]}),
        json!({"secrets_count": 3}),
        json!({"max_tokens": 4096, "tokenizer": "cl100k"}),
        json!({"key": "password_policy", "value": "strict"}),
    ] {
        assert_eq!(masked_body(body.clone()), (body.clone(), vec![]));
        assert_eq!(audited(&body.to_string()), body.to_string());
    }
    for line in [
        "Cookie: sid=abc123def",
        "Set-Cookie: sid=abc123def; Path=/",
        "export MYSQL_PWD=hunter2",
        "export PGPASSWORD=hunter2",
        "DB_PASS=hunter2 ./run.sh",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
        assert_eq!(masked_prompt(line), REDACTED, "{line}");
    }
    assert!(secret_name("PGPASSWORD") && secret_name("MYSQL_PWD") && secret_name("DB_PASS"));
    for name in [
        "passenger",
        "compass",
        "bypass_cache",
        "tokenizer",
        "max_tokens",
    ] {
        assert!(!secret_name(name), "{name}");
    }
}

/// CPU time this thread has run, in microseconds. Wall time also counts the
/// moments a loaded runner keeps the thread waiting (up to x23.3, KT-2183).
#[cfg(unix)]
fn work_micros() -> u128 {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: fills a local timespec with this thread's CPU clock.
    let read = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut now) };
    assert_eq!(read, 0, "the thread CPU clock is readable");
    now.tv_sec as u128 * 1_000_000 + now.tv_nsec as u128 / 1_000
}

/// Windows counts thread time in scheduler ticks (15.6 ms), too coarse for
/// these runs: its nightly job keeps wall time.
#[cfg(not(unix))]
fn work_micros() -> u128 {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    ORIGIN
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_micros()
}

/// CPU time `runs` runs of `run` on `input` take, in microseconds.
fn timed(run: &dyn Fn(&str), input: &str, runs: u128) -> u128 {
    let started = work_micros();
    for _ in 0..runs {
        run(input);
    }
    work_micros() - started
}

/// The least CPU time one run of `run` takes on each of `inputs`, in
/// microseconds, over three timed loops of `runs` runs. The thread CPU clock
/// does not count work `run` hands to another thread, nor time it spends
/// blocked on a lock or on I/O.
fn best_micros(inputs: &[String; 2], runs: [u128; 2], run: &dyn Fn(&str)) -> [f64; 2] {
    let mut best = [u128::MAX; 2];
    for _ in 0..3 {
        for slot in 0..2 {
            best[slot] = best[slot].min(timed(run, &inputs[slot], runs[slot]));
        }
    }
    [0, 1].map(|slot| best[slot] as f64 / runs[slot] as f64)
}

/// Fails when sixteen times the input takes more than 32 times the CPU time,
/// three measurements in a row. Over 3 241 measurements, single linear ones
/// reached x38 on a loaded Mac (x20 on Linux), each followed by a passing retry;
/// R1 put back (each BEGIN line looking for its END in the whole rest of the
/// text) measured x48 to x109 at 2 000 lines, over ten runs.
///
/// A measurement times `make(size / 4)` and `make(4 * size)` with the same
/// work, the smaller one sixteen times as many runs, and at least a
/// millisecond of it: a core whose speed changes during a measurement (a
/// background thread moved between cores, a clock stepping up) then changes
/// both alike.
pub(crate) fn assert_linear(
    label: &str,
    make: &dyn Fn(usize) -> String,
    size: usize,
    run: &dyn Fn(&str),
) {
    let inputs = [make(size / 4), make(4 * size)];
    // The first run also pays for lazy statics and cold caches; the run
    // counts it sets serve the three measurements.
    let once = timed(run, &inputs[1], 1);
    let large_runs = 1_000u128.div_ceil(once.max(1));
    let runs = [16 * large_runs, large_runs];
    let mut seen = Vec::new();
    for _ in 0..3 {
        let [small, large] = best_micros(&inputs, runs, run);
        let ratio = large / small.max(1.0);
        let measured = format!("{small:.0}us -> {large:.0}us (x{ratio:.1})");
        // Shown by --nocapture, and with a failure.
        eprintln!("{label}: {measured}");
        if ratio < 32.0 {
            return;
        }
        seen.push(measured);
    }
    panic!("{label}: {}", seen.join(", "));
}

/// The check catches a pass that rescans the rest of its input from every
/// position.
#[test]
#[should_panic(expected = "quadratic rescan")]
fn the_linearity_check_fails_a_quadratic_pass() {
    assert_linear(
        "quadratic rescan",
        &|n| "x".repeat(n),
        2_000,
        &|text: &str| {
            let bytes = text.as_bytes();
            let total: usize = (0..bytes.len())
                .map(|start| bytes[start..].iter().filter(|byte| **byte == b'x').count())
                .sum();
            std::hint::black_box(total);
        },
    );
}

/// R1's shape, where most of the work stays linear: the audit's own pass, plus
/// a search of the whole rest of the text for an END line from every BEGIN
/// line. Caught at 1 250 lines, it is caught at the 2 000 the export test uses:
/// the rescan's share grows with the input. A loaded Mac gave x47.8 to x65.5
/// at 1 250 lines over twelve measurements, and x35.9 to x61.0 at 1 000 over
/// eighteen: too near the bound to fail every time.
#[test]
#[should_panic(expected = "a linear pass that also rescans the rest")]
fn the_linearity_check_fails_a_linear_pass_that_also_rescans_the_rest() {
    assert_linear(
        "a linear pass that also rescans the rest",
        &grep_listing,
        1_250,
        &|text: &str| {
            crate::core::redact::redact_for_audit_artifact(text);
            let mut at = 0;
            while let Some(found) = text[at..].find("-----BEGIN ") {
                at += found + "-----BEGIN ".len();
                std::hint::black_box(text[at..].find(KEY_END));
            }
        },
    );
}

/// A linear pass whose larger run is kept off the CPU for a while, as a loaded
/// runner does (up to x23.3, KT-2183): the wait is not the pass's work.
#[cfg(unix)] // reads the thread CPU clock through libc; Windows keeps wall time
#[test]
fn the_linearity_check_ignores_time_spent_off_the_cpu() {
    assert_linear("descheduled", &|n| "x".repeat(n), 400_000, &|text: &str| {
        if text.len() > 400_000 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        std::hint::black_box(text.bytes().filter(|byte| *byte == b'x').count());
    });
}

/// `n` lines of a `grep` that lists a BEGIN line in each of `n` files.
fn grep_listing(n: usize) -> String {
    (0..n)
        .map(|i| format!("src/fixtures/k{i}.pem:1:{KEY_BEGIN}\n"))
        .collect()
}

/// Every pass of the export (and the private-key pass every
/// redactor runs) takes time in proportion to its input, on the shapes that
/// were quadratic: BEGIN lines with no END (R1), unclosed objects in a line
/// (Y9), a split key in sorted members.
#[test]
fn the_export_passes_take_linear_time() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let line = |text: &str| {
        secret_flag(text, None, false);
    };
    // Sized so that R1's rescan outweighs the linear pass at the larger input.
    assert_linear("grep listing BEGIN lines", &grep_listing, 2_000, &audit);
    assert_linear(
        "bare BEGIN lines",
        &|n| format!("{KEY_BEGIN}\n").repeat(n),
        2_000,
        &audit,
    );
    assert_linear(
        "unclosed named objects",
        &|n| "{\"name\":\"DB_PASSWORD\" ".repeat(n),
        500,
        &line,
    );
    assert_linear("unclosed objects", &|n| "\"a\": {".repeat(n), 1_000, &line);
    assert_linear(
        "nested secret objects",
        &|n| "\"secret\": {\"x\": \"y1\", ".repeat(n),
        500,
        &line,
    );
    assert_linear(
        "split keys in an array",
        &|n| {
            json!(vec![
                json!({"b": KEY_BODY, "z": KEY_BEGIN, "a": KEY_END});
                n
            ])
            .to_string()
        },
        300,
        &audit,
    );
    assert_linear(
        "unterminated keys in an array",
        &|n| json!(vec![KEY_BEGIN; n]).to_string(),
        500,
        &audit,
    );
}

// ── Round 9: the audit reads JSON wherever it sits ───────────────

fn stored(text: &str) -> String {
    crate::core::redact::redact_agent_output(text)
}

const PRETTY: &str = "{\n  \"Name\": \"DB_PASSWORD\",\n  \"Value\": \"hunter2\"\n}";

/// JSON inside a log line, a sentence, a fence or a stream of
/// records is read as a document and spliced back; the text around stays.
/// Prose braces stay as written, and the scan is linear.
#[test]
fn the_audit_reads_json_wherever_it_sits() {
    let named = r#"{"Name":"DB_PASSWORD","Value":"hunter2"}"#;
    for (text, kept) in [
        (format!("2026-11-29T10:00:00Z INFO {named}"), "2026-11-29T10:00:00Z INFO {"),
        (format!("2026-11-29T10:00:00Z INFO {named}\nnext line"), "\nnext line"),
        (format!("Output: {named} done"), " done"),
        (format!("payload {named} sent"), "payload {"),
        (format!("data: {named}\n\n"), "data: {"),
        (format!("Here it is:\n```json\n{PRETTY}\n```\n"), "```json\n"),
        (
            "Here it is:\n```json\n[{\"ParameterKey\":\"DBPassword\",\"ParameterValue\":\"hunter2\"}]\n```".into(),
            "Here it is:",
        ),
        (format!("{PRETTY}\ntrailing text"), "\ntrailing text"),
        (format!("Result:\n{PRETTY}"), "Result:\n"),
        (
            r#"curl -d '{"name":"auth_user","value":"admin:hunter2"}' https://x.test"#.into(),
            "curl -d '{",
        ),
        (format!("run\r\n{named}\r\ndone"), "\r\ndone"),
    ] {
        for out in [audited(&text), stored(&text)] {
            assert!(!leaks(&out), "{text} -> {out}");
            assert!(out.contains(kept), "{text} -> {out}");
        }
    }
    // Claude R2: a key split over the records of a Docker json-file log.
    let records = [KEY_BEGIN, LINE_1, LINE_2, KEY_END]
        .map(|line| json!({"log": format!("{line}\n"), "stream": "stdout"}).to_string())
        .join("\n");
    for out in [audited(&records), stored(&records)] {
        assert!(!leaks(&out), "{out}");
        assert_eq!(out.lines().count(), 4, "{out}");
        assert!(out
            .lines()
            .all(|line| serde_json::from_str::<Value>(line).is_ok()));
    }
    for kept in [
        "{0} items",
        "if (a) { b }",
        "array[0] = x",
        "see [docs](https://x.test) {}",
        r#"{"model":"x","max_tokens":4096} then [1, 2, 3]"#,
    ] {
        assert_eq!(audited(kept), kept);
        assert_eq!(stored(kept), kept);
    }
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    assert_linear(
        "broken JSON lines",
        &|n| "x {\"a\":\n".repeat(n),
        1_000,
        &audit,
    );
    assert_linear("open brackets", &|n| "[".repeat(n), 4_000, &audit);
    assert_linear(
        "prose braces",
        &|n| "{0} items, if (a) { b } ".repeat(n),
        1_000,
        &audit,
    );
    assert_linear(
        "brackets around a word",
        &|n| format!("{}x{}", "[".repeat(n), "]".repeat(n)),
        1_000,
        &audit,
    );
    assert_linear("records", &|n| format!("{named}\n").repeat(n), 500, &audit);
}

/// A key written twice is read twice: a name naming a secret
/// masks every value of its object, a secret's name masks each of its values.
#[test]
fn every_occurrence_of_a_key_counts() {
    for document in [
        r#"{"auth_user":"admin:hunter2","auth_user":"admin"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"hunter2","Name":"LOG_LEVEL"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"hunter2","Value":"{{connection.password}}"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"hunter2","Value":""}"#,
        r#"{"Name":"DB_PASSWORD","Value":"hunter2","Name":"x"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"hunter2","Value":7}"#,
        r#"{"password":"hunter2","password":"x"}"#,
    ] {
        assert!(!leaks(&audited(document)), "{document}");
        assert!(!leaks(&stored(document)), "{document}");
        assert_eq!(
            masked_line(&format!("curl -d '{document}' https://x.test")),
            REDACTED
        );
        assert_eq!(masked_args("curl", &["-d", document]), ["-d", REDACTED]);
    }
    let kept = r#"{"Name":"LOG_LEVEL","Value":"debug","Name":"LOG_FORMAT"}"#;
    assert_eq!(audited(kept), kept);
    assert_eq!(masked_args("curl", &["-d", kept]), ["-d", kept]);
}

/// A number under a secret's name is masked by the audit as by
/// the export: one function decides for both.
#[test]
fn a_number_under_a_secret_name_is_masked_on_both_sides() {
    for document in [
        r#"{"password":123456}"#,
        r#"{"Name":"DB_PASSWORD","Value":12345}"#,
    ] {
        let out = audited(document);
        assert!(!leaks(&out), "{out}");
        serde_json::from_str::<Value>(&out).unwrap();
        assert!(!leaks(&stored(document)), "{document}");
        let (body, fields) = masked_body(serde_json::from_str(document).unwrap());
        assert_eq!(fields.len(), 1, "{body}");
    }
    for document in [
        r#"{"max_tokens":4096,"model":"x"}"#,
        r#"{"token_type":"bearer","expires_in":3600}"#,
        r#"{"password_min_length":12}"#,
    ] {
        assert_eq!(audited(document), document);
        let body: Value = serde_json::from_str(document).unwrap();
        assert_eq!(masked_body(body.clone()), (body, vec![]));
    }
}

/// Agent output that holds no secret: the line rules must leave it as is.
const KEPT_AGENT_LINES: &[&str] = &[
    "error[E0382]: borrow of moved value: `config`",
    "   --> src/main.rs:42:13",
    "warning: unused variable: `token` --> src/lib.rs:10:9",
    "   Compiling kronn v0.15.4 (/Users/me/kronn/backend)",
    "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 12.34s",
    "test result: ok. 9200 passed; 0 failed; 3 ignored; finished in 41.02s",
    "On branch main\nYour branch is up to date with 'origin/main'.",
    "[main 3f2a1b9] fix(auth): rotate the session token on login",
    " 3 files changed, 42 insertions(+), 7 deletions(-)",
    "commit 5fd3bad74e1c2a9b0d8f7e6a5b4c3d2e1f0a9b8c",
    "Author: Jane Doe <jane@example.com>",
    "ssh -p 2222 deploy@host.example.com",
    "psql -p 5432 -h localhost -U postgres app",
    "docker run -p 8080:80 -v /data:/data nginx:1.25",
    "docker compose -f docker-compose.yml up -d",
    "mkdir -p /tmp/build/output",
    "Use -p to pass the port, for example -p 8080.",
    "The -p flag sets the parent directories option.",
    "git log --oneline -n 20 --author=jane",
    "npm install --save-dev typescript@5.4.2",
    "cargo test -p kronn-l0 --lib -- export",
    "kubectl port-forward svc/api 8080:80",
    "Set the password in the settings page, then log in.",
    "The user:group pair is node:node",
    "curl -s -o /dev/null -w '%{http_code}' https://api.example.com/health",
    "mysql -h db -u root -p",
    "pg_dump -p 5432 -U app app > dump.sql",
    "redis-cli -p 6379 ping",
    "scp -P 2222 file.txt host:/tmp/",
    "rsync -avz -e 'ssh -p 2222' src/ host:dst/",
    "ls -la /etc/ssl/private",
    "grep -rn \"password\" src/ --include=*.rs",
    "export PATH=/usr/local/bin:$PATH",
    "export RUST_LOG=debug",
    "docker run --user 1000:1000 app",
    "docker run --user node:node img",
    "tool --login https://x.test/login",
    "The token expires in 3600 seconds; refresh it before then.",
    "if (a) { b } else { c }",
    "Found {0} items in [1, 2, 3]",
];

/// The audit runs the export's line reader (rules B and C, secret
/// options and variables, secret headers) on every line: it masks the value,
/// the export the field. Ordinary output stays as written.
#[test]
fn the_audit_applies_the_export_line_rules() {
    for line in [
        "mysql -phunter2",
        "docker login -u bot -p hunter2 r",
        "sshpass -p hunter2",
        "redis-cli -a hunter2",
        "mysql --password hunter2",
        "curl -u admin:hunter2",
        "--auth-username admin:hunter2",
        "export PGPASSWORD=hunter2",
        "DB_PASS=hunter2 ./run.sh",
        "mysql -h docker -p12345",
        "Cookie: sid=abc123def",
        "Set-Cookie: sid=abc123def; Path=/",
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
        for out in [audited(line), stored(line)] {
            assert!(!leaks(&out), "{line} -> {out}");
            // The value goes, the command stays readable.
            let head = line.split([' ', '=']).next().unwrap_or_default();
            assert!(out.starts_with(head), "{line} -> {out}");
        }
    }
    let both = "build ok\nmysql -phunter2\ndone";
    assert_eq!(audited(both), "build ok\nmysql -p***REDACTED***\ndone");
    assert!(KEPT_AGENT_LINES.len() >= 30);
    for line in KEPT_AGENT_LINES {
        assert_eq!(audited(line), *line);
        assert_eq!(stored(line), *line);
    }
}

/// JSON nested deeper than a parse reads fails closed: every
/// string of it is masked, wherever it sits.
#[test]
fn json_too_deep_to_read_has_every_string_masked() {
    for depth in [100, 127, 128, 200, 1_000, 100_000] {
        let named = format!(
            "{}{{\"Name\":\"DB_PASSWORD\",\"Value\":\"hunter2\"}}{}",
            "[".repeat(depth),
            "]".repeat(depth)
        );
        // The name sits outside the part a parse could still read.
        let keyed = format!(
            "{{\"password\":{}\"hunter2\"{}}}",
            "[".repeat(depth),
            "]".repeat(depth)
        );
        // Only the container's name says what its strings are, and the
        // secret is not the first string after it.
        let contained = format!(
            "{{\"secrets\":{{\"db\":{}\"admin\",\"hunter2\"{}}}}}",
            "[".repeat(depth),
            "]".repeat(depth)
        );
        for document in [named, keyed, contained] {
            for text in [document.clone(), format!("Output: {document} done")] {
                for out in [audited(&text), stored(&text)] {
                    assert!(
                        !leaks(&out),
                        "{depth}: {}",
                        &out[out.len().saturating_sub(80)..]
                    );
                }
            }
            assert_eq!(masked_args("curl", &["-d", &document]), ["-d", REDACTED]);
        }
    }
}

/// What a discussion stores goes through the same document path:
/// JSON documents, records, embedded JSON. A placeholder stays.
#[test]
fn agent_output_goes_through_the_document_path() {
    for text in [
        r#"{"Name":"DB_PASSWORD","Value":"hunter2"}"#,
        r#"{"auth_user":"admin:hunter2"}"#,
        r#"{"Authorization":"Bearer abc123def"}"#,
        r#"{"Set-Cookie":"session=abc123def; Path=/"}"#,
        "run\n{\"Name\":\"DB_PASSWORD\",\"Value\":\"hunter2\"}\n",
        r#"[["Authorization","Bearer abc123def"]]"#,
        r#"{"secrets":{"DB":"hunter2"}}"#,
    ] {
        let out = stored(text);
        assert!(!leaks(&out), "{text} -> {out}");
    }
    for kept in [
        r#"{"Authorization":"Bearer $TOKEN"}"#,
        r#"{"token":"<your-token>"}"#,
        r#"{"password":"{{connection.password}}"}"#,
        "let token = lexer.next_token();",
        r#"{"description":"Set the password, then log in."}"#,
    ] {
        assert_eq!(stored(kept), kept);
    }
}

// ── Round 10 ───────────────────────────────────────────

/// Whether a secret of the round-10 inputs is still visible in `out`.
fn r10_leaks(out: &str) -> bool {
    let low = out.to_lowercase();
    [
        "hunter2",
        "admin:admin",
        "p@ss",
        "w0rd",
        "postgres:postgres",
        "1000:1001",
        "supersecret",
        "mypassword1",
        "x1y2z3",
        "123456789",
        "miiepaibaakcaqea",
        "zm9vymfy",
        "pässwörd",
        "mastodon",
        "staple",
        "abc123def",
    ]
    .iter()
    .any(|secret| low.contains(secret))
}

/// A line masked by the export (a command, a prompt), the audit and stored
/// agent output, which keep the rest of it.
fn r10_line_masked(line: &str) {
    assert_eq!(masked_line(line), REDACTED, "{line}");
    assert_eq!(masked_prompt(line), REDACTED, "{line}");
    for out in [audited(line), stored(line)] {
        assert!(!r10_leaks(&out), "{line} -> {out}");
        assert_ne!(out, line);
    }
}

/// A line every reader keeps as written.
fn r10_line_kept(line: &str) {
    assert_eq!(masked_line(line), line);
    assert_eq!(masked_prompt(line), line);
    assert_eq!(audited(line), line);
    assert_eq!(stored(line), line);
}

/// A JSON document masked by the export, the audit and stored agent output.
fn r10_json_masked(document: &str) {
    let (body, fields) = masked_body(serde_json::from_str(document).unwrap());
    assert!(!fields.is_empty(), "{document}");
    assert!(!r10_leaks(&body.to_string()), "{body}");
    for out in [audited(document), stored(document)] {
        assert!(!r10_leaks(&out), "{document} -> {out}");
    }
}

/// A JSON document every reader keeps as written.
fn r10_json_kept(document: &str) {
    let body: Value = serde_json::from_str(document).unwrap();
    assert_eq!(masked_body(body.clone()), (body, vec![]), "{document}");
    assert_eq!(audited(document), document);
    assert_eq!(stored(document), document);
}

/// Round 10, RED-1 — `user:secret` splits at the first colon; equal parts
/// or more colons prove nothing. Ordinary: a container program's `--user`
/// given a uid:gid or user:group, `{"user": "node:node"}`, a user agent, a
/// qualified name of three parts or more under a `username` key.
#[test]
fn rule_c_user_secret_splits_at_the_first_colon() {
    for line in [
        "curl -u admin:admin https://x.test",
        "curl --user admin:admin https://x.test",
        "curl -u admin:p@ss:w0rd https://x.test",
        "curl --user=admin:admin https://x.test",
        "curl -uadmin:admin https://x.test",
        "tool --auth-username admin:admin",
        "curl -u 1000:1001 https://x.test",
    ] {
        r10_line_masked(line);
    }
    assert_eq!(
        masked_args("curl", &["-u", "admin:admin", "https://x.test"]),
        ["-u", REDACTED, "https://x.test"]
    );
    assert_eq!(
        masked_args("curl", &["--user", "admin:p@ss:w0rd"]),
        ["--user", REDACTED]
    );
    for document in [
        r#"{"auth_user":"admin:admin"}"#,
        r#"{"user":"admin:p@ss:w0rd"}"#,
        r#"{"db_user":"postgres:postgres"}"#,
        r#"{"username":"admin:p@ss:w0rd"}"#,
        r#"{"name":"auth_user","value":"admin:admin"}"#,
        r#"{"users":["admin:admin"]}"#,
    ] {
        r10_json_masked(document);
    }
    for line in [
        "docker run --user node:node img",
        "docker run --user 1000:1000 img",
        "podman run -u 1000:1000 img",
        "nerdctl run --user node:node img",
        "docker run -u www-data:www-data img",
    ] {
        r10_line_kept(line);
    }
    let args = ["run", "--user", "node:node", "img"];
    assert_eq!(masked_args("docker", &args), args);
    for document in [
        r#"{"user":"node:node"}"#,
        r#"{"user":"1000:1000"}"#,
        r#"{"user_agent":"curl:8"}"#,
        r#"{"useragent":"curl:8"}"#,
        r#"{"username":"system:serviceaccount:default:builder"}"#,
    ] {
        r10_json_kept(document);
    }
}

/// Round 10, RED-2 — JSON escaped inside a double-quoted shell word: the
/// audit masks the values the export's reader names, the same reader.
#[test]
fn the_audit_masks_escaped_json_the_export_masks() {
    for line in [
        r#"curl -d "{\"Name\":\"DB_PASSWORD\",\"Value\":\"hunter2\"}" https://x.test"#,
        r#"aws ssm put-parameter --cli-input-json "{\"Name\":\"/prod/db/password\",\"Value\":\"hunter2\"}""#,
        r#"curl -d "{\"name\":\"auth_user\",\"value\":\"admin:hunter2\"}" https://x.test"#,
        r#"curl -d "{\"password\":\"hunter2\"}" https://x.test"#,
        r#"curl -d "{\"secret\":{\"value\":\"hunter2\"}}" https://x.test"#,
    ] {
        r10_line_masked(line);
        // The value goes, the command and the names stay.
        for out in [audited(line), stored(line)] {
            assert!(
                out.contains("\\\"") && out.contains("***REDACTED***"),
                "{out}"
            );
            assert!(out.starts_with(&line[..8]), "{out}");
        }
    }
    for line in [
        r#"curl -d "{\"Name\":\"LOG_LEVEL\",\"Value\":\"debug\"}" https://x.test"#,
        r#"curl -d "{\"user_agent\":\"curl:8\"}" https://x.test"#,
    ] {
        r10_line_kept(line);
    }
    // r11, Y6 — the exact output: the value's last byte is mapped back whole.
    let line = r#"curl -d "{\"Name\":\"DB_PASSWORD\",\"Value\":\"hunter2\"}" https://x.test"#;
    let out = r#"curl -d "{\"Name\":\"DB_PASSWORD\",\"Value\":\"***REDACTED***\"}" https://x.test"#;
    assert_eq!(audited(line), out);
    assert_eq!(stored(line), out);
}

/// Round 10, Y-A — an option's value is read as a program only when no
/// program came before it on the command, or a wrapper did; never after
/// `docker run`, where it names a container.
#[test]
fn an_option_value_is_a_program_only_first_or_after_a_wrapper() {
    for line in [
        "docker run --name mysql -p 3306:3306 -d mysql:8",
        "podman run --name mysql -p 3306:3306 mysql",
        "docker run --name mariadb -p 3307:3306 mariadb:11",
        "nerdctl run --name mysql -p 3306:3306 mysql",
        "sudo docker run --name mysql -p 3306:3306 mysql:8",
        "psql -h mysql -p 5432",
    ] {
        r10_line_kept(line);
    }
    let args = ["run", "--name", "mysql", "-p", "3306:3306", "mysql:8"];
    assert_eq!(masked_args("docker", &args), args);
    for line in [
        "sudo -S mysql -phunter2",
        "time -v mysql -phunter2",
        "sudo -S mysql -u root -phunter2",
        "mysql -h docker -phunter2",
        "watch -n 5 mysql -phunter2",
    ] {
        r10_line_masked(line);
    }
    assert_eq!(
        masked_args("sudo", &["-S", "mysql", "-phunter2"]),
        ["-S", "mysql", REDACTED]
    );
}

/// Round 10, Y-B — a pair whose first item names a secret masks the second
/// whatever it reads like, in any case; only a closed list of OAuth grant
/// words leads a list, and the array a grant word holds lists grants.
#[test]
fn an_env_name_pair_masks_its_value_whatever_it_reads_like() {
    for document in [
        r#"[["DB_PASSWORD","supersecret"]]"#,
        r#"{"env":[["API_TOKEN","hunter2_token"]]}"#,
        r#"[["DB_PASSWORD","mypassword1"]]"#,
        r#"["password","hunter2"]"#,
        r#"[["db_password","supersecret"]]"#,
        r#"{"grant_types":[["db_password","supersecret"]]}"#,
    ] {
        r10_json_masked(document);
    }
    // Lowercase names whose value reads like a grant word or is short.
    for (document, value) in [
        (r#"{"env":[["api_token","x9"]]}"#, "x9"),
        (r#"[["db_password","refresh_token"]]"#, "refresh_token"),
        (r#"["password","refresh_token"]"#, "refresh_token"),
        (r#"["client_credentials","password"]"#, "password"),
        (r#"[["api_secret","client_secret"]]"#, "client_secret"),
    ] {
        let quoted = format!("\"{value}\"");
        let (body, fields) = masked_body(serde_json::from_str(document).unwrap());
        assert!(!fields.is_empty(), "{document}");
        assert!(!body.to_string().contains(&quoted), "{document} -> {body}");
        for out in [audited(document), stored(document)] {
            assert!(!out.contains(&quoted), "{document} -> {out}");
        }
    }
    for document in [
        r#"{"grant_types":["password","refresh_token"]}"#,
        r#"{"grant_type":"password"}"#,
        r#"{"response_types":["code","id_token"]}"#,
        r#"{"scopes":["openid","offline_access"]}"#,
        r#"{"token_endpoint_auth_method":"client_secret_basic"}"#,
        r#"[["grant_type","password"]]"#,
        r#"[["token_type","access_token"]]"#,
    ] {
        r10_json_kept(document);
    }
}

/// Round 10, Y-C — the line rules read the whole line, whatever the JSON
/// pass changed inside it: a document between a program and its `-p` does not
/// hide the program. Many documents on one line stay linear.
#[test]
fn the_line_rules_read_the_whole_line_around_json() {
    for line in [
        r#"sshpass -f '{"token":"x1y2z3"}' -p hunter2 ssh h"#,
        r#"mysql --init-command='{"password":"x1y2z3"}' -phunter2"#,
    ] {
        r10_line_masked(line);
        for out in [audited(line), stored(line)] {
            assert!(out.starts_with(&line[..8]), "{out}");
        }
    }
    for (line, kept) in [
        (
            r#"docker run -e '{"token":"x1y2z3"}' -p 8080:80 nginx"#,
            "-p 8080:80 nginx",
        ),
        (r#"psql -c '{"password":"x1y2z3"}' -p 5432"#, "-p 5432"),
    ] {
        for out in [audited(line), stored(line)] {
            assert!(!r10_leaks(&out), "{out}");
            assert!(out.ends_with(kept), "{out}");
        }
    }
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    assert_linear(
        "masked documents on one line",
        &|n| "{\"password\":\"x1\"} -p 1 ".repeat(n),
        500,
        &audit,
    );
}

/// Round 10, Y-D — JSON too deep to read fails closed on its numbers too.
#[test]
fn too_deep_json_has_its_numbers_masked_too() {
    for depth in [129, 300] {
        let open = "[".repeat(depth);
        let close = "]".repeat(depth);
        for document in [
            format!("{open}{{\"password\":123456789}}{close}"),
            format!("{{\"password\":{open}123456789{close}}}"),
            format!("{open}-1.5e3,123456789{close}"),
        ] {
            for text in [document.clone(), format!("Output: {document} done")] {
                for out in [audited(&text), stored(&text)] {
                    assert!(!r10_leaks(&out), "{depth}");
                    assert!(!out.contains("1.5e3"), "{depth}");
                    assert!(out.ends_with("]") || out.ends_with("}") || out.ends_with(" done"));
                }
            }
        }
    }
    let shallow = r#"[[{"count":123456789}]]"#;
    assert_eq!(audited(shallow), shallow);
    assert_eq!(stored(shallow), shallow);
}

/// Round 10, Y-E — a stream is one container: an END that no BEGIN of the
/// stream opens (a log tail) masks every earlier record, as one document does.
#[test]
fn an_end_with_no_begin_masks_the_earlier_records() {
    let record = |line: &str| json!({"log": format!("{line}\n"), "stream": "stdout"}).to_string();
    let tail = [LINE_1, LINE_2, KEY_END].map(record).join("\n");
    for text in [
        tail.clone(),
        format!("{tail}\n{}", record("done")),
        format!("Here is the tail:\n{tail}"),
        format!("{{\"l\":\"{LINE_1}\"}}\n{{\"l\":\"{LINE_2}\"}}\n{KEY_END}\nafter"),
    ] {
        for out in [audited(&text), stored(&text)] {
            assert!(!r10_leaks(&out), "{out}");
            assert_eq!(out.lines().count(), text.lines().count(), "{out}");
            for kept in ["\"done\\n\"", "Here is the tail:", "\nafter"] {
                assert_eq!(text.contains(kept), out.contains(kept), "{out}");
            }
        }
    }
    let ordinary = [record("starting"), record("ok")].join("\n");
    assert_eq!(audited(&ordinary), ordinary);
    assert_eq!(stored(&ordinary), ordinary);
}

/// Round 10, Y-F — `PWD` holding a path is the shell's working directory
/// (amended in r11, B3: `pwd` alone holding anything else is a password). A
/// container word before an ordinary noun (`secrets_manager`) makes no
/// secrets container.
#[test]
fn pwd_alone_is_a_directory_and_containers_need_a_secret_noun() {
    for line in [
        "PWD=/Users/me/kronn",
        "export PWD_HOME=/x1",
        "OLDPWD=/Users/me",
    ] {
        r10_line_kept(line);
    }
    for document in [
        r#"{"Env":["PATH=/usr/bin","PWD=/app","HOME=/root"]}"#,
        r#"{"PWD":"/app"}"#,
        r#"{"secrets_manager":{"region":"eu-west-1"}}"#,
        r#"{"secrets_manager":{"region":"eu-west-1","enabled":true}}"#,
    ] {
        r10_json_kept(document);
    }
    for line in ["MYSQL_PWD=hunter2 mysql", "export DB_PWD=hunter2"] {
        r10_line_masked(line);
    }
    for document in [
        r#"{"MYSQL_PWD":"hunter2"}"#,
        r#"{"Name":"DB_PWD","Value":"hunter2"}"#,
        r#"{"secrets":{"DB":"hunter2"}}"#,
    ] {
        r10_json_masked(document);
    }
}

/// Round 10, Y-G — under a name or an option naming a secret,
/// only an explicit placeholder is kept, by the export and the audit alike.
#[test]
fn only_an_explicit_placeholder_is_kept_under_a_secret_name() {
    for document in [
        r#"{"DB_PASSWORD":"pässwörd99"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"Mastodon_hunter2"}"#,
        r#"{"password":"correct horse battery staple"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"correct horse battery staple"}"#,
        r#"{"api_key":"todo_hunter2"}"#,
    ] {
        r10_json_masked(document);
    }
    for line in [
        "mysql -pé€hunter2",
        "curl -u é:hunter2€ x",
        "export DB_PASSWORD=pässwörd99",
    ] {
        r10_line_masked(line);
    }
    for document in [
        r#"{"token":"<your-token>"}"#,
        r#"{"password":"{{connection.password}}"}"#,
        r#"{"Authorization":"Bearer $TOKEN"}"#,
        r#"{"password":"${DB_PASSWORD}"}"#,
        r#"{"password":"***"}"#,
        r#"{"password":"REDACTED"}"#,
        r#"{"password":"changeme"}"#,
        r#"{"api_key":"xxxxxxxx"}"#,
        r#"{"password":"…"}"#,
        r#"{"password":""}"#,
    ] {
        assert_eq!(stored(document), document);
    }
    for line in [
        "tool --token <your-token>",
        "tool --password changeme",
        "mysql -p$MYSQL_PWD",
        "curl -u admin:$PASSWORD x",
    ] {
        assert_eq!(masked_line(line), line);
        assert_eq!(stored(line), line);
    }
}

/// Round 10, Y-H — a string the strict decoding refuses (a lone surrogate)
/// is decoded lossily and judged by its name.
#[test]
fn a_string_with_a_lone_surrogate_is_judged_by_its_name() {
    for document in [
        r#"{"password":"hunter2\ud800"}"#,
        r#"{"Name":"DB_PASSWORD","Value":"hunter2\udc00"}"#,
        r#"{"api_key":"\ud800hunter2"}"#,
        r#"{"Authorization":"Bearer abc123def\udfff"}"#,
        r#"{"auth_user":"admin:hunter2\ud800"}"#,
        r#"[{"password":"hunter2\ud83d"}]"#,
    ] {
        for out in [audited(document), stored(document)] {
            assert!(!r10_leaks(&out), "{out}");
            serde_json::from_str::<Value>(&out).unwrap();
        }
        assert_eq!(masked_prompt(document), REDACTED);
        assert_eq!(
            masked_line(&format!("curl -d '{document}' https://x.test")),
            REDACTED
        );
        assert_eq!(masked_args("curl", &["-d", document]), ["-d", REDACTED]);
    }
    for text in [
        "{\"password\":\"hunter2\\ud800\"}\n{\"x\":1}\n",
        "log line {\"password\":\"hunter2\\ud800\"} end",
    ] {
        for out in [audited(text), stored(text)] {
            assert!(!r10_leaks(&out), "{out}");
        }
    }
    let kept = r#"{"note":"café \ud800"}"#;
    assert_eq!(audited(kept), kept);
    assert_eq!(stored(kept), kept);
}

// ── Round 11 ───────────────────────────────────────────

/// A line the export masks whole and the audit and stored agent output write
/// as `out`.
fn r11_line(line: &str, out: &str) {
    assert_eq!(masked_line(line), REDACTED, "{line}");
    assert_eq!(masked_prompt(line), REDACTED, "{line}");
    assert_eq!(audited(line), out, "{line}");
    assert_eq!(stored(line), out, "{line}");
}

/// A JSON document the export writes as `body` and the audit and stored agent
/// output as `out`.
fn r11_json(document: &str, body: &str, out: &str) {
    let (masked, _) = masked_body(serde_json::from_str(document).unwrap());
    assert_eq!(masked.to_string(), body, "{document}");
    assert_eq!(audited(document), out, "{document}");
    assert_eq!(stored(document), out, "{document}");
}

/// `REDACTED` as a JSON string, for the export's bodies.
fn r11_quoted() -> String {
    serde_json::to_string(REDACTED).unwrap()
}

/// Round 11, B1 — a container program's `-u`/`--user` is a uid:gid only
/// while it is the last program read, or its subcommand: the image or the
/// container name and the command after them end that context.
#[test]
fn a_nested_program_ends_the_container_exemption() {
    for (line, out) in [
        (
            "docker exec c curl -u admin:hunter2 http://x",
            "docker exec c curl -u ***REDACTED*** http://x",
        ),
        (
            "docker exec c curl --user=admin:hunter2 http://x",
            "docker exec c curl --user=***REDACTED*** http://x",
        ),
        (
            "docker run --rm curlimages/curl -u admin:hunter2 http://x",
            "docker run --rm curlimages/curl -u ***REDACTED*** http://x",
        ),
        (
            "kubectl exec pod -- curl -u admin:hunter2 http://svc",
            "kubectl exec pod -- curl -u ***REDACTED*** http://svc",
        ),
        (
            "docker exec c sh -c 'curl -u admin:hunter2 http://x'",
            "docker exec c sh -c 'curl -u ***REDACTED*** http://x'",
        ),
        (
            "docker run -e FOO=bar img curl -u admin:hunter2 http://x",
            "docker run -e FOO=bar img curl -u ***REDACTED*** http://x",
        ),
    ] {
        r11_line(line, out);
    }
    for line in [
        "docker run --user node:node img",
        "docker run -u 1000:1000 --rm img cmd",
        "docker exec -u 1000:1000 c sh",
        "docker run --name web -u node:node img",
        "docker run -e FOO=bar -u node:node img",
        "docker run -p 8080:80 -u node:node img",
    ] {
        r10_line_kept(line);
    }
    assert_eq!(
        masked_args(
            "docker",
            &["exec", "c", "curl", "-u", "admin:hunter2", "http://x"]
        ),
        ["exec", "c", "curl", "-u", REDACTED, "http://x"]
    );
    assert_eq!(
        masked_args("docker", &["exec", "-u", "1000:1000", "c", "sh"]),
        ["exec", "-u", "1000:1000", "c", "sh"]
    );
}

/// Round 11, B2 — a user option its container program exempts, written
/// `--user=node:node` in one argument, is no assignment for the shape rules.
#[test]
fn an_exempted_user_argument_is_no_assignment() {
    assert_eq!(
        masked_args("docker", &["run", "--user=node:node", "img"]),
        ["run", "--user=node:node", "img"]
    );
    assert_eq!(
        masked_args("podman", &["run", "-u=1000:1000", "img"]),
        ["run", "-u=1000:1000", "img"]
    );
    assert_eq!(
        masked_args("docker", &["run", "--user", "node:node", "img"]),
        ["run", "--user", "node:node", "img"]
    );
    assert_eq!(
        masked_args("curl", &["--user=admin:hunter2", "http://x"]),
        [REDACTED, "http://x"]
    );
    assert_eq!(
        masked_args("docker", &["exec", "c", "curl", "--user=admin:hunter2"]),
        ["exec", "c", "curl", REDACTED]
    );
}

/// Round 11, B3 — `PWD` and `OLDPWD` are a password unless they hold a
/// path (`/`, `~`, `.`, `$`, a drive); another name ending in `pwd` always is
/// one.
#[test]
fn pwd_is_a_password_unless_it_holds_a_path() {
    let r = r11_quoted();
    for (document, body, out) in [
        (
            r#"{"pwd":"hunter2"}"#,
            format!(r#"{{"pwd":{r}}}"#),
            r#"{"pwd":"***REDACTED***"}"#,
        ),
        (
            r#"{"user":"admin","pwd":"hunter2"}"#,
            format!(r#"{{"pwd":{r},"user":"admin"}}"#),
            r#"{"user":"admin","pwd":"***REDACTED***"}"#,
        ),
        (
            r#"{"DB_PWD":"/srv/x"}"#,
            format!(r#"{{"DB_PWD":{r}}}"#),
            r#"{"DB_PWD":"***REDACTED***"}"#,
        ),
    ] {
        r11_json(document, &body, out);
    }
    for (line, out) in [
        ("tool --pwd hunter2", "tool --pwd ***REDACTED***"),
        ("DBPWD=hunter2 mysql", "DBPWD=***REDACTED*** mysql"),
        (
            "curl -d 'log=admin&pwd=hunter2' https://x.test/wp-login.php",
            "curl -d 'log=admin&pwd=***REDACTED***' https://x.test/wp-login.php",
        ),
        ("PWD=hunter2 ./run", "PWD=***REDACTED*** ./run"),
        ("OLDPWD=hunter2", "OLDPWD=***REDACTED***"),
        ("MYSQL_PWD=/srv/x mysql", "MYSQL_PWD=***REDACTED*** mysql"),
        ("DBPWD=/srv/x mysql", "DBPWD=***REDACTED*** mysql"),
        ("export DB_PWD=~/x", "export DB_PWD=***REDACTED***"),
    ] {
        r11_line(line, out);
    }
    for line in [
        "PWD=/Users/me/kronn",
        "export PWD_HOME=/x1",
        "cd $PWD",
        "tool --pwd /tmp/w",
        "PWD=C:\\work make",
        "export PWD=./build",
        "OLDPWD=/Users/me",
        "export oldpwd=~/src",
    ] {
        r10_line_kept(line);
    }
    for document in [
        r#"{"PWD":"/app"}"#,
        r#"{"Env":["PATH=/usr/bin","PWD=/app"]}"#,
        r#"{"pwd":"~/src"}"#,
    ] {
        r10_json_kept(document);
    }
    assert_eq!(
        masked_args("tool", &["--pwd", "hunter2"]),
        ["--pwd", REDACTED]
    );
    assert_eq!(
        masked_args("tool", &["--pwd", "/tmp/w"]),
        ["--pwd", "/tmp/w"]
    );
}

/// Round 11, Y1 — a grant key is read by its last words, in any spelling.
#[test]
fn a_grant_key_is_read_by_its_last_words() {
    for document in [
        r#"{"grantTypes":["password","refresh_token"]}"#,
        r#"{"authorized_grant_types":["password","refresh_token"]}"#,
        r#"{"allowed_grant_types":["password","refresh_token"]}"#,
        r#"{"supported_response_types":["code","id_token"]}"#,
    ] {
        r10_json_kept(document);
    }
    let r = r11_quoted();
    r11_json(
        r#"{"grantTypes":[["db_password","supersecret"]]}"#,
        &format!(r#"{{"grantTypes":[["db_password",{r}]]}}"#),
        r#"{"grantTypes":[["db_password","***REDACTED***"]]}"#,
    );
}

/// Round 11, Y2 — `docker-compose`, `podman-compose` and `docker compose`
/// run containers too.
#[test]
fn compose_programs_run_containers() {
    for line in [
        "docker-compose run --user node:node app",
        "podman-compose run -u 1000:1000 app",
        "docker compose run --user node:node app",
    ] {
        r10_line_kept(line);
    }
    for (line, out) in [
        (
            "docker-compose run app curl -u admin:hunter2 http://x",
            "docker-compose run app curl -u ***REDACTED*** http://x",
        ),
        (
            "docker compose exec app curl -u admin:hunter2 http://x",
            "docker compose exec app curl -u ***REDACTED*** http://x",
        ),
    ] {
        r11_line(line, out);
    }
}

/// Round 11, Y3 — two numbers under a singular `user` key are a uid:gid
/// (`docker inspect`); anything else there, or under another key, is not.
#[test]
fn a_user_key_holding_two_ids_is_kept() {
    for document in [
        r#"{"User":"1000:1001"}"#,
        r#"{"user":"1000:1001"}"#,
        r#"{"Config":{"User":"1000:1001","Image":"x"}}"#,
    ] {
        r10_json_kept(document);
    }
    let r = r11_quoted();
    for (document, body, out) in [
        (
            r#"{"User":"admin:1001"}"#,
            format!(r#"{{"User":{r}}}"#),
            r#"{"User":"***REDACTED***"}"#,
        ),
        (
            r#"{"db_user":"1000:1001"}"#,
            format!(r#"{{"db_user":{r}}}"#),
            r#"{"db_user":"***REDACTED***"}"#,
        ),
        (
            r#"{"User":"1000:1001:9"}"#,
            format!(r#"{{"User":{r}}}"#),
            r#"{"User":"***REDACTED***"}"#,
        ),
    ] {
        r11_json(document, &body, out);
    }
}

/// Round 11, Y4 — kubectl's `--user` names a kubeconfig user: a qualified
/// name of three parts or more (a path in the last) is kept, `user:secret`
/// is not.
#[test]
fn kubectl_user_takes_a_qualified_name() {
    for line in [
        "kubectl --user system:serviceaccount:default:builder get pods",
        "kubectl --user=system:serviceaccount:default:builder get pods",
        "kubectl --user arn:aws:eks:eu-west-1:123456789012:cluster/prod get pods",
    ] {
        r10_line_kept(line);
    }
    for (line, out) in [
        (
            "kubectl --user admin:hunter2 get pods",
            "kubectl --user ***REDACTED*** get pods",
        ),
        (
            "curl --user system:hunter2:x http://x",
            "curl --user ***REDACTED*** http://x",
        ),
    ] {
        r11_line(line, out);
    }
    assert_eq!(
        masked_args(
            "kubectl",
            &[
                "--user",
                "system:serviceaccount:default:builder",
                "get",
                "pods"
            ]
        ),
        [
            "--user",
            "system:serviceaccount:default:builder",
            "get",
            "pods"
        ]
    );
}

// ── Round 12 ───────────────────────────────────────────

/// Round 12, BLOCKING-1 — a user value its container program exempts is
/// still read for a vendor token, in one argument as in two.
#[test]
fn an_exempted_user_argument_keeps_its_vendor_token_check() {
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
    for token in [
        "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        "github_pat_11ABCDEFG0abcdefghijkl_abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTU",
        "sk-proj-Abcdefghijklmnopqrstuvwxyz0123456789ABCD",
        "sk-ant-api03-Abcdefghijklmnopqrstuvwxyz0123456789",
        concat!("xo", "xb-1234567890-1234567890123-Abcdefghijklmnopqrstuvwx"),
        "AKIAIOSFODNN7EXAMPLE",
        concat!("gl", "pat-Abcdefghij0123456789"),
        jwt,
    ] {
        for arg in [format!("--user=node:{token}"), format!("--user={token}:node")] {
            assert_eq!(
                masked_args("docker", &["run", &arg, "img"]),
                ["run", REDACTED, "img"],
                "{arg}"
            );
        }
        assert_eq!(
            masked_args("podman", &["run", &format!("-u=1000:{token}"), "img"]),
            ["run", REDACTED, "img"],
            "{token}"
        );
    }
    for (program, args) in [
        ("docker", ["run", "--user=node:node", "img"]),
        ("docker", ["run", "-u=1000:1000", "img"]),
        ("podman", ["run", "-u=1000:1000", "img"]),
    ] {
        assert_eq!(masked_args(program, &args), args);
    }
}

/// Round 12, Y — a name/value pair naming `PWD` in free text holds a
/// directory when its value is a path, as in the body, the audit and agent
/// output; another secret's name in the same object still wins.
#[test]
fn a_named_pwd_pair_holding_a_path_is_kept_in_free_text() {
    for document in [
        r#"{"Name":"PWD","Value":"/app"}"#,
        r#"{"name":"OLDPWD","value":"~/src"}"#,
        r#"{"env":[{"name":"PWD","value":"/app"}]}"#,
    ] {
        assert_eq!(masked_prompt(document), document);
        r10_json_kept(document);
    }
    let r = r11_quoted();
    for (document, body, out) in [
        (
            r#"{"Name":"PWD","Value":"hunter2"}"#,
            format!(r#"{{"Name":"PWD","Value":{r}}}"#),
            r#"{"Name":"PWD","Value":"***REDACTED***"}"#,
        ),
        (
            r#"{"Name":"DB_PWD","Value":"/app"}"#,
            format!(r#"{{"Name":"DB_PWD","Value":{r}}}"#),
            r#"{"Name":"DB_PWD","Value":"***REDACTED***"}"#,
        ),
    ] {
        assert_eq!(masked_prompt(document), REDACTED, "{document}");
        r11_json(document, &body, out);
    }
    for document in [
        r#"{"Key":"DB_PASSWORD","Name":"PWD","Value":"/app"}"#,
        r#"{"Name":"PWD","Key":"DB_PASSWORD","Value":"/app"}"#,
    ] {
        assert_eq!(masked_prompt(document), REDACTED, "{document}");
    }
}

/// Round 12, Y-OPT — the value options of a container program keep it in
/// context, so a later `-u`/`--user` is still its uid:gid; an image's own
/// command still ends the exemption.
#[test]
fn container_value_options_keep_the_user_exemption() {
    for line in [
        "docker run -v /h:/c -u node:node img",
        "docker run --name app -w /app -u 1000:1000 img",
        "docker run --volume=/h:/c --user=node:node img",
        "docker run -l team=x -u node:node img",
        "docker run -m 512m -u node:node img",
        "docker run --memory 512m -u node:node img",
        "docker run --cpus 2 -u node:node img",
        "docker run --add-host h:1.2.3.4 -u node:node img",
        "docker run --dns 8.8.8.8 -u node:node img",
        "docker run --device /dev/fuse -u node:node img",
        "docker run --tmpfs /run -u node:node img",
        "docker run --log-driver json-file -u node:node img",
        "docker run --log-opt max-size=10m -u node:node img",
        "docker run --cap-add SYS_ADMIN -u node:node img",
        "docker run --cap-drop ALL -u node:node img",
        "docker run --security-opt seccomp=unconfined -u node:node img",
        "docker run --ulimit nofile=1024 -u node:node img",
        "docker run --shm-size 1g -u node:node img",
        "docker run --pull=always -u node:node img",
        "docker exec -w /app -u 1000:1000 c sh",
        "podman run -v /h:/c -u 1000:1000 img",
        "docker compose -f x.yml run --user node:node app",
        "docker compose -p proj run --user node:node app",
        "docker compose --project-name proj run --user node:node app",
        "docker compose --profile dev run --user node:node app",
        "kubectl -n prod --user system:serviceaccount:default:builder get pods",
        "kubectl --kubeconfig /k --user system:serviceaccount:default:builder get pods",
        "kubectl --cluster prod --user system:serviceaccount:default:builder get pods",
    ] {
        r10_line_kept(line);
        let mut words = line.split(' ');
        let program = words.next().unwrap();
        let args: Vec<&str> = words.collect();
        assert_eq!(masked_args(program, &args), args, "{line}");
    }
    for (line, out) in [
        (
            "docker run -v /h:/c img curl -u admin:hunter2 http://x",
            "docker run -v /h:/c img curl -u ***REDACTED*** http://x",
        ),
        (
            "docker run -m 512m img curl -u admin:hunter2 http://x",
            "docker run -m 512m img curl -u ***REDACTED*** http://x",
        ),
        (
            "docker compose -p proj run app mysql -p hunter2",
            "docker compose -p proj run app mysql -p ***REDACTED***",
        ),
        // `--pull` alone may take no value: unknown, so it ends the exemption.
        (
            "docker run --pull always -u node:node img",
            "docker run --pull always -u ***REDACTED*** img",
        ),
    ] {
        r11_line(line, out);
    }
    assert_eq!(
        masked_args(
            "docker",
            &["run", "--pull", "always", "-u", "node:node", "img"]
        ),
        ["run", "--pull", "always", "-u", REDACTED, "img"]
    );
    assert_eq!(
        masked_args(
            "docker",
            &[
                "run",
                "-v",
                "/h:/c",
                "img",
                "curl",
                "-u",
                "admin:hunter2",
                "http://x"
            ]
        ),
        ["run", "-v", "/h:/c", "img", "curl", "-u", REDACTED, "http://x"]
    );
}

// ── Round 13 ───────────────────────────────────────────

/// Round 13, BLOCKING-A — under a container program only its own value
/// options take a value: a flag without one (`-P`, podman exec's `-l`) does
/// not hide the image's command, whose `-u` stays masked.
#[test]
fn container_flags_without_a_value_end_the_user_exemption() {
    for (line, out) in [
        (
            "docker run --rm -P curlimages/curl -u admin:hunter2 http://x",
            "docker run --rm -P curlimages/curl -u ***REDACTED*** http://x",
        ),
        (
            "podman run -P curlimages/curl -u admin:hunter2 http://x",
            "podman run -P curlimages/curl -u ***REDACTED*** http://x",
        ),
        (
            "podman exec -l curl -u admin:hunter2 http://x",
            "podman exec -l curl -u ***REDACTED*** http://x",
        ),
        (
            "docker compose run -P curl -u admin:hunter2 http://x",
            "docker compose run -P curl -u ***REDACTED*** http://x",
        ),
        // `-h` is `--hostname` after docker/podman run or create only.
        (
            "docker exec -h curl -u admin:hunter2 http://x",
            "docker exec -h curl -u ***REDACTED*** http://x",
        ),
        (
            "podman exec -h curl -u admin:hunter2 http://x",
            "podman exec -h curl -u ***REDACTED*** http://x",
        ),
        (
            "docker compose run -h curl -u admin:hunter2 http://x",
            "docker compose run -h curl -u ***REDACTED*** http://x",
        ),
        (
            "docker compose exec -h curl -u admin:hunter2 http://x",
            "docker compose exec -h curl -u ***REDACTED*** http://x",
        ),
        (
            "docker start -h curl -u admin:hunter2",
            "docker start -h curl -u ***REDACTED***",
        ),
        (
            "kubectl -h curl --user admin:hunter2:x",
            "kubectl -h curl --user ***REDACTED***",
        ),
        // `-H` is docker's global `--host`, before the subcommand only.
        (
            "docker exec -H curl -u admin:hunter2 http://x",
            "docker exec -H curl -u ***REDACTED*** http://x",
        ),
        // A container named `container` is no management word.
        (
            "docker exec container curl -u admin:hunter2 http://x",
            "docker exec container curl -u ***REDACTED*** http://x",
        ),
        (
            "docker exec container run -u admin:hunter2",
            "docker exec container run -u ***REDACTED***",
        ),
        // B3: a container or service named like a subcommand is no subcommand.
        (
            "docker exec run -u admin:hunter2",
            "docker exec run -u ***REDACTED***",
        ),
        (
            "docker exec create -u admin:hunter2",
            "docker exec create -u ***REDACTED***",
        ),
        (
            "docker compose exec run -u admin:hunter2",
            "docker compose exec run -u ***REDACTED***",
        ),
        (
            "docker exec run -h curl -u admin:hunter2 http://x",
            "docker exec run -h curl -u ***REDACTED*** http://x",
        ),
    ] {
        r11_line(line, out);
    }
    for program in ["docker", "podman"] {
        assert_eq!(
            masked_args(
                program,
                &["exec", "-h", "curl", "-u", "admin:hunter2", "http://x"]
            ),
            ["exec", "-h", "curl", "-u", REDACTED, "http://x"],
            "{program}"
        );
    }
    let args = ["container", "run", "-u", "node:node", "img"];
    assert_eq!(masked_args("docker", &args), args);
    assert_eq!(
        masked_args("docker", &["exec", "run", "-u", "admin:hunter2"]),
        ["exec", "run", "-u", REDACTED]
    );
    for line in [
        "docker compose run -u node:node app",
        "docker container run -u node:node img",
    ] {
        r10_line_kept(line);
    }
    assert_eq!(
        masked_args(
            "docker",
            &[
                "run",
                "-P",
                "curlimages/curl",
                "-u",
                "admin:hunter2",
                "http://x"
            ]
        ),
        ["run", "-P", "curlimages/curl", "-u", REDACTED, "http://x"]
    );
    assert_eq!(
        masked_args(
            "podman",
            &["exec", "-l", "curl", "-u", "admin:hunter2", "http://x"]
        ),
        ["exec", "-l", "curl", "-u", REDACTED, "http://x"]
    );
    for line in [
        "docker run -v /h:/c -u node:node img",
        "docker run --name app -w /app -u 1000:1000 img",
        "docker run -l team=x -u node:node img",
        "docker create -l team=x -u node:node img",
        "docker compose -f x.yml run --user node:node app",
        "kubectl -n prod --user system:serviceaccount:default:builder get pods",
        "docker run -h web -u node:node img",
        "docker container run -l x -u node:node img",
        "docker -H tcp://h:2375 run -u node:node img",
    ] {
        r10_line_kept(line);
    }
}

/// Every container command read by one grammar (see
/// `CONTAINER_ACTIONS`): `None` is kept on every surface; `Some(out)` is
/// masked whole by the export and written `out` by the audit and agent
/// output, and its argument array masks the same words.
#[test]
fn container_commands_follow_one_grammar() {
    let r = "***REDACTED***";
    let cases: [(&str, bool); 44] = [
        // Argon r13c: a second MGMT word.
        ("docker compose compose run -u admin:hunter2", true),
        ("docker container compose run -u admin:hunter2", true),
        ("docker-compose compose run -u admin:hunter2", true),
        // An option's value is never MGMT or ACTION.
        ("docker -H container exec run -u admin:hunter2", true),
        // B1: a nested program ends the context.
        ("docker exec c curl -u admin:hunter2 http://x", true),
        (
            "docker run --rm curlimages/curl -u admin:hunter2 http://x",
            true,
        ),
        ("kubectl exec pod -- curl -u admin:hunter2 http://svc", true),
        // B3: a second ACTION names a container or service.
        ("docker exec run -u admin:hunter2", true),
        ("docker exec create -u admin:hunter2", true),
        ("docker compose exec run -u admin:hunter2", true),
        ("docker exec run -h curl -u admin:hunter2 http://x", true),
        ("docker exec container run -u admin:hunter2", true),
        ("docker exec container curl -u admin:hunter2 http://x", true),
        // BLOCKING-A: flags without a value.
        (
            "docker run --rm -P curlimages/curl -u admin:hunter2 http://x",
            true,
        ),
        (
            "podman run -P curlimages/curl -u admin:hunter2 http://x",
            true,
        ),
        ("podman exec -l curl -u admin:hunter2 http://x", true),
        ("docker compose run -P curl -u admin:hunter2 http://x", true),
        ("docker exec -h curl -u admin:hunter2 http://x", true),
        ("podman exec -h curl -u admin:hunter2 http://x", true),
        ("docker compose run -h curl -u admin:hunter2 http://x", true),
        (
            "docker compose exec -h curl -u admin:hunter2 http://x",
            true,
        ),
        ("docker start -h curl -u admin:hunter2", true),
        ("docker exec -H curl -u admin:hunter2 http://x", true),
        // An option outside the closed list before the action.
        (
            "docker --tls run curlimages/curl -u admin:hunter2 http://x",
            true,
        ),
        // Kept: the grammar's own forms (r14: `--dry-run` is a compose switch).
        ("docker compose --dry-run run -u admin:hunter2 app", false),
        ("docker compose -p create run -u node:node app", false),
        ("docker compose -f run.yml run --user node:node app", false),
        (
            "docker --context compose run -h web -u node:node img",
            false,
        ),
        ("docker container run -l x -u node:node img", false),
        ("docker container run -u node:node img", false),
        ("docker compose run -u node:node app", false),
        ("podman container create -u 1000:1000 img", false),
        ("docker-compose run --user node:node app", false),
        ("docker run -v /h:/c -u node:node img", false),
        ("docker run --name app -w /app -u 1000:1000 img", false),
        ("docker run -l team=x -u node:node img", false),
        ("docker create -l team=x -u node:node img", false),
        ("docker run -h web -u node:node img", false),
        ("docker -H tcp://h:2375 run -u node:node img", false),
        ("docker exec -u 1000:1000 c sh", false),
        ("docker compose -f x.yml run --user node:node app", false),
        (
            "kubectl -n prod --user system:serviceaccount:default:builder get pods",
            false,
        ),
        // A container's `-u` is its user:group (r12 decision), so a value
        // read as a value leaves the action, and its `-u`, in place.
        ("docker compose -f run exec -u admin:hunter2", false),
        ("docker compose -p create run -u admin:hunter2", false),
    ];
    for (line, masked) in cases {
        let mut words = line.split(' ');
        let program = words.next().unwrap();
        let args: Vec<&str> = words.collect();
        if !masked {
            r10_line_kept(line);
            assert_eq!(masked_args(program, &args), args, "{line}");
            continue;
        }
        let out = line.replace("admin:hunter2", r);
        r11_line(line, &out);
        let expected: Vec<&str> = out
            .split(' ')
            .skip(1)
            .map(|word| if word.contains(r) { REDACTED } else { word })
            .collect();
        assert_eq!(masked_args(program, &args), expected, "{line}");
    }
}

// ── Round 14 ───────────────────────────────────────────

/// `Some(out)`: masked whole by the export, written `out` by the audit and
/// agent output. `None`: kept on every surface.
fn r14_cases(cases: &[(&str, Option<&str>)]) {
    for &(line, out) in cases {
        match out {
            Some(out) => r11_line(line, out),
            None => r10_line_kept(line),
        }
    }
}

/// Round 14 L1 — an operator glued to a container option's value starts
/// a new command, which the container's user:group rule no longer covers.
#[test]
fn a_glued_operator_ends_the_container_command() {
    r14_cases(&[
        (
            "docker run -e A=1&&curl -u admin:hunter2 http://x",
            Some("docker run -e A=1&&curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e A=1;curl -u admin:hunter2 http://x",
            Some("docker run -e A=1;curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e A=1|curl -u admin:hunter2 http://x",
            Some("docker run -e A=1|curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -d --name app&curl -u admin:hunter2 http://x",
            Some("docker run -d --name app&curl -u ***REDACTED*** http://x"),
        ),
        // Quoted, the `&` is the value's own.
        (
            "docker run -e \"URL=http://x?a=1&b=2\" -u node:node img",
            None,
        ),
    ]);
}

/// Round 14 L2 — a substitution in a container option's value is a
/// command of its own; the container's resumes after it.
#[test]
fn a_substitution_is_a_command_of_its_own() {
    r14_cases(&[
        (
            "docker run --env-file <(curl -u admin:hunter2 http://vault/env) img",
            Some("docker run --env-file <(curl -u ***REDACTED*** http://vault/env) img"),
        ),
        (
            "docker run --name $(curl -s -u admin:hunter2 http://x) img",
            Some("docker run --name $(curl -s -u ***REDACTED*** http://x) img"),
        ),
        (
            "docker exec -w `curl -u admin:hunter2 http://x` c sh",
            Some("docker exec -w `curl -u ***REDACTED*** http://x` c sh"),
        ),
        (
            "docker exec -e T=\"$(curl -u admin:hunter2 http://x)\" c env",
            Some("docker exec -e T=\"$(curl -u ***REDACTED*** http://x)\" c env"),
        ),
        // The audit masks `TOKEN=$(curl` first: its leftover `)` still closes.
        (
            "docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img",
            Some("docker run -e TOKEN=***REDACTED*** -u ***REDACTED*** http://vault/t) img"),
        ),
        ("docker run -v $(pwd):/app -u node:node img", None),
        ("docker run -e X=$(cat f) -u node:node img", None),
        ("docker run -w `pwd` -u node:node img", None),
        ("docker run --name $(echo $(whoami)) -u node:node img", None),
    ]);
    let line = "docker run -e TOKEN=$(cat t) -u node:node img";
    let out = "docker run -e TOKEN=***REDACTED*** t) -u node:node img";
    assert_eq!(audited(line), out);
}

/// Round 14 L3 — a container option's value may start with `-` (pflag
/// takes the next word): the word after it is the image.
#[test]
fn a_container_option_value_may_look_like_an_option() {
    r14_cases(&[
        (
            "docker run -e -h curlimages/curl -u admin:hunter2 http://x",
            Some("docker run -e -h curlimages/curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run --label -v curlimages/curl -u admin:hunter2 http://x",
            Some("docker run --label -v curlimages/curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run --entrypoint -h curlimages/curl -u admin:hunter2 http://x",
            Some("docker run --entrypoint -h curlimages/curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e -l curlimages/curl -u admin:hunter2 http://x",
            Some("docker run -e -l curlimages/curl -u ***REDACTED*** http://x"),
        ),
        ("docker run -e -u node:node img", None),
    ]);
    for option in ["-e", "--label"] {
        for value in ["-h", "-v", "-l"] {
            let args = [
                "run",
                option,
                value,
                "curlimages/curl",
                "-u",
                "admin:hunter2",
                "http://x",
            ];
            let mut expected = args;
            expected[5] = REDACTED;
            assert_eq!(masked_args("docker", &args), expected, "{args:?}");
        }
    }
    let args = ["run", "-e", "A=1", "-u", "node:node", "img"];
    assert_eq!(masked_args("docker", &args), args);
}

/// Round 14 L4 — curl's `u` at the end of a cluster of short flags takes
/// the user, glued or next; no other program's `-…u` does.
#[test]
fn curl_reads_its_user_in_a_flag_cluster() {
    r14_cases(&[
        (
            "curl -su admin:hunter2 http://x",
            Some("curl -su ***REDACTED*** http://x"),
        ),
        (
            "curl -fsSu admin:hunter2 http://x",
            Some("curl -fsSu ***REDACTED*** http://x"),
        ),
        (
            "curl -fsSuadmin:hunter2 http://x",
            Some("curl -fsSu***REDACTED*** http://x"),
        ),
        (
            "curl -XPOST -su admin:hunter2 http://x",
            Some("curl -XPOST -su ***REDACTED*** http://x"),
        ),
        // `-o` takes `u` as its file.
        ("curl -sou http://x", None),
        ("curl -sou admin:hunter2", None),
        ("ls -lu /tmp", None),
        ("sort -u file", None),
        ("cut -d: -f1 -u x", None),
        ("grep -iu x", None),
    ]);
    let args = ["-su", "admin:hunter2", "http://x"];
    assert_eq!(masked_args("curl", &args), ["-su", REDACTED, "http://x"]);
    let args = ["-fsSuadmin:hunter2", "http://x"];
    assert_eq!(masked_args("curl", &args), [REDACTED, "http://x"]);
    let args = ["-lu", "/tmp"];
    assert_eq!(masked_args("ls", &args), args);
}

/// Round 14 O1 — `$(id -u):$(id -g)` is the caller's uid:gid: its
/// `-u):$(id` closes a substitution and is no glued user.
#[test]
fn the_id_idiom_is_kept() {
    r14_cases(&[
        ("docker run -u $(id -u):$(id -g) img", None),
        ("docker run --user \"$(id -u):$(id -g)\" img", None),
        ("docker run --user=$(id -u):$(id -g) img", None),
    ]);
    let args = ["run", "-u", "$(id", "-u):$(id", "-g)", "img"];
    assert_eq!(masked_args("docker", &args), args);
    let args = ["run", "--user", "$(id -u):$(id -g)", "img"];
    assert_eq!(masked_args("docker", &args), args);
}

/// The global options `docker --help` and `docker compose
/// --help` list keep the context; any other still ends it.
#[test]
fn proven_global_options_keep_the_container_context() {
    r14_cases(&[
        ("docker --tls run -u node:node img", None),
        ("docker --tlsverify --debug run -u node:node img", None),
        ("docker -D run -u node:node img", None),
        ("docker -l debug run -u node:node img", None),
        ("docker --log-level=debug run -u node:node img", None),
        ("docker --log-level debug run -u node:node img", None),
        (
            "docker compose --project-directory /p run -u node:node app",
            None,
        ),
        ("docker compose --ansi never run -u node:node app", None),
        ("docker compose --progress plain run -u node:node app", None),
        ("docker-compose --dry-run run -u node:node app", None),
        ("docker compose --dry-run run -u admin:hunter2 app", None),
        // Unproven: podman's globals, compose's other options.
        (
            "podman --remote run -u node:node img",
            Some("podman --remote run -u ***REDACTED*** img"),
        ),
        (
            "docker compose --verbose run -u admin:hunter2 app",
            Some("docker compose --verbose run -u ***REDACTED*** app"),
        ),
    ]);
    let args = ["--log-level", "debug", "run", "-u", "node:node", "img"];
    assert_eq!(masked_args("docker", &args), args);
}

// ── Round 15 ───────────────────────────────────────────

/// Round 15 D1(b) — a substitution's program is read inside its quotes.
#[test]
fn a_quoted_program_opens_its_substitution() {
    r14_cases(&[(
        "docker run --name $(\"curl\" -su admin:hunter2 http://x) img",
        Some("docker run --name $(\"curl\" -su ***REDACTED*** http://x) img"),
    )]);
}

/// Round 15 D3 — a word a split on blanks cannot follow inside a
/// substitution (a quote before its close, a bare `(`, `$((`) freezes it: the
/// rest of the line stays in its command, armed, and never pops early.
#[test]
fn an_ambiguous_substitution_never_closes() {
    r14_cases(&[
        (
            "docker run --name $(curl http://x/$((1+1)) -u admin:hunter2) img",
            Some("docker run --name $(curl http://x/$((1+1)) -u ***REDACTED***) img"),
        ),
        (
            "docker run --name $(curl -H \"User-Agent: ci (kronn)\" -u admin:hunter2 http://x) img",
            Some(
                "docker run --name $(curl -H \"User-Agent: ci (kronn)\" -u ***REDACTED*** http://x) img",
            ),
        ),
        (
            "docker run --env-file <(curl -H 'X: (a)' -u admin:hunter2 http://vault/env) img",
            Some(
                "docker run --env-file <(curl -H 'X: (a)' -u ***REDACTED*** http://vault/env) img",
            ),
        ),
        (
            "docker run -e N=$(mysql -e \"select count(*) from t\" -phunter2 db) img",
            Some("docker run -e N=$(mysql -e \"select count(*) from t\" -p***REDACTED*** db) img"),
        ),
        // Accepted: a quoted argument inside fails closed.
        (
            "docker run -e X=\"$(printf '%s' a)\" -u node:node img",
            Some("docker run -e X=\"$(printf '%s' a)\" -u ***REDACTED*** img"),
        ),
        ("docker run --name $(echo $(whoami)) -u node:node img", None),
        ("docker run --name $(echo `whoami`) -u node:node img", None),
        ("docker run --name \"$(echo a b)\" -u node:node img", None),
        ("echo $((1+2))", None),
    ]);
}

/// A lone backtick or `)` opens or closes a substitution too.
#[test]
fn a_lone_backtick_or_paren_opens_and_closes() {
    r14_cases(&[
        (
            "docker exec -w ` curl -u admin:hunter2 http://x ` c sh",
            Some("docker exec -w ` curl -u ***REDACTED*** http://x ` c sh"),
        ),
        ("docker run --name $( whoami ) -u node:node img", None),
        ("docker run --name $( echo x ) -u node:node img", None),
        // r16: curl is on the line, so the coarse reader masks `-u` (accepted).
        (
            "docker run --name $(curl -s http://x ) -u node:node img",
            Some("docker run --name $(curl -s http://x ) -u ***REDACTED*** img"),
        ),
        ("docker run --name $(basename $PWD) -u node:node img", None),
        ("docker run --name $(basename $HOME) -u node:node img", None),
    ]);
}

/// Round 15 L1 — an operator outside quotes ends the command, whatever
/// the quotes around it; one inside them is the value's own.
#[test]
fn an_operator_outside_quotes_ends_the_command() {
    r14_cases(&[
        (
            "docker run -e \"A=1\"&&curl -u admin:hunter2 http://x",
            Some("docker run -e \"A=1\"&&curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e 'A=1'|curl -u admin:hunter2 http://x",
            Some("docker run -e 'A=1'|curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -d --name \"app\"&curl -u admin:hunter2 http://x",
            Some("docker run -d --name \"app\"&curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e A=\"1\";curl -u admin:hunter2 http://x",
            Some("docker run -e A=\"1\";curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e A=1&&\"curl\" -u admin:hunter2 http://x",
            Some("docker run -e A=1&&\"curl\" -u ***REDACTED*** http://x"),
        ),
        ("X=\"a;b\" make", None),
        ("curl \"http://x?a=1&b=2\" -o out", None),
        ("make 2>&1 | tee log", None),
        ("sh -c 'a && b'", None),
        ("curl -fsSL https://x/i.sh | sh", None),
    ]);
}

/// Round 15 D1(a), D2(a) — the audit and agent output read the original
/// line with the export's reader: the pattern masking `TOKEN=$(curl` no
/// longer hides the substitution, whatever parentheses the line holds.
#[test]
fn the_audit_reads_the_original_line() {
    r14_cases(&[
        (
            "docker run -e TOKEN=$(curl -su admin:hunter2 http://vault/t) img",
            Some("docker run -e TOKEN=***REDACTED*** -su ***REDACTED*** http://vault/t) img"),
        ),
        (
            "(docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img",
            Some("(docker run -e TOKEN=***REDACTED*** -u ***REDACTED*** http://vault/t) img"),
        ),
        (
            "echo \"(\"; docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img",
            Some(
                "echo \"(\"; docker run -e TOKEN=***REDACTED*** -u ***REDACTED*** http://vault/t) img",
            ),
        ),
        (
            "docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img # (todo",
            Some(
                "docker run -e TOKEN=***REDACTED*** -u ***REDACTED*** http://vault/t) img # (todo",
            ),
        ),
    ]);
    // The patterns' own shaping stays where both read a value.
    let line = "curl -H \"Authorization: Bearer abc123def456\" http://x";
    let out = "curl -H \"Authorization: Bearer ***REDACTED***\" http://x";
    r11_line(line, out);
}

/// Round 15 L4 — `-#`, curl's progress bar, takes no value in a cluster.
#[test]
fn curl_reads_its_user_after_a_progress_bar_flag() {
    r14_cases(&[
        (
            "curl -#u admin:hunter2 http://x",
            Some("curl -#u ***REDACTED*** http://x"),
        ),
        (
            "curl -s#u admin:hunter2 http://x",
            Some("curl -s#u ***REDACTED*** http://x"),
        ),
    ]);
    let args = ["-#u", "admin:hunter2", "http://x"];
    assert_eq!(masked_args("curl", &args), ["-#u", REDACTED, "http://x"]);
}

// ── Round 16 ───────────────────────────────────────────

/// Round 16 D-R15-1 — an operator quoted in a substitution's argument no
/// longer leaves a password option in clear: the coarse reader has no grammar.
#[test]
fn a_quoted_operator_leaves_no_password_in_clear() {
    r14_cases(&[
        (
            "docker run -e N=$(mysql -e \"select 1; select 2\" -phunter2 db) img",
            Some("docker run -e N=$(mysql -e \"select 1; select 2\" -p***REDACTED*** db) img"),
        ),
        (
            "docker run --name $(curl -H \"Accept: text/html; q=0.9\" -u admin:hunter2 http://x) img",
            Some(
                "docker run --name $(curl -H \"Accept: text/html; q=0.9\" -u ***REDACTED*** http://x) img",
            ),
        ),
        (
            "docker run --name $(curl -H \"X: a | b\" -u admin:hunter2 http://x) img",
            Some("docker run --name $(curl -H \"X: a | b\" -u ***REDACTED*** http://x) img"),
        ),
    ]);
    let script = "docker run -e N=$(mysql -e \"select 1; select 2\" -phunter2 db) img";
    assert_eq!(masked_args("sh", &["-c", script]), ["-c", REDACTED]);
}

/// Round 16 D-R15-2 — a bare `(` or `$((` in the word that opens a
/// substitution freezes the line.
#[test]
fn a_bare_paren_in_the_opening_word_freezes_the_line() {
    r14_cases(&[
        (
            "docker run --name ($(curl -A kronn) -u admin:hunter2 http://x) img",
            Some("docker run --name ($(curl -A kronn) -u ***REDACTED*** http://x) img"),
        ),
        (
            "docker run --name \"($(curl -A kronn) -u admin:hunter2 http://x)\" img",
            Some("docker run --name \"($(curl -A kronn) -u ***REDACTED*** http://x)\" img"),
        ),
        (
            "docker run --name $((curl -u admin:hunter2 http://x)) img",
            Some("docker run --name $((curl -u ***REDACTED*** http://x)) img"),
        ),
        (
            "echo $((curl -u admin:hunter2 http://x))",
            Some("echo $((curl -u ***REDACTED*** http://x))"),
        ),
    ]);
}

/// Round 16 D-R15-3 — an operator glued before an opener, or after a
/// close, starts a command the container's rule no longer covers.
#[test]
fn a_glued_operator_around_a_substitution_starts_a_command() {
    r14_cases(&[
        (
            "docker run -e \"A=1\"&&$(curl -u admin:hunter2 http://x) img",
            Some("docker run -e \"A=1\"&&$(curl -u ***REDACTED*** http://x) img"),
        ),
        (
            "docker run -e A=1;$(curl -u admin:hunter2 http://x) img",
            Some("docker run -e A=1;$(curl -u ***REDACTED*** http://x) img"),
        ),
        (
            "docker run --name $(echo a)&&curl -u admin:hunter2 http://x",
            Some("docker run --name $(echo a)&&curl -u ***REDACTED*** http://x"),
        ),
        ("docker run --name $( echo x ) -u node:node img", None),
    ]);
    let args = [
        "run",
        "--name",
        "$(echo a)&&curl",
        "-u",
        "admin:hunter2",
        "http://x",
    ];
    let out = [
        "run",
        "--name",
        "$(echo a)&&curl",
        "-u",
        REDACTED,
        "http://x",
    ];
    assert_eq!(masked_args("docker", &args), out);
}

/// An escape or a `${…}` holding a `)` closes
/// nothing a split on blanks can see: the line freezes.
#[test]
fn an_escape_or_a_parameter_expansion_freezes_the_line() {
    r14_cases(&[
        (
            "docker run --name $(curl ${x%)} -u admin:hunter2 http://x) img",
            Some("docker run --name $(curl ${x%)} -u ***REDACTED*** http://x) img"),
        ),
        (
            "docker run --name $(curl ${x//)/} -u admin:hunter2 http://x) img",
            Some("docker run --name $(curl ${x//)/} -u ***REDACTED*** http://x) img"),
        ),
        (
            "docker run --name $(curl http://x/a\\) -u admin:hunter2) img",
            Some("docker run --name $(curl http://x/a\\) -u ***REDACTED***) img"),
        ),
        (
            "docker run --name $(echo x\\) -u admin:hunter2) img",
            Some("docker run --name $(echo x\\) -u ***REDACTED***) img"),
        ),
        (
            "docker exec -w `curl http://x/\\` -u admin:hunter2` c sh",
            Some("docker exec -w `curl http://x/\\` -u ***REDACTED***` c sh"),
        ),
        (
            "docker run -e N=$(mysql -e x${y%)} -phunter2 db) img",
            Some("docker run -e N=$(mysql -e x${y%)} -p***REDACTED*** db) img"),
        ),
    ]);
}

/// Round 16 D-R15-4, verifier B — a pattern masking part of a reader
/// value leaves none of the rest in clear.
#[test]
fn a_partly_masked_reader_value_leaves_nothing_in_clear() {
    r14_cases(&[
        (
            "Authorization:\tBearer abc123def456 curl -u admin:hunter2 http://x",
            Some("Authorization:\tBearer ***REDACTED*** ***REDACTED***"),
        ),
        (
            "Authorization: Bearer abc123def456   -u admin:hunter2",
            Some("Authorization: Bearer ***REDACTED***   ***REDACTED***"),
        ),
        (
            "curl -u admin:hunter2-AKIAABCDEFGHIJKLMNOP http://x",
            Some("curl -u ***REDACTED******REDACTED*** http://x"),
        ),
        (
            "curl -u admin:AKIAABCDEFGHIJKLMNOP-hunter2 http://x",
            Some("curl -u ***REDACTED******REDACTED******REDACTED*** http://x"),
        ),
        (
            "curl -u sk_live_ABCDEFGHIJKLMNOPQRST.x:y http://x",
            Some("curl -u ***REDACTED******REDACTED******REDACTED*** http://x"),
        ),
    ]);
    let line = "curl -u AKIAIOSFODNN7EXAMPLE:hunter2 http://x";
    assert_eq!(masked_line(line), REDACTED);
    assert_eq!(masked_prompt(line), REDACTED);
    let out = "curl -u ***REDACTED******REDACTED***:***REDACTED*** http://x";
    assert_eq!(audited(line), out);
    assert_eq!(stored(line), "curl -u ***REDACTED*** http://x");
    // A secret holding a later literal segment aligns once, or fails closed.
    let line = "TOKEN=\"x PASSWORD=y\" PASSWORD=z curl -u admin:hunter2 http://h";
    let out = "TOKEN=\"***REDACTED***\" PASSWORD=***REDACTED*** curl -u ***REDACTED*** http://h";
    assert_eq!(audited(line), out);
    let out = "TOKEN=\"x PASSWORD=y\" PASSWORD=z curl -u ***REDACTED*** http://h";
    assert_eq!(stored(line), out);
}

/// The coarse reader: from a fragment naming a credential
/// program to the end of the line, its credential options. A later
/// `-u user:group` on a curl line is masked (accepted, fail closed); without
/// a credential program the line is read as before.
#[test]
fn the_coarse_reader_arms_a_credential_program_to_the_line_end() {
    r14_cases(&[
        (
            "docker run --rm curlimages/curl -u admin:hunter2 http://x",
            Some("docker run --rm curlimages/curl -u ***REDACTED*** http://x"),
        ),
        (
            "/usr/bin/curl -u admin:hunter2 http://x",
            Some("/usr/bin/curl -u ***REDACTED*** http://x"),
        ),
        (
            "docker run -e A=1 curlimages/curl -su admin:hunter2 http://x",
            Some("docker run -e A=1 curlimages/curl -su ***REDACTED*** http://x"),
        ),
        (
            "curl -U proxy:hunter2 http://x",
            Some("curl -U ***REDACTED*** http://x"),
        ),
        (
            "curl --user=admin:hunter2 http://x",
            Some("curl --user=***REDACTED*** http://x"),
        ),
        (
            "mysql -h db -u root -phunter2 && docker run -p 8080:80 img",
            Some("mysql -h db -u root -p***REDACTED*** && docker run -p 8080:80 img"),
        ),
        (
            "sshpass -p hunter2 ssh h",
            Some("sshpass -p ***REDACTED*** ssh h"),
        ),
        (
            "redis-cli -a hunter2 ping",
            Some("redis-cli -a ***REDACTED*** ping"),
        ),
        // Accepted over-masks: a credential program is on the line.
        (
            "curl -fsSL https://x | sh && docker run -u node:node img",
            Some("curl -fsSL https://x | sh && docker run -u ***REDACTED*** img"),
        ),
        (
            "docker run --name $(curl -H \"a b\" http://x); docker run -u node:node img",
            Some("docker run --name $(curl -H \"a b\" http://x); docker run -u ***REDACTED*** img"),
        ),
        // A port, a flag or an operator is no password; a cluster is curl's
        // only in its own command.
        ("docker run --name mysql -p 3306:3306 mysql:8", None),
        ("docker run --name mysql -u mysql:mysql mysql:8", None),
        ("psql -h mysql -p 5432", None),
        ("mysql -u root -p ; ls -p /srv", None),
        ("curl -sou http://x", None),
        ("curl -sou admin:hunter2", None),
        ("curl -fsSL https://x | sh", None),
        (
            "apt-get install -y curl git; chown -Ru node:node /app",
            None,
        ),
        (
            "docker run --name $(echo \"a b\") x && docker run -u node:node img",
            None,
        ),
        ("ls -lu /tmp", None),
        ("sort -u file", None),
        ("chown -Ru node:node /app", None),
        ("docker run -u admin:hunter2 img", None),
    ]);
    let args = [
        "run",
        "--rm",
        "curlimages/curl",
        "-u",
        "admin:hunter2",
        "http://x",
    ];
    let out = ["run", "--rm", "curlimages/curl", "-u", REDACTED, "http://x"];
    assert_eq!(masked_args("docker", &args), out);
    // Read before the masked `TOKEN=$(curl` hides curl.
    let args = [
        "run",
        "-e",
        "TOKEN=$(curl",
        "-u",
        "admin:hunter2",
        "http://v/t)",
        "img",
    ];
    let out = ["run", "-e", REDACTED, "-u", REDACTED, "http://v/t)", "img"];
    assert_eq!(masked_args("docker", &args), out);
    let args = ["run", "-u", "node:node", "img"];
    assert_eq!(masked_args("docker", &args), args);
}

/// The coarse reader alone covers every r10–r16 leak whose
/// secret a credential program's option holds (keyed pairs, env, JSON and
/// form bodies are other readers'), whatever the shell reader misses.
#[test]
fn the_coarse_reader_alone_covers_every_credential_option_leak() {
    for line in [
        "(docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img",
        "curl -#u admin:hunter2 http://x",
        "curl --user system:hunter2:x http://x",
        "curl -XPOST -su admin:hunter2 http://x",
        "curl -fsSu admin:hunter2 http://x",
        "curl -fsSuadmin:hunter2 http://x",
        "curl -s#u admin:hunter2 http://x",
        "curl -su admin:hunter2 http://x",
        "curl -u é:hunter2€ x",
        "docker --tls run curlimages/curl -u admin:hunter2 http://x",
        "docker compose -p proj run app mysql -p hunter2",
        "docker compose exec -h curl -u admin:hunter2 http://x",
        "docker compose exec app curl -u admin:hunter2 http://x",
        "docker compose run -P curl -u admin:hunter2 http://x",
        "docker compose run -h curl -u admin:hunter2 http://x",
        "docker exec -H curl -u admin:hunter2 http://x",
        "docker exec -e T=\"$(curl -u admin:hunter2 http://x)\" c env",
        "docker exec -h curl -u admin:hunter2 http://x",
        "docker exec -w ` curl -u admin:hunter2 http://x ` c sh",
        "docker exec -w `curl -u admin:hunter2 http://x` c sh",
        "docker exec c curl --user=admin:hunter2 http://x",
        "docker exec c curl -u admin:hunter2 http://x",
        "docker exec c sh -c 'curl -u admin:hunter2 http://x'",
        "docker exec container curl -u admin:hunter2 http://x",
        "docker exec run -h curl -u admin:hunter2 http://x",
        "docker run --entrypoint -h curlimages/curl -u admin:hunter2 http://x",
        "docker run --env-file <(curl -H 'X: (a)' -u admin:hunter2 http://vault/env) img",
        "docker run --env-file <(curl -u admin:hunter2 http://vault/env) img",
        "docker run --label -v curlimages/curl -u admin:hunter2 http://x",
        "docker run --name $(\"curl\" -su admin:hunter2 http://x) img",
        "docker run --name $(curl -H \"User-Agent: ci (kronn)\" -u admin:hunter2 http://x) img",
        "docker run --name $(curl -s -u admin:hunter2 http://x) img",
        "docker run --name $(curl http://x/$((1+1)) -u admin:hunter2) img",
        "docker run --rm -P curlimages/curl -u admin:hunter2 http://x",
        "docker run --rm curlimages/curl -u admin:hunter2 http://x",
        "docker run -d --name \"app\"&curl -u admin:hunter2 http://x",
        "docker run -d --name app&curl -u admin:hunter2 http://x",
        "docker run -e \"A=1\"&&curl -u admin:hunter2 http://x",
        "docker run -e 'A=1'|curl -u admin:hunter2 http://x",
        "docker run -e -h curlimages/curl -u admin:hunter2 http://x",
        "docker run -e -l curlimages/curl -u admin:hunter2 http://x",
        "docker run -e A=\"1\";curl -u admin:hunter2 http://x",
        "docker run -e A=1&&\"curl\" -u admin:hunter2 http://x",
        "docker run -e A=1&&curl -u admin:hunter2 http://x",
        "docker run -e A=1;curl -u admin:hunter2 http://x",
        "docker run -e A=1|curl -u admin:hunter2 http://x",
        "docker run -e FOO=bar img curl -u admin:hunter2 http://x",
        "docker run -e N=$(mysql -e \"select count(*) from t\" -phunter2 db) img",
        "docker run -e TOKEN=$(curl -su admin:hunter2 http://vault/t) img",
        "docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img",
        "docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img # (todo",
        "docker run -m 512m img curl -u admin:hunter2 http://x",
        "docker run -v /h:/c img curl -u admin:hunter2 http://x",
        "docker start -h curl -u admin:hunter2",
        "docker-compose run app curl -u admin:hunter2 http://x",
        "echo \"(\"; docker run -e TOKEN=$(curl -u admin:hunter2 http://vault/t) img",
        "kubectl -h curl --user admin:hunter2:x",
        "kubectl exec pod -- curl -u admin:hunter2 http://svc",
        "mysql --init-command='{\"password\":\"x1y2z3\"}' -phunter2",
        "mysql -h docker -phunter2",
        "mysql -pé€hunter2",
        "podman exec -h curl -u admin:hunter2 http://x",
        "podman exec -l curl -u admin:hunter2 http://x",
        "podman run -P curlimages/curl -u admin:hunter2 http://x",
        "sshpass -f '{\"token\":\"x1y2z3\"}' -p hunter2 ssh h",
        "sudo -S mysql -phunter2",
        "sudo -S mysql -u root -phunter2",
        "time -v mysql -phunter2",
        "watch -n 5 mysql -phunter2",
        // r16
        "docker run --name $(curl -H \"Accept: text/html; q=0.9\" -u admin:hunter2 http://x) img",
        "docker run --name $(curl -H \"X: a | b\" -u admin:hunter2 http://x) img",
        "docker run -e N=$(mysql -e \"select 1; select 2\" -phunter2 db) img",
        "docker run --name ($(curl -A kronn) -u admin:hunter2 http://x) img",
        "docker run --name \"($(curl -A kronn) -u admin:hunter2 http://x)\" img",
        "docker run --name $((curl -u admin:hunter2 http://x)) img",
        "echo $((curl -u admin:hunter2 http://x))",
        "docker run -e \"A=1\"&&$(curl -u admin:hunter2 http://x) img",
        "docker run -e A=1;$(curl -u admin:hunter2 http://x) img",
        "docker run --name $(echo a)&&curl -u admin:hunter2 http://x",
        "docker run --name $(curl ${x%)} -u admin:hunter2 http://x) img",
        "docker run --name $(curl ${x//)/} -u admin:hunter2 http://x) img",
        "docker run --name $(curl http://x/a\\) -u admin:hunter2) img",
        "docker exec -w `curl http://x/\\` -u admin:hunter2` c sh",
        "docker run -e N=$(mysql -e x${y%)} -phunter2 db) img",
        "Authorization:\tBearer abc123def456 curl -u admin:hunter2 http://x",
        "curl -u admin:hunter2-AKIAABCDEFGHIJKLMNOP http://x",
        "curl -u admin:AKIAABCDEFGHIJKLMNOP-hunter2 http://x",
        "curl -u AKIAIOSFODNN7EXAMPLE:hunter2 http://x",
        "/usr/bin/curl -u admin:hunter2 http://x",
        "curl -U proxy:hunter2 http://x",
        "curl --user=admin:hunter2 http://x",
        "sshpass -p hunter2 ssh h",
        "redis-cli -a hunter2 ping",
    ] {
        let marked = mark_references(line);
        let mut values = credential_values(&marked, &Programs::default(), false);
        values.sort_by_key(|value| value.start);
        let (mut out, mut copied) = (String::new(), 0);
        for value in values {
            if value.start >= copied {
                out.push_str(&marked[copied..value.start]);
                out.push_str(REDACTED);
            }
            copied = copied.max(value.end);
        }
        out.push_str(&marked[copied..]);
        assert!(!out.contains("hunter2"), "{line} -> {out}");
    }
}

// ── Round 17 ───────────────────────────────────────────

/// `line` with the coarse reader's values alone masked.
fn coarse_only(line: &str) -> String {
    let marked = mark_references(line);
    let mut values = credential_values(&marked, &Programs::default(), false);
    values.sort_by_key(|value| value.start);
    let (mut out, mut copied) = (String::new(), 0);
    for value in values {
        if value.start >= copied {
            out.push_str(&marked[copied..value.start]);
            out.push_str(REDACTED);
        }
        copied = copied.max(value.end);
    }
    out.push_str(&marked[copied..]);
    out
}

/// Round 17 D-R16-1 — a `;`, `|` or `&` inside quotes is text: it ends no
/// command for either reader, so a later curl cluster is still curl's.
#[test]
fn a_quoted_operator_ends_no_command() {
    let mut cases = Vec::new();
    for quoted in [
        "\"Accept: text/html; q=0.9\"",
        "\"X: a | b\"",
        "\"X: a & b\"",
    ] {
        for cluster in ["-su", "-fsSu", "-#u"] {
            let line = format!("curl -H {quoted} {cluster} admin:hunter2 http://x");
            let out = format!("curl -H {quoted} {cluster} ***REDACTED*** http://x");
            assert!(!coarse_only(&line).contains("hunter2"), "{line}");
            cases.push((line, out));
            cases.push((
                format!(
                    "docker run --name $(curl -H {quoted} {cluster} admin:hunter2 http://x) img"
                ),
                format!(
                    "docker run --name $(curl -H {quoted} {cluster} ***REDACTED*** http://x) img"
                ),
            ));
        }
    }
    for (line, out) in &cases {
        r11_line(line, out);
    }
    r14_cases(&[
        // An escaped `;` is curl's argument: `-lu a:b` is curl's user.
        (
            "curl -s http://x \\; ls -lu a:b",
            Some("curl -s http://x \\; ls -lu ***REDACTED***"),
        ),
        ("curl -s http://x; ls -lu a:b", None),
        ("curl -s http://x | ls -lu a:b", None),
        ("curl -H \"a; b\" http://x; ls -lu a:b", None),
        ("echo \"it's\"; curl -s http://x; ls -lu a:b", None),
        ("curl -s 'http://x'; ls -lu a:b", None),
        ("curl -s http://x; chown -Ru node:node /app", None),
        // The shell reader: the quoted `;` keeps the container's command.
        ("docker run -e \"A=a; \" -u admin:hunter2 img", None),
    ]);
}

/// Round 17 D-R16-2 — curl's `-U` glued to its value, whatever `=` the
/// value holds, after a quoted operator too.
#[test]
fn curl_reads_a_glued_proxy_user() {
    r14_cases(&[
        (
            "curl -Uproxy:hunter2 http://x",
            Some("curl -U***REDACTED*** http://x"),
        ),
        (
            "curl -Uproxy:a=b http://x",
            Some("curl -U***REDACTED*** http://x"),
        ),
        (
            "curl -H \"Accept: text/html; q=0.9\" -Uproxy:hunter2 http://x",
            Some("curl -H \"Accept: text/html; q=0.9\" -U***REDACTED*** http://x"),
        ),
        (
            "curl -H \"Accept: text/html; q=0.9\" -suadmin:a=b http://x",
            Some("curl -H \"Accept: text/html; q=0.9\" -su***REDACTED*** http://x"),
        ),
        (
            "curl -H \"Accept: text/html; q=0.9\" -uadmin:hunter2 http://x",
            Some("curl -H \"Accept: text/html; q=0.9\" -u***REDACTED*** http://x"),
        ),
        (
            "curl -H \"Accept: text/html; q=0.9\" --user=admin:a=b http://x",
            Some("curl -H \"Accept: text/html; q=0.9\" --user=***REDACTED*** http://x"),
        ),
    ]);
    let args = ["-Uproxy:hunter2", "http://x"];
    assert_eq!(masked_args("curl", &args), [REDACTED, "http://x"]);
}

/// Round 17 D-R16-3 — the remainder of a reader value a pattern masked in
/// part is masked whole, quotes and escapes included; only a change that
/// ended on a quote keeps what follows its first blank (`Basic abc\" end"}`).
#[test]
fn a_remainder_after_a_quote_or_an_escape_is_masked() {
    for (line, audit, agent) in [
        (
            "curl -u AKIAIOSFODNN7EXAMPLE:\"hunter2\" http://x",
            "curl -u ***REDACTED******REDACTED***:\"***REDACTED***\" http://x",
            "curl -u ***REDACTED***\" http://x",
        ),
        (
            "curl -u AKIAIOSFODNN7EXAMPLE:\\hunter2 http://x",
            "curl -u ***REDACTED******REDACTED***:***REDACTED*** http://x",
            "curl -u ***REDACTED*** http://x",
        ),
        (
            "curl -u AKIAIOSFODNN7EXAMPLE:hun\\'ter2 http://x",
            "curl -u ***REDACTED******REDACTED***:***REDACTED*** http://x",
            "curl -u ***REDACTED*** http://x",
        ),
        (
            "curl -u \"AKIAIOSFODNN7EXAMPLE\":hunter2 http://x",
            "curl -u \"***REDACTED******REDACTED***\":***REDACTED*** http://x",
            "curl -u \"***REDACTED*** http://x",
        ),
    ] {
        assert_eq!(masked_line(line), REDACTED, "{line}");
        assert_eq!(masked_prompt(line), REDACTED, "{line}");
        assert_eq!(audited(line), audit, "{line}");
        assert_eq!(stored(line), agent, "{line}");
    }
    let line = "curl -H \"Authorization: Bearer abc123def456\" http://x";
    r11_line(
        line,
        "curl -H \"Authorization: Bearer ***REDACTED***\" http://x",
    );
}

/// A word or option value a pattern masked
/// in part is masked to its end, whatever quote or escape it holds.
#[test]
fn a_partly_masked_word_value_is_masked_to_its_end() {
    r14_cases(&[
        (
            "curl -u AKIAABCDEFGHIJKLMNOP:'hunter2' http://x",
            Some("curl -u ***REDACTED******REDACTED***:'***REDACTED***' http://x"),
        ),
        (
            "curl -u 'AKIAABCDEFGHIJKLMNOP':'hunter2' http://x",
            Some("curl -u '***REDACTED******REDACTED***':'***REDACTED***' http://x"),
        ),
        (
            "curl -u sk_live_ABCDEFGHIJKLMNOPQRST:'hunter2' http://x",
            Some("curl -u ***REDACTED******REDACTED***:'***REDACTED***' http://x"),
        ),
        (
            "curl -u AKIAABCDEFGHIJKLMNOP:hun\"ter2\" http://x",
            Some("curl -u ***REDACTED******REDACTED***:***REDACTED***\" http://x"),
        ),
        (
            "curl -u AKIAABCDEFGHIJKLMNOP:hun\\ter2 http://x",
            Some("curl -u ***REDACTED******REDACTED***:***REDACTED*** http://x"),
        ),
        (
            "mysql -p\"AKIAABCDEFGHIJKLMNOP\"tail2 db",
            Some("mysql -p\"***REDACTED******REDACTED***\"***REDACTED*** db"),
        ),
        // The change ends on a quote, yet the word goes on past a blank.
        (
            "mysql -p\"AKIAABCDEFGHIJKLMNOP\"'hun ter2' db",
            Some("mysql -p\"***REDACTED******REDACTED***\"'***REDACTED***' db"),
        ),
        (
            "sshpass -p AKIAABCDEFGHIJKLMNOP\\$tail2 ssh h",
            Some("sshpass -p ***REDACTED******REDACTED******REDACTED*** ssh h"),
        ),
        (
            "{\"cmd\":\"curl -u AKIAABCDEFGHIJKLMNOP:'hunter2' http://x\"}",
            Some("{\"cmd\":\"curl -u ***REDACTED******REDACTED***:'***REDACTED***' http://x\"}"),
        ),
        // A header value read past the key: masked to its end (fail closed).
        (
            "Authorization: Basic YWRtaW46aHVudGVyMg== curl -u AKIAABCDEFGHIJKLMNOP:'x9' http://x",
            Some(
                "Authorization: Basic ***REDACTED*** ***REDACTED******REDACTED***:'***REDACTED***",
            ),
        ),
    ]);
}

/// A line a trailing `\` or an open quote
/// continues is read with the next by the coarse reader.
#[test]
fn a_continued_line_keeps_its_program() {
    r14_cases(&[
        (
            "mysql -h db \\\n  -u root \\\n  -phunter2 db",
            Some("mysql -h db \\\n  -u root \\\n  -p***REDACTED*** db"),
        ),
        (
            "sshpass \\\n -p hunter2 ssh h",
            Some("sshpass \\\n -p ***REDACTED*** ssh h"),
        ),
        (
            "redis-cli \\\n -a hunter2 ping",
            Some("redis-cli \\\n -a ***REDACTED*** ping"),
        ),
        (
            "docker login \\\n -p hunter2 registry.x",
            Some("docker login \\\n -p ***REDACTED*** registry.x"),
        ),
        (
            "mysql -e \"a\nb\" -phunter2 db",
            Some("mysql -e \"a\nb\" -p***REDACTED*** db"),
        ),
    ]);
    // A line break outside quotes ends the command: the audit and agent
    // output join nothing (the export reads a field whole).
    for line in ["mysql -h db\nls -p srv", "mysql -h db \\\n  x\nls -p srv"] {
        assert_eq!(audited(line), line);
        assert_eq!(stored(line), line);
    }
}

/// A quoted value is read whole, up to its
/// closing quote, blanks included.
#[test]
fn a_quoted_value_is_read_whole() {
    r14_cases(&[
        ("mysql -p'hun ter2' db", Some("mysql -p'***REDACTED***' db")),
        (
            "mysql -p\"hun ter2\" db",
            Some("mysql -p\"***REDACTED***\" db"),
        ),
        (
            "sshpass -p 'hun ter2' ssh h",
            Some("sshpass -p '***REDACTED***' ssh h"),
        ),
        (
            "redis-cli -a 'hun ter2' ping",
            Some("redis-cli -a '***REDACTED***' ping"),
        ),
        (
            "curl -u \"admin:hun ter2\" http://x",
            Some("curl -u \"***REDACTED***\" http://x"),
        ),
        (
            "curl --user 'a:b c1' http://x",
            Some("curl --user '***REDACTED***' http://x"),
        ),
        // A reference stays: it is resolved at run time.
        ("mysql -p \"$MYSQL_PWD\" db", None),
        ("curl -u \"$USER:$PASS\" http://x", None),
    ]);
    // An enclosing string is not the value's: the blank ends it.
    let line = "sh -c \"curl -u admin:hunter2 http://x\"";
    let out = "sh -c \"curl -u ***REDACTED*** http://x\"";
    r11_line(line, out);
}

/// Curl's certificate password, after the
/// first `:` of `-E`, `--cert` or `--proxy-cert` (r18).
#[test]
fn curl_reads_a_certificate_password() {
    r14_cases(&[
        (
            "curl -E client.pem:hunter2 https://x",
            Some("curl -E client.pem:***REDACTED*** https://x"),
        ),
        (
            "curl --cert client.pem:hunter2 https://x",
            Some("curl --cert client.pem:***REDACTED*** https://x"),
        ),
        (
            "curl --proxy-cert c.pem:hunter2 https://x",
            Some("curl --proxy-cert c.pem:***REDACTED*** https://x"),
        ),
        ("curl -E client.pem https://x", None),
        ("curl --cert C:\\certs\\c.pem https://x", None),
        (
            "curl --cert 'pkcs11:object=client;type=cert' https://x",
            None,
        ),
        ("curl -s http://x; grep -E a:b f", None),
    ]);
}

/// An assignment that opens a substitution.
#[test]
fn an_assignment_opening_a_substitution_is_read() {
    let line = "docker run -e N=$(DBPWD=hunter2 mysql -e \"a; b\") img";
    assert_eq!(masked_line(line), REDACTED);
    assert_eq!(masked_prompt(line), REDACTED);
    let audit = "docker run -e N=$(DBPWD=***REDACTED*** mysql -e \"***REDACTED***\") img";
    assert_eq!(audited(line), audit);
    let agent = "docker run -e N=$(DBPWD=***REDACTED*** mysql -e \"a; b\") img";
    assert_eq!(stored(line), agent);
}

/// `login` arms the coarse reader's `-p` only after a registry
/// client in its own command, not after `run`.
#[test]
fn login_is_a_registry_s_only_after_its_client() {
    r14_cases(&[
        (
            "docker login -u bot -p hunter2 registry.x",
            Some("docker login -u bot -p ***REDACTED*** registry.x"),
        ),
        ("git commit -m \"fix login\"; mkdir -p dist", None),
        ("npm run login && mkdir -p dist", None),
        ("echo login; ssh -p 2222 h", None),
    ]);
}

// ── Round 18 ───────────────────────────────────────────

/// The audit and the stored agent output keep `text` as written.
fn r18_kept(text: &str) {
    assert_eq!(audited(text), text, "{text}");
    assert_eq!(stored(text), text, "{text}");
}

/// A prose apostrophe or an
/// unclosed quote outside a credential program joins no line: the lines after
/// it are read alone, and its quote never flips theirs.
#[test]
fn a_prose_quote_joins_no_line() {
    for text in [
        "Here's:\ncurl -s http://x\nls -lu a:b",
        "Here's:\ncurl -s http://x\nchown -Ru node:node /app",
        "Here's the command:\ncurl -u $U:$P http://x\nmkdir -p dist\nssh -p 2222 h\nls -a",
        "echo 'unclosed\ncurl -fsSL http://x\ndocker run -u node:node img",
        "echo \"unclosed\nmysql -h db\nmkdir -p build2\nssh -p 2222 h",
    ] {
        r18_kept(text);
    }
    r14_cases(&[
        (
            "Here's:\nmysql -h db \\\n -p 'x\ny' -phunter2",
            Some("Here's:\nmysql -h db \\\n -p 'x\ny' -p***REDACTED***"),
        ),
        (
            "Here's the test:\ncurl -H 'Accept: text/html; q=0.9' -su admin:hunter2 http://x",
            Some(
                "Here's the test:\ncurl -H 'Accept: text/html; q=0.9' -su ***REDACTED*** http://x",
            ),
        ),
        (
            "Here's it:\nmysql -e 'select 1' \\\n -phunter2 db",
            Some("Here's it:\nmysql -e 'select 1' \\\n -p***REDACTED*** db"),
        ),
        (
            "echo it's\nmysql -u root -phunter2 db",
            Some("echo it's\nmysql -u root -p***REDACTED*** db"),
        ),
    ]);
}

/// The lines a quote a credential program opens holds are
/// read with it (r20: one that never closes masks what it holds, fail
/// closed; truncated output).
#[test]
fn an_unclosed_quote_masks_the_lines_it_holds() {
    r14_cases(&[
        (
            "curl -H 'X: a\nls -lu a:b\nchown -Ru node:node /app",
            Some("curl -H 'X: a\nls -lu ***REDACTED***\nchown -Ru ***REDACTED*** /app"),
        ),
        (
            "curl -H 'X: a\ncurl -su admin:hunter2 http://x",
            Some("curl -H 'X: a\ncurl -su ***REDACTED*** http://x"),
        ),
        (
            "curl -H 'X: a\n-su admin:hunter2' http://x",
            Some("curl -H 'X: a\n-su ***REDACTED***' http://x"),
        ),
        (
            "curl -H 'X: a\nb' -su admin:hunter2 http://x\nls -lu a:b",
            Some("curl -H 'X: a\nb' -su ***REDACTED*** http://x\nls -lu a:b"),
        ),
    ]);
}

/// `\r\n` is one line break: a `\` before it
/// continues the line.
#[test]
fn a_crlf_continuation_is_one_line_break() {
    r14_cases(&[
        (
            "mysql -p \\\r\n hunter2",
            Some("mysql -p \\\r\n ***REDACTED***"),
        ),
        (
            "curl -s \\\r\n -su admin:hunter2 http://x",
            Some("curl -s \\\r\n -su ***REDACTED*** http://x"),
        ),
        (
            "curl \\\r\n -u admin:hunter2 http://x",
            Some("curl \\\r\n -u ***REDACTED*** http://x"),
        ),
        (
            "It's:\r\ncurl -u admin:hunter2 http://x",
            Some("It's:\r\ncurl -u ***REDACTED*** http://x"),
        ),
    ]);
    r18_kept("It's:\r\ncurl -s http://x\r\nls -lu a:b");
}

/// Curl's `-E` glued to its
/// value or ending a cluster of short flags.
#[test]
fn curl_reads_a_glued_or_clustered_certificate() {
    r14_cases(&[
        (
            "curl -Eclient.pem:hunter2 https://x",
            Some("curl -Eclient.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -Eclient.pem:a=b1 https://x",
            Some("curl -Eclient.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -sE c.pem:hunter2 https://x",
            Some("curl -sE c.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -kE c.pem:hunter2 https://x",
            Some("curl -kE c.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -sEc.pem:hunter2 https://x",
            Some("curl -sEc.pem:***REDACTED*** https://x"),
        ),
        (
            "curl --cert=client.pem:a=b1 https://x",
            Some("curl --cert=client.pem:***REDACTED*** https://x"),
        ),
        ("curl -Eclient.pem https://x", None),
        // `-o` takes `E`; `-E` takes `u`.
        ("curl -oE c.pem:hunter2 https://x", None),
        ("curl -Eu admin:x https://x", None),
        ("curl -s http://x; grep -Ea:b f", None),
        ("ls -sE a:b", None),
    ]);
    for (args, out) in [
        (
            ["-Eclient.pem:hunter2", "https://x"].as_slice(),
            vec![REDACTED, "https://x"],
        ),
        (
            &["-E", "client.pem:hunter2", "https://x"],
            vec!["-E", REDACTED, "https://x"],
        ),
        (
            &["--cert", "client.pem:hunter2", "https://x"],
            vec!["--cert", REDACTED, "https://x"],
        ),
        (
            &["-kE", "c.pem:hunter2", "https://x"],
            vec!["-kE", REDACTED, "https://x"],
        ),
        (
            &["-E", "client.pem", "https://x"],
            vec!["-E", "client.pem", "https://x"],
        ),
    ] {
        assert_eq!(masked_args("curl", args), out, "{args:?}");
    }
}

/// A certificate password is masked by
/// position, whatever its shape: all after curl's first `:`, past a drive
/// letter, and a PKCS#11 URI's `pin-value`.
#[test]
fn a_certificate_password_is_masked_whatever_its_shape() {
    r14_cases(&[
        (
            "curl -E client.pem:!!!! https://x",
            Some("curl -E client.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -E client.pem:é€ https://x",
            Some("curl -E client.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -E c.pem:pa:ss9 https://x",
            Some("curl -E c.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -E 'a:b:c' https://x",
            Some("curl -E 'a:***REDACTED***' https://x"),
        ),
        (
            "curl --cert C:\\x\\y.pem:pa:ss9 https://x",
            Some("curl --cert C:\\x\\y.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -E c.pem:/pw9 https://x",
            Some("curl -E c.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -E c.pem:\\pw9 https://x",
            Some("curl -E c.pem:***REDACTED*** https://x"),
        ),
        (
            "curl -E 'pkcs11:object=c;pin-value=hunter2' https://x",
            Some("curl -E 'pkcs11:object=c;pin-value=***REDACTED***' https://x"),
        ),
        ("curl -E client.pem:$PASS https://x", None),
        ("curl --cert C:\\x\\y.pem https://x", None),
        ("curl -E c:/x.pem https://x", None),
        ("curl -E c.pem: https://x", None),
        ("curl -E 'pkcs11:object=c;type=cert' https://x", None),
    ]);
    assert_eq!(
        masked_args("curl", &["-E", "client.pem:!!!!", "https://x"]),
        ["-E", REDACTED, "https://x"]
    );
}

/// Inside quotes, `\"` opens the inner shell's
/// quote: the value is read up to its escaped close, blanks included.
#[test]
fn an_escaped_quote_opens_the_inner_shells_value() {
    r14_cases(&[
        (
            "sh -c \"mysql -p\\\"hun ter2\\\" db\"",
            Some("sh -c \"mysql -p\\\"***REDACTED***\\\" db\""),
        ),
        (
            "sh -c \"curl -u \\\"admin:hun ter2\\\" http://x\"",
            Some("sh -c \"curl -u \\\"***REDACTED***\\\" http://x\""),
        ),
        (
            "sh -c \"curl -u \\\"admin:hunter2\\\" http://x\"",
            Some("sh -c \"curl -u \\\"***REDACTED***\\\" http://x\""),
        ),
        // The byte two before a value may sit inside a character.
        (
            "curl -su 管理:秘密 http://x",
            Some("curl -su ***REDACTED*** http://x"),
        ),
    ]);
}

// ── Round 19 ───────────────────────────────────────────

/// Text that ends inside a quote a credential program
/// opened (truncated output) still masks the values after it: a line going
/// on with an option, and a quoted value to the end.
#[test]
fn an_unclosed_quote_hides_no_credential_after_it() {
    r14_cases(&[
        (
            "curl -H 'X: a\n-su admin:hunter2 http://x",
            Some("curl -H 'X: a\n-su ***REDACTED*** http://x"),
        ),
        (
            "mysql -e 'select 1\n -phunter2 db",
            Some("mysql -e 'select 1\n -p***REDACTED*** db"),
        ),
        (
            "sshpass -p 'hun\nter2 ssh h",
            Some("sshpass -p '***REDACTED***"),
        ),
        ("mysql -p'hun\nter2 db", Some("mysql -p'***REDACTED***")),
        (
            "curl -u 'admin:hun\nter2 http://x",
            Some("curl -u '***REDACTED***"),
        ),
        // r20: inside a quote that never closes, every line is the command's.
        (
            "curl -H 'X: a\nls -lu a:b\n-su admin:hunter2 http://x",
            Some("curl -H 'X: a\nls -lu ***REDACTED***\n-su ***REDACTED*** http://x"),
        ),
    ]);
}

/// Inside quotes, a value follows an escaped quote it
/// holds to the end of its word, blanks between the escaped quotes included.
#[test]
fn an_escaped_quote_is_followed_to_the_end_of_the_word() {
    r14_cases(&[
        (
            "sh -c \"curl -u admin:\\\"hun ter2\\\" x\"",
            Some("sh -c \"curl -u ***REDACTED***\\\" x\""),
        ),
        (
            "sh -c \"curl -u a\\\"dmin:hun ter2\\\" x\"",
            Some("sh -c \"curl -u ***REDACTED***\\\" x\""),
        ),
        (
            "sh -c \"mysql -p\\\"hun ter2\\\"tail9 db\"",
            Some("sh -c \"mysql -p\\\"***REDACTED*** db\""),
        ),
        (
            "sh -c \"mysql -phun\\\"ter 2\\\" db\"",
            Some("sh -c \"mysql -p***REDACTED***\\\" db\""),
        ),
        (
            "sh -c \"sshpass -p x\\\"hun ter2\\\" ssh h\"",
            Some("sh -c \"sshpass -p ***REDACTED***\\\" ssh h\""),
        ),
    ]);
}

/// A value with no ASCII letter or digit is read like
/// any other (`管理:秘密`, `é:€`): the option's value, not the next word.
#[test]
fn a_value_in_any_script_is_read() {
    r14_cases(&[
        (
            "curl -E 管理:秘密 https://x",
            Some("curl -E 管理:***REDACTED*** https://x"),
        ),
        (
            "curl -E 証明書:秘密 --data x",
            Some("curl -E 証明書:***REDACTED*** --data x"),
        ),
        (
            "curl -U 管理:秘密 http://x",
            Some("curl -U ***REDACTED*** http://x"),
        ),
        (
            "curl -E é:€ https://x",
            Some("curl -E é:***REDACTED*** https://x"),
        ),
    ]);
    // By design, letters alone in free text are kept, like `-phunter`.
    for text in ["sshpass -p 秘密 ssh h", "mysql -p'秘 密' db"] {
        assert_eq!(masked_line(text), REDACTED, "{text}");
        assert_eq!(masked_prompt(text), text, "{text}");
        r18_kept(text);
    }
    for (program, args, out) in [
        (
            "curl",
            ["-E", "管理:秘密", "https://x"].as_slice(),
            vec!["-E", REDACTED, "https://x"],
        ),
        (
            "curl",
            &["-U", "管理:秘密", "http://x"],
            vec!["-U", REDACTED, "http://x"],
        ),
        (
            "curl",
            &["-E", "é:€", "https://x"],
            vec!["-E", REDACTED, "https://x"],
        ),
        (
            "sshpass",
            &["-p", "秘密", "ssh", "h"],
            vec!["-p", REDACTED, "ssh", "h"],
        ),
        (
            "redis-cli",
            &["-a", "秘密", "ping"],
            vec!["-a", REDACTED, "ping"],
        ),
        // Argon D-R18-3 (1): a clustered, glued `-E`.
        (
            "curl",
            &["-sEc.pem:hunter2", "https://x"],
            vec![REDACTED, "https://x"],
        ),
    ] {
        assert_eq!(masked_args(program, args), out, "{args:?}");
    }
}

/// Round 19 (R18-4), r20 — prose whose apostrophe a named program carries
/// joins its lines: their values are masked (fail closed, owner decision r20:
/// keeping them kept `curl -H 'X: a⏎b -su a:b' x` in clear).
#[test]
fn prose_naming_a_program_fails_closed() {
    for (text, out) in [
        (
            "Here's the curl call:\ncurl -fsSL http://x\ndocker run -u node:node img\nmkdir -p build2\nThat's all.",
            "Here's the curl call:\ncurl -fsSL http://x\ndocker run -u ***REDACTED*** img\nmkdir -p build2\nThat's all.",
        ),
        (
            "It's mysql time:\nmysql -h db\nmkdir -p build2\nssh -p 2222 h\nthat's it",
            "It's mysql time:\nmysql -h db\nmkdir -p ***REDACTED***\nssh -p 2222 h\nthat's it",
        ),
        (
            "I'll run curl now.\n$ curl -s http://x\n$ docker run -u node:node img\nDone, it's up.",
            "I'll run curl now.\n$ curl -s http://x\n$ docker run -u ***REDACTED*** img\nDone, it's up.",
        ),
        (
            "Here's the curl call:\r\ncurl -fsSL http://x\r\ndocker run -u node:node img\r\nThat's all.",
            "Here's the curl call:\r\ncurl -fsSL http://x\r\ndocker run -u ***REDACTED*** img\r\nThat's all.",
        ),
        (
            "curl -H 'X: a\nls -lu a:b\nchown -Ru node:node /app\necho \"don't\"",
            "curl -H 'X: a\nls -lu ***REDACTED***\nchown -Ru ***REDACTED*** /app\necho \"don't\"",
        ),
        (
            "Use curl or it's slow:\nthat's docker run -u bob:x9 img",
            "Use curl or it's slow:\nthat's docker run -u ***REDACTED*** img",
        ),
        (
            "It's done; curl it:\nthat's docker run -u bob:x9 img",
            "It's done; curl it:\nthat's docker run -u ***REDACTED*** img",
        ),
    ] {
        assert_eq!(audited(text), out, "{text}");
        assert_eq!(stored(text), out, "{text}");
    }
    r14_cases(&[(
        "Here's the curl call:\ncurl -u admin:hunter2 http://x\ndocker run -u node:node img\nThat's all.",
        Some("Here's the curl call:\ncurl -u ***REDACTED*** http://x\ndocker run -u ***REDACTED*** img\nThat's all."),
    )]);
}

// ── Round 20 ───────────────────────────────────────────

/// A credential program anywhere before a line
/// break, or inside the quote it carries (`sh -c "…"`, `ssh h '…'`, `eval`),
/// carries its quote over the break, on every surface and in an argv.
#[test]
fn a_program_anywhere_carries_its_quote() {
    r14_cases(&[
        (
            "docker exec c curl -d '{\n}' -E c.pem:hunter2 https://x",
            Some("docker exec c curl -d '{\n}' -E c.pem:***REDACTED*** https://x"),
        ),
        (
            "docker exec c curl -d '{\n}' -E c.pem:hunter2 https://x\nmore text",
            Some("docker exec c curl -d '{\n}' -E c.pem:***REDACTED*** https://x\nmore text"),
        ),
        (
            "sh -c \"docker exec c curl -d '{\n}' -E c.pem:hunter2 https://x\"",
            Some("sh -c \"docker exec c curl -d '{\n}' -E c.pem:***REDACTED*** https://x\""),
        ),
        (
            "sh -c \"mysql -e 'a\nb' -phunter2\"",
            Some("sh -c \"mysql -e 'a\nb' -p***REDACTED***\""),
        ),
        (
            "ssh h 'curl -d \"{\n}\" -su admin:hunter2 http://x'",
            Some("ssh h 'curl -d \"{\n}\" -su ***REDACTED*** http://x'"),
        ),
        (
            "eval \"mysql -e 'a\nb' -phunter2\"",
            Some("eval \"mysql -e 'a\nb' -p***REDACTED***\""),
        ),
        (
            "docker compose exec db mysql -e 'a\nb' -phunter2",
            Some("docker compose exec db mysql -e 'a\nb' -p***REDACTED***"),
        ),
        (
            "then mysql -e 'a\nb' -phunter2",
            Some("then mysql -e 'a\nb' -p***REDACTED***"),
        ),
        (
            "true&&mysql -e 'select 1\nselect 2' -phunter2 db",
            Some("true&&mysql -e 'select 1\nselect 2' -p***REDACTED*** db"),
        ),
    ]);
    for args in [
        [
            "-c",
            "docker exec c curl -d '{\n}' -E c.pem:hunter2 https://x",
        ],
        ["-c", "N=$(curl -d '{\n}' -su admin:hunter2 http://x)"],
    ] {
        assert_eq!(masked_args("sh", &args), ["-c", REDACTED], "{args:?}");
    }
}

/// A line held by a quote a program carried
/// keeps its values, whatever word comes first on it and wherever the quote
/// closes.
#[test]
fn a_carried_quote_keeps_the_values_it_holds() {
    r14_cases(&[
        (
            "curl -H 'X: a\nb -su admin:hunter2 http://x",
            Some("curl -H 'X: a\nb -su ***REDACTED*** http://x"),
        ),
        (
            "curl -H \"X: a\nb -su admin:hunter2 http://x",
            Some("curl -H \"X: a\nb -su ***REDACTED*** http://x"),
        ),
        (
            "curl -H 'X: a\nb -su admin:hunter2' http://x",
            Some("curl -H 'X: a\nb -su ***REDACTED***' http://x"),
        ),
        (
            "curl -H \"X: a\nb -su admin:hunter2\" http://x",
            Some("curl -H \"X: a\nb -su ***REDACTED***\" http://x"),
        ),
        (
            "mysql -e 'select 1\ndb -phunter2",
            Some("mysql -e 'select 1\ndb -p***REDACTED***"),
        ),
        (
            "docker login -u 'admin\nregistry.io -p hunter2",
            Some("docker login -u 'admin\nregistry.io -p ***REDACTED***"),
        ),
    ]);
}

/// In an argv, an argument is one word: a line break or an
/// operator inside it ends no command (`-d "{⏎}"`, `-d "a;b"`).
#[test]
fn an_argument_ends_no_command() {
    for (program, args, out) in [
        (
            "docker",
            [
                "exec",
                "c",
                "curl",
                "-d",
                "{\n}",
                "-E",
                "c.pem:hunter2",
                "https://x",
            ]
            .as_slice(),
            vec![
                "exec",
                "c",
                "curl",
                "-d",
                "{\n}",
                "-E",
                REDACTED,
                "https://x",
            ],
        ),
        (
            "curl",
            &["-d", "{\n}", "-E", "c.pem:hunter2", "https://x"],
            vec!["-d", "{\n}", "-E", REDACTED, "https://x"],
        ),
        (
            "curl",
            &["-d", "a;b", "-E", "c.pem:hunter2", "https://x"],
            vec!["-d", "a;b", "-E", REDACTED, "https://x"],
        ),
        (
            "sh",
            &["-c", "echo x\nls -lu a:b"],
            vec!["-c", "echo x\nls -lu a:b"],
        ),
        (
            "docker",
            &["run", "-u", "node:node", "img"],
            vec!["run", "-u", "node:node", "img"],
        ),
    ] {
        assert_eq!(masked_args(program, args), out, "{args:?}");
    }
}

// ── Round 21 ───────────────────────────────────────────

/// A credential program glued to other text (`!`,
/// `=`, `${…:-…}`, `<`) arms its options and carries its quote, on every
/// surface and in an argv.
#[test]
fn a_glued_program_name_arms_its_options() {
    r14_cases(&[
        (
            "docker run --entrypoint=mysql img -e 'select 1\nselect 2' -phunter2",
            Some("docker run --entrypoint=mysql img -e 'select 1\nselect 2' -p***REDACTED***"),
        ),
        (
            "docker run --entrypoint=mysql img -e 'select 1' -phunter2",
            Some("docker run --entrypoint=mysql img -e 'select 1' -p***REDACTED***"),
        ),
        (
            "!mysql -e 'select 1\nselect 2' -phunter2 db",
            Some("!mysql -e 'select 1\nselect 2' -p***REDACTED*** db"),
        ),
        (
            "if !mysql -e 'a\nb' -phunter2; then x; fi",
            Some("if !mysql -e 'a\nb' -p***REDACTED***; then x; fi"),
        ),
        (
            "sh -c \"${CMD:-mysql} -e 'select 1\nselect 2' -phunter2\"",
            Some("sh -c \"${CMD:-mysql} -e 'select 1\nselect 2' -p***REDACTED***\""),
        ),
        (
            "${CMD:-mysql} -e 'select 1' -phunter2",
            Some("${CMD:-mysql} -e 'select 1' -p***REDACTED***"),
        ),
        (
            "mysql<in -e 'a\nb' -phunter2",
            Some("mysql<in -e 'a\nb' -p***REDACTED***"),
        ),
        (
            "x=mysql -e 'a\nb' -phunter2",
            Some("x=mysql -e 'a\nb' -p***REDACTED***"),
        ),
        // An image tag names no program.
        ("docker run -d mysql:8 && mkdir -p data2", None),
    ]);
    assert_eq!(
        masked_args(
            "docker",
            &[
                "run",
                "--entrypoint=mysql",
                "img",
                "-e",
                "a\nb",
                "-phunter2"
            ]
        ),
        ["run", "--entrypoint=mysql", "img", "-e", "a\nb", REDACTED]
    );
}

/// The words inside an argument never hide a later
/// value (`-d "a;-o" -u a:b`); they may arm one, fail closed (`-d "x -su"
/// a:b`, `sh -c "curl -s x; ls -lu a:b"`).
#[test]
fn an_arguments_words_hide_no_later_value() {
    for (program, args, out) in [
        (
            "curl",
            ["-d", "a;-o", "-u", "admin:hunter2", "https://x"].as_slice(),
            vec!["-d", "a;-o", "-u", REDACTED, "https://x"],
        ),
        (
            "curl",
            &["-d", "a\n-o", "-u", "admin:hunter2", "https://x"],
            vec!["-d", "a\n-o", "-u", REDACTED, "https://x"],
        ),
        (
            "curl",
            &["-H", "X-Test: -o", "-u", "admin:hunter2", "https://x"],
            vec!["-H", "X-Test: -o", "-u", REDACTED, "https://x"],
        ),
        (
            "curl",
            &["-d", "x -su", "admin:hunter2", "https://x"],
            vec!["-d", "x -su", REDACTED, "https://x"],
        ),
        ("sh", &["-c", "curl -s x; ls -lu a:b"], vec!["-c", REDACTED]),
    ] {
        assert_eq!(masked_args(program, args), out, "{args:?}");
    }
}

// ── Round 22 ───────────────────────────────────────────

/// A Windows program name is the program: any case,
/// a `.exe`, `.cmd` or `.bat`, a `\` path, on every surface and in an argv.
#[test]
fn a_windows_program_name_arms_its_options() {
    r14_cases(&[
        (
            "mysql.exe -u root -phunter2 db",
            Some("mysql.exe -u root -p***REDACTED*** db"),
        ),
        ("MYSQL.EXE -phunter2", Some("MYSQL.EXE -p***REDACTED***")),
        (
            "\"C:\\Program Files\\MySQL\\MySQL Server 8.0\\bin\\mysql.exe\" -u root -phunter2",
            Some("\"C:\\Program Files\\MySQL\\MySQL Server 8.0\\bin\\mysql.exe\" -u root -p***REDACTED***"),
        ),
        (
            "& 'C:\\tools\\mysql.exe' -phunter2",
            Some("& 'C:\\tools\\mysql.exe' -p***REDACTED***"),
        ),
        (
            "mysql.exe -e 'a\nb' -phunter2",
            Some("mysql.exe -e 'a\nb' -p***REDACTED***"),
        ),
        (
            "redis-cli.exe -a hunter2 ping",
            Some("redis-cli.exe -a ***REDACTED*** ping"),
        ),
        ("mariadb.exe -phunter2", Some("mariadb.exe -p***REDACTED***")),
        ("mysql.cmd -phunter2", Some("mysql.cmd -p***REDACTED***")),
        ("Mysql -phunter2", Some("Mysql -p***REDACTED***")),
        (
            "curl.exe -su admin:hunter2 http://x",
            Some("curl.exe -su ***REDACTED*** http://x"),
        ),
        (
            "curl.exe -E c.pem:hunter2 https://x",
            Some("curl.exe -E c.pem:***REDACTED*** https://x"),
        ),
        (
            "curl.exe -d '{\n}' -su admin:hunter2 http://x",
            Some("curl.exe -d '{\n}' -su ***REDACTED*** http://x"),
        ),
        (
            "C:\\mysql\\bin\\mysqldump.exe -phunter2",
            Some("C:\\mysql\\bin\\mysqldump.exe -p***REDACTED***"),
        ),
        (
            "\"C:\\tools\\mysql.exe\" -p 12345",
            Some("\"C:\\tools\\mysql.exe\" -p ***REDACTED***"),
        ),
        ("docker run -d mysql:8 && mkdir -p data2", None),
        ("notepad.exe file.txt -p x", None),
        ("notepad.exe -p build2", None),
        ("docker run --name mysql -p 3306:3306 mysql:8", None),
        ("psql.exe -p 5432 -h db", None),
    ]);
    for (program, args, out) in [
        (
            "mysql.exe",
            ["-u", "root", "-phunter2"].as_slice(),
            vec!["-u", "root", REDACTED],
        ),
        (
            "redis-cli.exe",
            &["-a", "hunter2", "ping"],
            vec!["-a", REDACTED, "ping"],
        ),
        (
            "curl.exe",
            &["-su", "admin:hunter2", "http://x"],
            vec!["-su", REDACTED, "http://x"],
        ),
        (
            "curl.exe",
            &["-E", "c.pem:hunter2", "https://x"],
            vec!["-E", REDACTED, "https://x"],
        ),
        ("MYSQL.EXE", &["-p", "hunter2"], vec!["-p", REDACTED]),
        (
            "C:\\tools\\mysql.exe",
            &["-p", "12345"],
            vec!["-p", REDACTED],
        ),
        ("notepad.exe", &["-p", "build2"], vec!["-p", "build2"]),
    ] {
        assert_eq!(masked_args(program, args), out, "{program} {args:?}");
    }
}

/// `secret://NAME` names a stored secret; a value that only starts like one is
/// a value, and so is a name that is itself a secret.
#[test]
fn a_secret_reference_is_kept_and_a_lookalike_is_masked() {
    use crate::core::redact::{redact_agent_output, redact_for_audit_artifact};
    for kept in [
        "secret://DEPLOY_PASSWORD",
        "secret://_TOKEN2",
        "secret://KRONN_QUICKAPI_X_HEADERS_0",
    ] {
        assert!(explicit_placeholder(kept), "{kept}");
        let line = format!("{{\"token\": \"{kept}\"}}");
        assert_eq!(redact_agent_output(&line), line);
    }
    let token = ["ghp", "_", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    for masked in [
        "secret://hunter2!x".to_string(),
        "secret://".to_string(),
        "secret://2FA".to_string(),
        "secret://A B".to_string(),
        "secret://Tr0ub4dor_and_3".to_string(),
        "SECRET://DEPLOY_PASSWORD".to_string(),
        "\u{0455}ecret://DEPLOY_PASSWORD".to_string(),
        format!("secret://{token}"),
        format!("secret://{}", ["AKIA", "Q3EGRVEXK5MZ7JWN"].concat()),
    ] {
        assert!(!explicit_placeholder(&masked), "{masked}");
        let stored = redact_agent_output(&format!("{{\"token\": \"{masked}\"}}"));
        assert!(stored.contains("REDACTED"), "{stored}");
        let tail = masked.split("://").nth(1).unwrap_or_default();
        if tail.len() > 3 {
            assert!(!stored.contains(tail), "{stored}");
        }
        let line = format!("curl -H \"Authorization: Bearer {masked}\" https://x.test");
        let audited = redact_for_audit_artifact(&line).0;
        if tail.len() > 3 {
            assert!(!audited.contains(tail), "{audited}");
        }
    }
}

// ── Round 23 ───────────────────────────────────────────

/// A JSON container written as the value of a secret-ish name is read with
/// that name by the text pass: every literal of it is masked, whether the JSON
/// pass changed it or it fills its line under the name.
#[test]
fn a_json_value_keeps_the_name_it_is_assigned_to() {
    use crate::core::redact::redact_stored_text;
    for (text, audit, agent) in [
        (
            r#"password = {"db": "Summer2024!", "api_key": "x9y8z7w6v5"}"#,
            r#"password = ***REDACTED***"***REDACTED***": "***REDACTED***", "***REDACTED***": "***REDACTED***"}"#,
            r#"password = {"db": "***REDACTED***", "api_key": "***REDACTED***"}"#,
        ),
        (
            concat!(
                r#"API_KEY = ["s"#,
                r#"k-proj-AAAAAAAAAAAAAAAAAAAAAAAA", "a1b2c3d4e5f6g7h8"]"#
            ),
            r#"API_KEY = ***REDACTED***"***REDACTED***", "***REDACTED***"]"#,
            r#"API_KEY = ["sk-***REDACTED***", "***REDACTED***"]"#,
        ),
        (
            "api_key =\n  {\"primary\": \"S3cr3tVal-99\"}",
            "api_key =\n  ***REDACTED***\"***REDACTED***\": \"***REDACTED***\"}",
            "api_key =\n  {\"primary\": \"***REDACTED***\"}",
        ),
    ] {
        assert_eq!(audited(text), audit, "{text}");
        assert_eq!(stored(text), agent, "{text}");
        let kept = redact_stored_text(text);
        for secret in ["Summer2024", "a1b2c3d4", "S3cr3tVal"] {
            assert!(!kept.contains(secret), "{text} -> {kept}");
        }
    }
    // A name that is no secret's leaves the document to the JSON pass.
    for kept in [
        r#"config = {"db": "main", "pool": 4}"#,
        "result =\n  {\"primary\": \"main\"}",
        r#"Output: {"model":"x","max_tokens":4096}"#,
    ] {
        assert_eq!(audited(kept), kept);
        assert_eq!(stored(kept), kept);
    }
}

/// Stored text (run outputs, Quick Exec output, API call logs) goes through
/// the audit's reader: JSON inside a line, the command-line reader.
#[test]
fn stored_text_reads_json_in_a_line_and_command_lines() {
    use crate::core::redact::redact_stored_text;
    for (text, out) in [
        (
            r#"INFO {"Name":"DB_PASSWORD","Value":"hunter2"}"#,
            r#"INFO {"Name":"DB_PASSWORD","Value":"***REDACTED***"}"#,
        ),
        (
            "mysql -u root -phunter2 shop",
            "mysql -u root -p***REDACTED*** shop",
        ),
        (
            r#"{"Name":"DB_PASSWORD","Value":"hunter2"}"#,
            r#"{"Name":"DB_PASSWORD","Value":"***REDACTED***"}"#,
        ),
        (
            "curl 'https://x.test/login?password=hunter2'",
            "curl 'https://x.test/login'",
        ),
    ] {
        assert_eq!(redact_stored_text(text), out, "{text}");
    }
    for kept in KEPT_AGENT_LINES {
        assert_eq!(redact_stored_text(kept), *kept);
    }
}

/// A long key over many values is read once: the readers stay linear in
/// time and in memory (a key is shared, never copied per value).
#[test]
fn a_long_key_over_many_values_stays_linear() {
    let agent = |text: &str| {
        crate::core::redact::redact_agent_output(text);
    };
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let export = |text: &str| {
        masked_body(serde_json::from_str(text).unwrap());
    };
    let numbers = |n: usize| format!("{{\"{}\": [{}0]}}", "k".repeat(10 * n), "0,".repeat(n));
    let secret = |n: usize| {
        format!(
            "{{\"{}password\": [{}0]}}",
            "k".repeat(10 * n),
            "0,".repeat(n)
        )
    };
    let strings = |n: usize| {
        format!(
            "{{\"{}\": [{}\"a1\"]}}",
            "k".repeat(10 * n),
            "\"a1\",".repeat(n)
        )
    };
    let objects = |n: usize| format!("{{\"{}\": [{}{{}}]}}", "k".repeat(10 * n), "{},".repeat(n));
    let dashes = |n: usize| {
        format!(
            "{{\"{}\": [{}\"a\"]}}",
            "-".repeat(10 * n),
            "\"a\",".repeat(n)
        )
    };
    for (label, make) in [
        ("numbers", &numbers as &dyn Fn(usize) -> String),
        ("secret", &secret),
        ("strings", &strings),
        ("objects", &objects),
        ("dashes", &dashes),
    ] {
        assert_linear(&format!("{label}: agent"), make, 1_000, &agent);
        assert_linear(&format!("{label}: audit"), make, 1_000, &audit);
        assert_linear(&format!("{label}: export"), make, 1_000, &export);
    }
    // The values under a secret's long name are still masked.
    let out = crate::core::redact::redact_agent_output(&secret(100));
    assert_eq!(out.matches("***REDACTED***").count(), 101, "{out}");
}

/// A YAML item pairs a name with its value over lines: the value is read
/// under the name, quoted or not, in either order. `valueFrom`, another
/// item's value, a reference or a template is no literal.
#[test]
fn a_yaml_name_value_item_is_read_under_its_name() {
    r14_cases(&[
        (
            "env:\n  - name: DB_PASSWORD\n    value: hunter2",
            Some("env:\n  - name: DB_PASSWORD\n    value: ***REDACTED***"),
        ),
        (
            "env:\n  - name: \"DB_PASSWORD\"\n    value: 'hunter2'",
            Some("env:\n  - name: \"DB_PASSWORD\"\n    value: '***REDACTED***'"),
        ),
        (
            "env:\n  - value: hunter2\n    name: DB_PASSWORD",
            Some("env:\n  - value: ***REDACTED***\n    name: DB_PASSWORD"),
        ),
        (
            "env:\n- name: API_TOKEN\n  value: \"abc123def\" # rotated\n- name: LOG_LEVEL\n  value: debug",
            Some("env:\n- name: API_TOKEN\n  value: \"***REDACTED***\" # rotated\n- name: LOG_LEVEL\n  value: debug"),
        ),
        (
            "- name: auth_user\n  value: admin:hunter2",
            Some("- name: auth_user\n  value: ***REDACTED***"),
        ),
        (
            "env:\n  - name: DB_PASSWORD\n    valueFrom:\n      secretKeyRef:\n        name: db\n        key: password",
            None,
        ),
        ("env:\n  - name: DB_PASSWORD\n  - value: hunter2", None),
        ("env:\n  - name: DB_PASSWORD\n    value: \"{{connection.password}}\"", None),
        ("env:\n  - name: LOG_LEVEL\n    value: debug", None),
    ]);
}

/// A dict as Python or Node prints it is read as JSON pairs, over lines too:
/// a name/value pair and a secret's key mask their literal, whatever it is.
#[test]
fn a_printed_dict_is_read_as_json_pairs() {
    r14_cases(&[
        (
            "{'Parameter': {'Name': '/prod/db/password', 'Value': 'hunter2'}}",
            Some("{'Parameter': {'Name': '/prod/db/password', 'Value': '***REDACTED***'}}"),
        ),
        (
            "{'Parameter': {'Name': '/prod/db/password',\n               'Value': 'hunter2'}}",
            Some("{'Parameter': {'Name': '/prod/db/password',\n               'Value': '***REDACTED***'}}"),
        ),
        ("{'password': 'x'}", Some("{'password': '***REDACTED***'}")),
        (
            "print({'password': 'hunter'})",
            Some("print({'password': '***REDACTED***'})"),
        ),
        ("{'Name': 'LOG_LEVEL', 'Value': 'debug'}", None),
        ("{'token_type': 'bearer', 'expires_in': 3600}", None),
    ]);
}

/// A form body or a query inside one word is read pair by pair on every
/// surface: the first query parameter, an option's `=` or glued quote.
#[test]
fn a_form_body_or_a_query_is_read_pair_by_pair() {
    r14_cases(&[
        (
            "curl 'https://x.test/login?password=hunter2'",
            Some("curl 'https://x.test/login?password=***REDACTED***'"),
        ),
        (
            "curl --data='log=admin&password=hunter2' https://x.test",
            Some("curl --data='log=admin&password=***REDACTED***' https://x.test"),
        ),
        (
            "curl -d'log=admin&pwd=hunter2' https://x.test",
            Some("curl -d'log=admin&pwd=***REDACTED***' https://x.test"),
        ),
        (
            "curl --data=password=hunter2 https://x.test",
            Some("curl --data=password=***REDACTED*** https://x.test"),
        ),
        (
            "curl -d'password=hunter2' https://x.test",
            Some("curl -d'password=***REDACTED***' https://x.test"),
        ),
        ("curl 'https://x.test/search?q=token&page=2'", None),
        (
            "curl -d 'grant_type=password&scope=read' https://x.test",
            None,
        ),
    ]);
}

/// Escaped JSON in a shell word reads `\\` as a backslash: an escaped quote
/// inside a name/value value does not end it.
#[test]
fn an_escaped_quote_inside_an_escaped_json_value_is_part_of_it() {
    r14_cases(&[(
        "curl -d \"{\\\"Name\\\":\\\"DB_PASSWORD\\\",\\\"Value\\\":\\\"p@ss\\\\\\\"word\\\"}\"",
        Some("curl -d \"{\\\"Name\\\":\\\"DB_PASSWORD\\\",\\\"Value\\\":\\\"***REDACTED***\\\"}\""),
    )]);
    r14_cases(&[(
        "curl -d \"{\\\"Name\\\":\\\"LOG_LEVEL\\\",\\\"Value\\\":\\\"de\\\\\\\"bug\\\"}\"",
        None,
    )]);
}

/// Under a user's key a password may hold a blank; a blank in the user or
/// right after the colon is prose.
#[test]
fn a_user_key_password_may_hold_a_blank() {
    r11_json(
        r#"{"auth_user":"admin:correct horse"}"#,
        &format!(r#"{{"auth_user":{}}}"#, r11_quoted()),
        r#"{"auth_user":"***REDACTED***"}"#,
    );
    for kept in [
        r#"{"login":"Last login: Mon Dec 1"}"#,
        r#"{"user":"admin: root access"}"#,
    ] {
        r10_json_kept(kept);
    }
}

/// A command whose quoted argument spans lines is read whole after a JSON
/// document inside it; a prose apostrophe before it does not split it.
#[test]
fn a_command_over_lines_keeps_its_password_program() {
    r14_cases(&[
        (
            "sshpass -f '{\n\"token\":\"abc\"\n}' -p hunter2 ssh h",
            Some("sshpass -f '{\n\"token\":\"***REDACTED***\"\n}' -p ***REDACTED*** ssh h"),
        ),
        (
            "Let's run: mysql -e 'select 1\nfrom t' -phunter2",
            Some("Let's run: mysql -e 'select 1\nfrom t' -p***REDACTED***"),
        ),
        ("Let's run: mysql -e 'select 1\nfrom t' -h db", None),
    ]);
}

/// A password program's glued option value holding a symbol of any script
/// is a password (`mysql -p€`; letters alone stay prose, like `-phunter`),
/// and a word after an option naming a password is its value in free text,
/// unless a sentence puts it there.
#[test]
fn a_password_option_value_is_read_in_free_text() {
    r14_cases(&[
        ("mysql -p€", Some("mysql -p***REDACTED***")),
        (
            "run --password hunter",
            Some("run --password ***REDACTED***"),
        ),
        (
            "run --password=hunter",
            Some("run --password=***REDACTED***"),
        ),
        (
            "tool --db-passwd letmein",
            Some("tool --db-passwd ***REDACTED***"),
        ),
    ]);
    for prose in [
        "Use --password to set it.",
        "Pass --token to the CLI, never the value itself.",
        "Give --password only when asked.",
    ] {
        assert_eq!(masked_prompt(prose), prose);
        assert_eq!(audited(prose), prose);
        assert_eq!(stored(prose), prose);
    }
}

/// A quote closing a shell word is no value cut at the end of the text; an
/// operator is never an option's value.
#[test]
fn a_closing_quote_or_an_operator_is_no_value() {
    // The baseline takes the operator for the value: masked too.
    r14_cases(&[(
        "mysql -h db -p && mysql -phunter2",
        Some("mysql -h db -p ***REDACTED*** mysql -p***REDACTED***"),
    )]);
    // A value glued to the quote is the word's, letters alone too: the cut
    // value runs to the end of the line.
    for glued in [
        "curl -d 'a=1&password='hunter2 https://x.test",
        "curl -d 'a=1&password='CorrectHorseBattery https://x.test",
        "curl -d \"a=1&password=\"CorrectHorseBattery https://x.test",
    ] {
        let quote = &glued[22..23];
        let cut = format!("curl -d {quote}a=1&password={quote}***REDACTED***");
        assert_eq!(audited(glued), cut);
        assert_eq!(crate::core::redact::redact_stored_text(glued), cut);
        assert_eq!(masked_line(glued), REDACTED);
        assert_eq!(masked_prompt(glued), REDACTED);
    }
    assert_eq!(
        stored("curl -d 'a=1&password='hunter2 https://x.test"),
        "curl -d 'a=1&password=***REDACTED*** https://x.test"
    );
    // A value cut at the end of the text is still masked, letters alone too
    // (no word reader takes them).
    for (cut, secret) in [
        ("echo 'a' && TOKEN='abc123", "abc123"),
        ("It's: password='hunter2 more", "hunter2"),
        ("echo 'a' && TOKEN='abcdefghij", "abcdefghij"),
        ("It's: password='correcthorse more", "correcthorse"),
    ] {
        assert!(!audited(cut).contains(secret), "{cut}");
        assert_eq!(masked_line(cut), REDACTED, "{cut}");
    }
}

/// The new readers stay linear on hostile inputs.
#[test]
fn the_round_23_readers_stay_linear() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let line = |text: &str| {
        secret_flag(text, None, false);
    };
    for (label, make, size) in [
        (
            "yaml items",
            &(|n: usize| "- name: X\n".repeat(n)) as &dyn Fn(usize) -> String,
            2_000,
        ),
        (
            "yaml secret items",
            &|n| "- name: DB_PASSWORD\n  value: a1\n".repeat(n),
            1_000,
        ),
        (
            "yaml nesting",
            &|n| {
                (0..n)
                    .map(|i| format!("{}name: DB_PASSWORD\n", " ".repeat(i % 200)))
                    .collect()
            },
            1_000,
        ),
        (
            "yaml block scalar",
            &|n| format!("- name: DB_PASSWORD\n  value: |\n{}", "    a1\n".repeat(n)),
            2_000,
        ),
        (
            "printed dicts",
            &|n| "{'Name': 'DB_PASSWORD', 'Value': 'a1', ".repeat(n),
            500,
        ),
        (
            "nested quotes",
            &|n| format!("{}{}", "'\"".repeat(n), "x"),
            2_000,
        ),
        (
            "query pairs",
            &|n| format!("curl 'https://x.test/?{}'", "password=a1&".repeat(n)),
            1_000,
        ),
        (
            "escaped json",
            &|n| {
                format!(
                    "curl -d \"{}\"",
                    "{\\\"Name\\\":\\\"DB_PASSWORD\\\",\\\"Value\\\":\\\"a\\\\\\\"b\\\"} "
                        .repeat(n)
                )
            },
            500,
        ),
        (
            "cut quotes",
            &|n| format!("{}password='a1", "x='y' ".repeat(n)),
            1_000,
        ),
        (
            "apostrophes",
            &|n| format!("{}mysql -e 'a\nb' -pa1", "Let's go. ".repeat(n)),
            1_000,
        ),
        (
            "joined lines after documents",
            &|n| format!("sshpass -f '{}' -p a1", "{\"token\":\"abc\"}\n".repeat(n)),
            500,
        ),
    ] {
        assert_linear(&format!("{label}: audit"), make, size, &audit);
        assert_linear(&format!("{label}: line"), make, size, &line);
    }
}

// ── Round 24 ───────────────────────────────────────────

/// A quote closes only a quote of its own kind: an apostrophe inside a
/// double-quoted `-c` string opens the value cut at the end of the text.
#[test]
fn a_quote_inside_the_other_kind_opens_a_cut_value() {
    r14_cases(&[
        (
            "sh -c \"export DB_PASSWORD='correcthorsebattery",
            Some("sh -c \"export DB_PASSWORD='***REDACTED***"),
        ),
        (
            "python -c \"connect(password = 'Hunter2!",
            Some("python -c \"connect(password = '***REDACTED***"),
        ),
        (
            "sh -c \"mysql -e 'select 1' && TOKEN='abcdefghij",
            Some("sh -c \"mysql -e 'select 1' && TOKEN='***REDACTED***"),
        ),
    ]);
}

/// In a field of free text, a bare word after a password option is its value
/// only on a line that reads as a command; the audit and agent output still
/// mask it in a sentence.
#[test]
fn a_password_word_in_a_sentence_keeps_a_free_text_field() {
    for (prose, audit) in [
        (
            "Run mysqldump with --password never inline",
            "Run mysqldump with --password ***REDACTED*** inline",
        ),
        (
            "Utilise --password puis saisis-le",
            "Utilise --password ***REDACTED*** saisis-le",
        ),
    ] {
        assert_eq!(masked_prompt(prose), prose);
        assert_eq!(audited(prose), audit);
        assert_eq!(stored(prose), audit);
        assert_eq!(masked_line(prose), REDACTED);
    }
    for command in [
        "run --password hunter",
        "mysqldump --password never inline",
        "$ mysqldump --password hunter",
        "Run `mysqldump --password hunter` now",
        "Steps:\n```\nmysqldump --password hunter\n```",
        "Steps:\n```\nInvoke-Sqlcmd --password hunter\n```",
        "- mysqldump --password hunter",
        "DB=x mysqldump --password hunter",
        "Use --password hunter2 here",
        "Run mysqldump with --password never inline and TOKEN=abc123def",
    ] {
        assert_eq!(masked_prompt(command), REDACTED, "{command}");
    }
}

/// A placeholder reads the same under a secret's key whichever quotes print
/// the dict.
#[test]
fn printed_and_json_dicts_agree_on_placeholders() {
    for value in [
        "required",
        "optional",
        "<your password>",
        "***",
        "changeme",
        "{{password}}",
        "${DB_PASSWORD}",
        "hunter2",
    ] {
        let json = format!("{{\"password\": \"{value}\"}}");
        let printed = format!("{{'password': '{value}'}}");
        let swap = |text: String| text.replace('"', "'");
        assert_eq!(
            masked_prompt(&printed),
            swap(masked_prompt(&json)),
            "{value}"
        );
        assert_eq!(masked_line(&printed), swap(masked_line(&json)), "{value}");
        assert_eq!(audited(&printed), swap(audited(&json)), "{value}");
    }
}

/// `util.inspect` quotes no key, and a Python repr double-quotes a value
/// holding an apostrophe: both are read as JSON pairs.
#[test]
fn a_node_print_and_a_mixed_quote_repr_are_read_as_pairs() {
    r14_cases(&[
        (
            "{ Name: 'DB_PASSWORD', Value: 'hunter2' }",
            Some("{ Name: 'DB_PASSWORD', Value: '***REDACTED***' }"),
        ),
        (
            "{'Name': 'DB_PASSWORD', 'Value': \"it's\"}",
            Some("{'Name': 'DB_PASSWORD', 'Value': \"***REDACTED***\"}"),
        ),
        (
            "Here's the dict: { Name: 'DB_PASSWORD', Value: 'hunter2' }",
            Some("Here's the dict: { Name: 'DB_PASSWORD', Value: '***REDACTED***' }"),
        ),
        (
            "{ Parameter: { Name: '/prod/db/password', Value: 'hunter' } }",
            Some("{ Parameter: { Name: '/prod/db/password', Value: '***REDACTED***' } }"),
        ),
        (
            "{'a': 'x\\'y', 'password': 'p\\'q'}",
            Some("{'a': 'x\\'y', 'password': '***REDACTED***'}"),
        ),
        ("{ Name: 'LOG_LEVEL', Value: 'debug' }", None),
        ("{'Name': 'LOG_LEVEL', 'Value': \"it's\"}", None),
        ("{ token_type: 'bearer', expires_in: 3600 }", None),
    ]);
}

/// A YAML value on the line after its key, and a flow mapping, are read under
/// the item's name.
#[test]
fn a_yaml_value_on_the_next_line_or_in_a_flow_mapping_is_read() {
    r14_cases(&[
        (
            "env:\n  - name: DB_PASSWORD\n    value:\n      hunter2",
            Some("env:\n  - name: DB_PASSWORD\n    value:\n      ***REDACTED***"),
        ),
        (
            "env:\n  - {name: DB_PASSWORD, value: hunter2}",
            Some("env:\n  - {name: DB_PASSWORD, value: ***REDACTED***}"),
        ),
        (
            "env: [{name: DB_PASSWORD, value: hunter2}, {name: LOG_LEVEL, value: debug}]",
            Some("env: [{name: DB_PASSWORD, value: ***REDACTED***}, {name: LOG_LEVEL, value: debug}]"),
        ),
        (
            "env:\n  - name: DB_PASSWORD\n    value:\n      secretKeyRef: x",
            None,
        ),
        ("env:\n  - {name: LOG_LEVEL, value: debug}", None),
        ("env:\n  - name: DB_PASSWORD\n    value:\n  - name: X", None),
    ]);
}

/// The round 24 readers stay linear on hostile inputs.
#[test]
fn the_round_24_readers_stay_linear() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let prompt = |text: &str| {
        masked_prompt(text);
    };
    for (label, make, size) in [
        (
            "bare keys",
            &(|n: usize| format!("{{ {}", "a: 'b', ".repeat(n))) as &dyn Fn(usize) -> String,
            1_000,
        ),
        (
            "bare values",
            &|n| format!("- {{{}}}", "name: DB_PASSWORD, value: a, ".repeat(n)),
            500,
        ),
        ("open braces", &|n| "{ a: ".repeat(n), 1_000),
        (
            "mixed quotes",
            &|n| format!("{{{}}}", "'a': \"it's\", ".repeat(n)),
            1_000,
        ),
        (
            "long bare key",
            &|n| format!("{{ {}", "a".repeat(10 * n)),
            1_000,
        ),
        (
            "prose password words",
            &|n| "Use --password never here.\n".repeat(n),
            500,
        ),
        (
            "backticks",
            &|n| format!("{}--password never", "`".repeat(n)),
            2_000,
        ),
        ("fences", &|n| "```\nx --password a\n".repeat(n), 500),
        (
            "other-kind quotes",
            &|n| format!("sh -c \"{}TOKEN='abc", "x='y' ".repeat(n)),
            1_000,
        ),
        (
            "next-line values",
            &|n| format!("- name: DB_PASSWORD\n  value:\n{}", "    a\n".repeat(n)),
            2_000,
        ),
    ] {
        assert_linear(&format!("{label}: audit"), make, size, &audit);
        assert_linear(&format!("{label}: prompt"), make, size, &prompt);
    }
}

// ── Round 25 ───────────────────────────────────────────

/// A word with a secret's own shape after a password option stays masked in
/// a sentence of free text; only a word of prose is read as no value there.
#[test]
fn a_vendor_token_after_a_password_option_stays_masked_in_prose() {
    for text in [
        concat!("Run tool --password s", "k-proj-abcdefghijklmnopqrstuvwx"),
        "Run tool --password xoxb-abcdefghijkl-mnopqrstuvwx",
    ] {
        assert_eq!(masked_prompt(text), REDACTED, "{text}");
    }
    assert_eq!(
        masked_prompt("Run mysqldump with --password never inline"),
        "Run mysqldump with --password never inline"
    );
}

/// A quote with a word glued to it opens that word's value, whatever an
/// unmatched quote before it reads (`&'a`, `users'`, a cut log line).
#[test]
fn a_quote_with_a_glued_value_opens_it() {
    for (text, audit, agent) in [
        (
            "let x: &'a str = \"\"; password='CorrectHorseBattery",
            "let x: &'a str = \"\"; password='***REDACTED***",
            "let x: &'a str = \"\"; password='***REDACTED***",
        ),
        (
            "// users' config: password = 'a' + 'CorrectHorseBattery'",
            "// users' config: password = '***REDACTED***' + '***REDACTED***'",
            "// users' config: password = 'a' + '***REDACTED***'",
        ),
        (
            "...truncated\", password = \"a\" + \"CorrectHorseBattery\"",
            "...truncated\", password = \"***REDACTED***\" + \"***REDACTED***\"",
            "...truncated\", password = \"a\" + \"***REDACTED***\"",
        ),
        (
            "curl -H 'X: hi\npassword='a' + 'CorrectHorseBattery'",
            "curl -H 'X: hi\npassword='***REDACTED***' + '***REDACTED***'",
            "curl -H 'X: hi\npassword='a' + '***REDACTED***'",
        ),
    ] {
        assert_eq!(audited(text), audit, "{text}");
        assert_eq!(
            crate::core::redact::redact_stored_text(text),
            audit,
            "{text}"
        );
        assert_eq!(stored(text), agent, "{text}");
        assert_eq!(masked_line(text), REDACTED, "{text}");
        assert_eq!(masked_prompt(text), REDACTED, "{text}");
    }
}

/// A bare flow value is a string unless it is a number whole: a digit, `-`,
/// `!` or `@` may start a password.
#[test]
fn a_bare_flow_value_is_a_string_unless_a_whole_number() {
    let masked = |value: &str| {
        (
            format!("env:\n  - {{name: DB_PASSWORD, value: {value}}}"),
            Some("env:\n  - {name: DB_PASSWORD, value: ***REDACTED***}".to_owned()),
        )
    };
    let cases: Vec<(String, Option<String>)> = [
        "8f3a2b1c9d0e4f5a6b7c",
        "9hunter2",
        "-secret99",
        "@MyPass123",
        "!Hunter2",
    ]
    .into_iter()
    .map(masked)
    .chain([("env:\n  - {name: LOG_LEVEL, value: -1}".to_owned(), None)])
    .collect();
    let cases: Vec<(&str, Option<&str>)> = cases
        .iter()
        .map(|(text, out)| (text.as_str(), out.as_deref()))
        .collect();
    r14_cases(&cases);
}

/// A YAML block scalar's `#…` line is its text, a quoted name ends at its
/// own closing quote (`'DB_PASSWORD' # don't`), and a quoted value runs over
/// lines to its closing quote.
#[test]
fn a_yaml_scalar_is_read_to_its_own_end() {
    r14_cases(&[
        (
            "env:\n  - name: DB_PASSWORD\n    value: |\n      #Hunter2Secret",
            Some("env:\n  - name: DB_PASSWORD\n    value: |\n      ***REDACTED***"),
        ),
        (
            "env:\n  - name: 'DB_PASSWORD' # don't rotate\n    value: hunter2",
            Some("env:\n  - name: 'DB_PASSWORD' # don't rotate\n    value: ***REDACTED***"),
        ),
        (
            "env:\n  - name: \"DB_PASSWORD\" # \"prod\"\n    value: hunter2",
            Some("env:\n  - name: \"DB_PASSWORD\" # \"prod\"\n    value: ***REDACTED***"),
        ),
        (
            "env:\n  - name: DB_PASSWORD\n    value: \"line1\n      CorrectHorseBattery\"",
            Some("env:\n  - name: DB_PASSWORD\n    value: \"***REDACTED***\""),
        ),
        (
            "env:\n  - name: DB_PASSWORD\n    value:\n      # rotated\n      hunter2",
            Some("env:\n  - name: DB_PASSWORD\n    value:\n      # rotated\n      ***REDACTED***"),
        ),
        (
            "env:\n  - name: 'LOG_LEVEL' # don't change\n    value: debug",
            None,
        ),
    ]);
}

/// The reader's fallback (patterns that cannot be aligned) still reads the
/// lines a trailing `\` joins.
#[test]
fn the_unaligned_fallback_reads_joined_lines() {
    assert_eq!(
        crate::core::redact::redact_stored_text(
            "mysql -h db \\\n  -e 'https://x.test/?a=1' \\\n  -phunter2"
        ),
        "mysql -h db \\\n  -e 'https://x.test/' \\\n  -p***REDACTED***"
    );
    let token = concat!(
        "mysql -h db \\\n  -e 'g",
        "hp_abcdefghijklmnopqrstuvwxyz0123456789' \\\n  -phunter2"
    );
    for out in [
        audited(token),
        stored(token),
        crate::core::redact::redact_stored_text(token),
    ] {
        assert_eq!(
            out,
            "mysql -h db \\\n  -e 'gh*_***REDACTED***' \\\n  -p***REDACTED***"
        );
    }
}

/// A JSON document inside a YAML item or a printed dict leaves the item
/// whole to the text pass: the value beside the name is read under it.
#[test]
fn a_document_inside_an_item_keeps_the_item_whole() {
    r14_cases(&[
        (
            "env:\n  - name: DB_PASSWORD\n    meta: {\"token\": \"abc123def456\"}\n    value: hunter2",
            Some("env:\n  - name: DB_PASSWORD\n    meta: {\"token\": \"***REDACTED***\"}\n    value: ***REDACTED***"),
        ),
        (
            "env:\n  - name: DB_PASSWORD\n    meta:\n      {\"a\": 1}\n    value: hunter2",
            Some("env:\n  - name: DB_PASSWORD\n    meta:\n      {\"a\": 1}\n    value: ***REDACTED***"),
        ),
        (
            "{'Name': 'DB_PASSWORD',\n 'Meta': {\"token\": \"abc123def456\"},\n 'Value': 'hunter2'}",
            Some("{'Name': 'DB_PASSWORD',\n 'Meta': {\"token\": \"***REDACTED***\"},\n 'Value': '***REDACTED***'}"),
        ),
        (
            "env:\n  - name: LOG_LEVEL\n    meta:\n      {\"a\": 1}\n    value: debug",
            None,
        ),
    ]);
}

/// A JSON value is read under the name before it across blank and comment
/// lines and through a call wrapping it.
#[test]
fn a_json_value_is_read_under_its_name_through_a_call_or_blank_lines() {
    for (text, secrets) in [
        (
            "password = Some({\"db\": \"Summer2024!\", \"api_key\": \"x9y8z7w6v5\"})",
            ["Summer2024", "x9y8z7w6v5"],
        ),
        (
            "api_key =\n\n  {\"primary\": \"S3cr3tVal-99\"}",
            ["S3cr3tVal", "S3cr3tVal"],
        ),
        (
            "api_key =\n# rotated\n  {\"primary\": \"S3cr3tVal-99\"}",
            ["S3cr3tVal", "S3cr3tVal"],
        ),
    ] {
        for out in [
            audited(text),
            stored(text),
            crate::core::redact::redact_stored_text(text),
        ] {
            for secret in secrets {
                assert!(!out.contains(secret), "{text} -> {out}");
            }
        }
    }
    for kept in [
        "result = Some({\"db\": \"main\"})",
        "config =\n\n  {\"primary\": \"main\"}",
    ] {
        assert_eq!(audited(kept), kept);
        assert_eq!(stored(kept), kept);
    }
}

/// A value an escape starts is masked whole: no stray backslash is left.
#[test]
fn a_value_an_escape_starts_is_masked_whole() {
    r14_cases(&[
        (
            "curl -d \"{\\\"Name\\\":\\\"DB_PASSWORD\\\",\\\"Value\\\":\\\"\\\\\\\\hunter2\\\"}\"",
            Some("curl -d \"{\\\"Name\\\":\\\"DB_PASSWORD\\\",\\\"Value\\\":\\\"***REDACTED***\\\"}\""),
        ),
        (
            "{ Name: 'DB_PASSWORD', Value: '\\'secret' }",
            Some("{ Name: 'DB_PASSWORD', Value: '***REDACTED***' }"),
        ),
    ]);
}

/// No reader panics on hostile mixes of quotes, escapes, braces and
/// characters of any width.
#[test]
fn the_readers_never_panic_on_hostile_text() {
    let pieces = [
        "'",
        "\"",
        "{",
        "}",
        ":",
        ",",
        " ",
        "\\",
        "€",
        "é",
        "\n",
        "-",
        "password",
        "Name",
        "Value",
        "DB_PASSWORD",
        "a",
        "1",
        "[",
        "]",
        "=",
        "&",
        "?",
        "#",
        "|",
        "`",
        "--password ",
        "mysql -p",
        "- ",
        "value: ",
        "name: ",
        "{{x}}",
        "${A}",
        "'s",
        "\\\"",
        "\\'",
        "日本",
    ];
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..3_000 {
        let len = (next() % 14) as usize + 1;
        let text: String = (0..len)
            .map(|_| pieces[(next() % pieces.len() as u64) as usize])
            .collect();
        audited(&text);
        stored(&text);
        crate::core::redact::redact_stored_text(&text);
        masked_prompt(&text);
        masked_line(&text);
    }
}

/// The round 25 readers stay linear on hostile inputs.
#[test]
fn the_round_25_readers_stay_linear() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let prompt = |text: &str| {
        masked_prompt(text);
    };
    for (label, make, size) in [
        (
            "documents in an item",
            &(|n: usize| {
                format!(
                    "- name: DB_PASSWORD\n{}  value: a",
                    "  meta: {\"a\": 1}\n".repeat(n)
                )
            }) as &dyn Fn(usize) -> String,
            300,
        ),
        (
            "blank lines before documents",
            &|n| format!("api_key =\n{}", "\n{\"a\": 1}\n".repeat(n)),
            300,
        ),
        (
            "quoted value over lines",
            &|n| format!("- name: DB_PASSWORD\n  value: \"a\n{}", "    b\n".repeat(n)),
            2_000,
        ),
        ("glued quotes", &|n| "x='y'z ".repeat(n), 1_000),
        (
            "joined lines",
            &|n| {
                format!(
                    concat!("{}g", "hp_abcdefghijklmnopqrstuvwxyz0123456789 -pa1"),
                    "mysql \\\n".repeat(n)
                )
            },
            500,
        ),
        (
            "prose vendor words",
            &|n| concat!("Use --password s", "k-proj-abcdefghijklmnop here.\n").repeat(n),
            200,
        ),
    ] {
        assert_linear(&format!("{label}: audit"), make, size, &audit);
        assert_linear(&format!("{label}: prompt"), make, size, &prompt);
    }
}

// ── Round 26 ───────────────────────────────────────────

/// A quote no line of its item closes ends at the next item or key at or left
/// of its key: the items after it are read as such. A line of text there
/// still closes it.
#[test]
fn an_unclosed_quote_ends_with_its_item() {
    r14_cases(&[
        (
            "env:\n- name: WORKDIR\n  value: \"C:\\build\\\"\n- name: DB_PASSWORD\n  value: hunter2",
            Some("env:\n- name: WORKDIR\n  value: \"C:\\build\\\"\n- name: DB_PASSWORD\n  value: ***REDACTED***"),
        ),
        (
            "- name: GREETING\n  value: \"Hello\n- name: DB_PASSWORD\n  value: hunter2",
            Some("- name: GREETING\n  value: \"Hello\n- name: DB_PASSWORD\n  value: ***REDACTED***"),
        ),
        (
            "- name: MOTD\n  value: \"Welcome\n- name: DB_PASSWORD\n  value: \"hunter2\"",
            Some("- name: MOTD\n  value: \"Welcome\n- name: DB_PASSWORD\n  value: \"***REDACTED***\""),
        ),
        (
            "- name: LOG_LEVEL\n  value: \"C:\\tmp\\\"\n- name: API_KEY\n  value: 'abc'\n- name: DB_PASSWORD\n  value: hunter2\"",
            Some("- name: LOG_LEVEL\n  value: \"C:\\tmp\\\"\n- name: API_KEY\n  value: '***REDACTED***'\n- name: DB_PASSWORD\n  value: ***REDACTED***"),
        ),
        (
            "- name: DB_PASSWORD\n  value: \"hunter2\nnote\" here",
            Some("- name: DB_PASSWORD\n  value: \"***REDACTED***\" here"),
        ),
        (
            "- name: WORKDIR\n  value: \"C:\\build\\\"\n- name: LOG_LEVEL\n  value: debug",
            None,
        ),
    ]);
}

/// A comment line before a value's text ends nothing, at any indent; a block
/// scalar's deeper `#` line is its text.
#[test]
fn a_comment_before_a_value_ends_nothing() {
    r14_cases(&[
        (
            "env:\n  - name: DB_PASSWORD\n    value:\n  # comment at item level\n      hunter2",
            Some("env:\n  - name: DB_PASSWORD\n    value:\n  # comment at item level\n      ***REDACTED***"),
        ),
        (
            "- name: DB_PASSWORD\n  value:\n# rotated weekly\n    hunter2",
            Some("- name: DB_PASSWORD\n  value:\n# rotated weekly\n    ***REDACTED***"),
        ),
        (
            "- name: DB_PASSWORD\n  value: |\n# note\n    hunter2",
            Some("- name: DB_PASSWORD\n  value: |\n# note\n    ***REDACTED***"),
        ),
        (
            "- name: DB_PASSWORD\n  value: |\n    # kept\n    hunter2",
            Some("- name: DB_PASSWORD\n  value: |\n    ***REDACTED***"),
        ),
    ]);
}

/// A text that already holds a character of the documents' stand-in range
/// is masked in place, the character kept where it was.
#[test]
fn private_use_characters_keep_their_place() {
    let text = "note \u{E000}\u{E010}\u{E001} here\n- name: DB_PASSWORD\n  value: hunter2\n{\"password\": \"s3cr3t-value-1\", \"user\": \"bob\"}";
    let want = "note \u{E000}\u{E010}\u{E001} here\n- name: DB_PASSWORD\n  value: ***REDACTED***\n{\"password\": \"***REDACTED***\", \"user\": \"bob\"}";
    assert_eq!(audited(text), want);
    assert_eq!(stored(text), want);
    assert_eq!(crate::core::redact::redact_stored_text(text), want);
}

#[test]
fn the_round_26_readers_stay_linear() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    for (label, make, size) in [
        (
            "unclosed quoted items",
            &(|n: usize| "- name: A\n  value: \"C:\\x\\\"\n    more\n".repeat(n))
                as &dyn Fn(usize) -> String,
            1_000,
        ),
        (
            "comments before a value",
            &|n| format!("- name: DB_PASSWORD\n  value:\n{}    a", "# c\n".repeat(n)),
            2_000,
        ),
    ] {
        assert_linear(&format!("{label}: audit"), make, size, &audit);
    }
}

// ── Round 27 ───────────────────────────────────────────

/// Every input the reviews of these readers gave, with the secrets in it:
/// none is shown on any surface.
const REVIEWED: &[(&str, &[&str])] = &[
    (
        "env:\n- name: WORKDIR\n  value: \"C:\\build\\\"\n- name: DB_PASSWORD\n  value: hunter2",
        &["hunter2"],
    ),
    (
        "env:\n  - name: GREETING\n    value: \"Hello\n  - name: DB_PASSWORD\n    value: hunter2",
        &["hunter2"],
    ),
    (
        "- name: MOTD\n  value: \"Welcome\n- name: DB_PASSWORD\n  value: \"hunter2\"",
        &["hunter2"],
    ),
    (
        "- name: DB_PASSWORD\n  value:\n# rotated weekly\n    hunter2",
        &["hunter2"],
    ),
    (
        "- name: DB_PASSWORD\n  value: |\n# note\n    hunter2",
        &["hunter2"],
    ),
    (
        "note \u{E000}\u{E010}\u{E001} here\n- name: DB_PASSWORD\n  value: hunter2\n{\"password\": \"s3cr3t-value-1\", \"user\": \"bob\"}",
        &["hunter2", "s3cr3t-value"],
    ),
    (
        "{'password':\n 'hunter2', 'meta': {\"api_key\": \"zzz-secret-1\"}}",
        &["hunter2", "zz-sec"],
    ),
    (
        concat!("Use --password s", "k-proj-abc123def456ghi789jkl to log in"),
        &["abc123def456"],
    ),
    (
        "curl 'a=1&password='hunter2",
        &["hunter2"],
    ),
    (
        "- {name: DB_PASSWORD, value: 8f3a9c2d}",
        &["8f3a"],
    ),
    (
        "- {name: DB_PASSWORD, value: 12345678}",
        &["12345678"],
    ),
    (
        "mysql -h db \\\n  -phunter2",
        &["hunter2"],
    ),
    (
        "password =\n\n\n{\"user\":\"x\",\"pass\":\"hunter2\"}",
        &["hunter2"],
    ),
    (
        "api_key = Some({\"value\": \"abc123secret\"})",
        &["abc123secret"],
    ),
    (
        "- name: DB_PASSWORD\n  value: \"hunter2\n    continued\"",
        &["hunter2"],
    ),
    (
        "- name: DB_PASSWORD\n  value: hunter2\n{\"password\": \"s3cr3t-value-2\"}\n- name: API_TOKEN\n  meta: {\"a\": \"b\"}\n  value: tok-zzz-9",
        &["hunter2", "zzz-9", "s3cr3t-value"],
    ),
    (
        "- name: API_TOKEN\n  meta: {\"password\": \"s3cr3t-value-3\"}\n  value: tok-zzz-9\n",
        &["zzz-9", "s3cr3t-value"],
    ),
    (
        "- name: LOG_LEVEL\n  value: debug\nexport API_TOKEN=hunter2{\"password\":\"zz-sec-1\"}",
        &["hunter2", "zz-sec"],
    ),
    (
        "- name: LOG_LEVEL\n  value: debug\ncurl -d '{\"password\":\"zz-sec-2\"}' -u admin:hunter2Secret https://x.test",
        &["hunter2", "zz-sec"],
    ),
    (
        "- name: LOG_LEVEL\n  value: debug\npassword: \"hunter2 {\"api_key\":\"zz-sec-3\"}\"",
        &["hunter2", "zz-sec"],
    ),
    (
        "- name: LOG_LEVEL\n  value: debug\nDB_PASSWORD={\"a\":\"zz-sec-4\",\"password\":\"x\"}hunter2",
        &["hunter2", "zz-sec"],
    ),
    (
        "- name: LOG_LEVEL\n  value: debug\ntoken = '{\"password\":\"zz-sec-5\"}' + 'hunter2tail'",
        &["hunter2", "zz-sec"],
    ),
    (
        "- name: DB_PASSWORD\n  value: \u{E000}\u{E011}\u{E001}\n{\"password\": \"zz-sec-6\"}\n{\"password\": \"zz-sec-7\"}",
        &["zz-sec"],
    ),
    (
        "- name: LOG_LEVEL\n  value: \"C:\\tmp\\\"\n- name: API_KEY\n  value: 'abc'\n- name: DB_PASSWORD\n  value: hunter2\"\n- name: SECRET_KEY\n  value: s3cretvalue",
        &["hunter2", "s3cretvalue"],
    ),
    (
        "env:\n  - name: DB_PASSWORD\n    value:\n  # comment at item level\n      hunter2\n",
        &["hunter2"],
    ),
    (
        "- name: DB_PASSWORD\n  value: '{\n    \"primary\": \"S3cr3tVal-99\",\n    \"replica\": \"R3plicaVal-77\"\n  }'\n- name: API_TOKEN\n  value: tok-zzz-9\n",
        &["S3cr3tVal", "R3plicaVal", "zzz-9"],
    ),
    (
        "- name: DB_PASSWORD\n  value: \"{\n    \\\"primary\\\": \\\"S3cr3tVal-99\\\"\n  }\"\n- name: API_TOKEN\n  value: tok-zzz-9\n",
        &["S3cr3tVal", "zzz-9"],
    ),
    (
        concat!("- name: TLS_KEY\n  value: \"-----BEGIN PRIVATE ", "KEY-----\n    MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\n    -----END PRIVATE ", "KEY-----\"\n- name: DB_PASSWORD\n  value: hunter2\n"),
        &["hunter2", "MIIEv"],
    ),
    (
        "- name: SSH_PRIVATE\n  value: \"line1\n  Zm9vYmFyYmF6cXV4c2VjcmV0\n  end\"\n- name: DB_PASSWORD\n  value: hunter2\n",
        &["hunter2", "Zm9vYmFy"],
    ),
    (
        "- name: DB_PASSWORD\n  value: \"first\n    CorrectHorseBattery\n  \"\n- name: LOG_LEVEL\n  value: debug\n",
        &["CorrectHorseBattery"],
    ),
    (
        "- name: DB_PASSWORD\n  value: |\n    # first line is a hash\n    hunter2\n    # trailing\n- name: API_TOKEN\n  value: tok-zzz-9\n",
        &["hunter2", "zzz-9"],
    ),
    (
        "- name: DB_PASSWORD\n  value: |\n# col0 comment\n    hunter2\n  # item comment\n    hunter3more\n",
        &["hunter2", "hunter3"],
    ),
    (
        "- name: DB_PASSWORD\n  value: \"first\n\t\tCorrectHorseBattery\"\n",
        &["CorrectHorseBattery"],
    ),
    (
        "- name: DB_PASSWORD\n  value:\n\thunter2\n",
        &["hunter2"],
    ),
    (
        "env:\n  - name: DB_PASSWORD\n    value:\n  # c\n      hunter2\n  - name: WORKDIR\n    value: \"C:\\build\\\"\n  - name: API_TOKEN\n    value: \"tok\n      zzz-9\"\n  - name: SECRET_KEY\n    value: s3cretvalue\n",
        &["hunter2", "zzz-9", "s3cretvalue"],
    ),
    (
        "- name: API_TOKEN\n  meta: {\"password\": \"zz-sec-8\"}\n  value: tok-zzz-9\nnote \u{E000}\n",
        &["zzz-9", "zz-sec"],
    ),
    (
        "- name: DB_PASSWORD\n  meta: {\"token\": \"abc123def456\"}\n  value: hunter2\n{\"a\": 1} \u{E011}\n",
        &["hunter2", "abc123def456"],
    ),
    (
        "{'Name': 'DB_PASSWORD',\n 'Meta': {\"token\": \"abc123def456\"},\n 'Value': 'hunter2'}\n\u{E001}",
        &["hunter2", "abc123def456"],
    ),
    (
        "- name: DB_PASSWORD\n# c\n  value: \"hunter2\n# not a comment inside quotes\n    tail\"\n- name: API_KEY\n  value: abc999\n",
        &["hunter2", "abc999"],
    ),
    (
        "- name: DB_PASSWORD\n  value: \"a\n    b: c\n    hunter2\"\n",
        &["hunter2"],
    ),
    (
        "- name: GREETING\n  value: \"Hello\n    world: it's me\n- name: DB_PASSWORD\n  value: hunter2\n",
        &["hunter2"],
    ),
    // A secret only some surfaces mask is listed on none.
    (
        "let x: &'a str = \"\"; password=' CorrectHorseBattery",
        &["CorrectHorseBattery"],
    ),
    (
        "// users' config: password = 'hunter2' + 'tail'",
        &["hunter2"],
    ),
    (
        "it's fine; password=' hunter2Secret more words",
        &[],
    ),
    (
        "echo 'a' password=' s3cretvalue",
        &["s3cretvalue"],
    ),
    (
        "\"users' list\", token=' abc123def456",
        &["abc123def456"],
    ),
    (
        "the users' password = 'CorrectHorseBattery'",
        &["CorrectHorseBattery"],
    ),
    (
        "curl -d 'a=1&password=' CorrectHorseBattery https://x.test",
        &[],
    ),
    (
        concat!("Use --password\n-----BEGIN RSA PRIVATE ", "KEY-----\nMIIEowIBAAKCAQEA1234567890abcdefghij\n-----END RSA PRIVATE ", "KEY-----\n"),
        &["1234567890abc", "MIIEow"],
    ),
    (
        concat!("Use --password -----BEGIN OPENSSH PRIVATE ", "KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU1234567890\n-----END OPENSSH PRIVATE ", "KEY-----"),
        &["b3BlbnNz"],
    ),
    (
        "Run it with --password \"hunter2Secret\" please",
        &["hunter2"],
    ),
    (
        "Set --password 'CorrectHorseBattery' in prose",
        &[],
    ),
    (
        "Use --password then\npassword=hunter2",
        &["hunter2"],
    ),
    (
        "Pass --password and\napi_key: abc123def456",
        &["abc123def456"],
    ),
    (
        "Run mysqldump with --password never inline\npassword=hunter2\n",
        &["hunter2"],
    ),
    (
        concat!("Pass --password g", "hp_abcdefghijklmnopqrstuvwxyz0123456789 in the text"),
        &["ghp_abcdef", "abcdefghijklmnop"],
    ),
    (
        concat!("Use --password key \"-----BEGIN PRIVATE ", "KEY-----\\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC\\n-----END PRIVATE ", "KEY-----\""),
        &["MIIEv"],
    ),
    (
        "Use --password as told\nDB_PASSWORD=hunter2",
        &["hunter2"],
    ),
    (
        concat!("--password x)password = hunter2Secret g", "hp_abcdefghijklmnopqrstuvwxyz0123456789"),
        &["hunter2Secret", "ghp_abcdef"],
    ),
    (
        concat!("--password x)password = hunter2Secret xo", "xb-1234567890-abcdefghijklmnop"),
        &["hunter2Secret", "abcdefghijklmnop"],
    ),
    // Agent output keeps it, as the baseline does: the other surfaces mask it.
    ("'a=1&--password=' | hunter2Secret", &[]),
    (
        "'a=1&api_key=' -hunter2Secret",
        &["hunter2Secret"],
    ),
    (
        "curl -d 'a=1&token=' -hunter2Secret",
        &["hunter2Secret"],
    ),
    (
        "x 'a&password=' -Secret123",
        &["Secret123"],
    ),
    ("curl -d 'a=1&password=' https://x.test hunter2Secret", &[]),
    (
        "let x: &'a str = \"\"; user='admin';password='hunter2Secret'",
        &["hunter2Secret"],
    ),
    (
        "// users' config\nuser='admin';password='hunter2Secret'",
        &["hunter2Secret"],
    ),
    (
        "let x = (&'a,password='hunter2Secret');",
        &["hunter2Secret"],
    ),
    (
        concat!("https://x.test/?token=zz-sec-9{\"password\":\"1\"}--password hunter2 g", "hp_abcdefghijklmnopqrstuvwxyz0123456789"),
        &["zz-sec-9", "ghp_abcdef"],
    ),
    // Unaligned with the baseline; a short, repeated or partly masked secret.
    (concat!("password=p@ss g", "hp_abcdefghijklmnopqrstuvwxyz0123456789"), &[]),
    ("password=p@ss https://user:hunter3pw@db.example.com/", &[]),
    ("password=ab!cd@ef https://user:hunter3pw@db.example.com/", &[]),
    ("password=a$b$c$d https://user:hunter3pw@db.example.com/", &[]),
    ("password=secret123 https://user:hunter3pw@db.example.com/ and secret123", &[]),
    (concat!("token: secret123 then secret123 g", "hp_abcdefghijklmnopqrstuvwxyz0123456789"), &[]),
    ("password=secret1234 https://user:hunter3pw@db.example.com/", &[]),
    (concat!("--password secret1234 xo", "xb-1234567890-abcdefghijklmnop"), &[]),
    // A value cut by an ellipsis stays in agent output; a whole one does not.
    ("disc_join({token: \"kr-join-...\"}) first", &[]),
    ("token: \"kr-join-a1b2c3d4e5f6\"", &["kr-join-a1b2c3d4e5f6"]),
];

/// The secrets of `text` one of the five surfaces shows.
fn kept_on_a_surface(text: &str, secrets: &[&str]) -> Vec<String> {
    let surfaces = [
        ("audit", audited(text)),
        ("stored", crate::core::redact::redact_stored_text(text)),
        ("agent", stored(text)),
        ("prompt", masked_prompt(text)),
        ("exec", masked_line(text)),
    ];
    let mut kept = Vec::new();
    for (surface, out) in surfaces {
        for secret in secrets {
            if out.contains(secret) {
                kept.push(format!("{surface} keeps {secret:?} of {text:?}: {out:?}"));
            }
        }
    }
    kept
}

#[test]
fn no_reviewed_input_shows_a_secret_on_any_surface() {
    let kept: Vec<String> = REVIEWED
        .iter()
        .flat_map(|(text, secrets)| kept_on_a_surface(text, secrets))
        .collect();
    assert!(kept.is_empty(), "{}", kept.join("\n"));
}

/// The longer reviewed inputs (characters of every width around a URL's
/// password, documents glued between options and tokens): each record is
/// the secrets its text holds on a line, then the text.
#[test]
fn no_reviewed_fixture_input_shows_a_secret_on_any_surface() {
    // Each token prefix is stored split by `{{~}}`: no token shape sits in
    // the repository. A space, tab or carriage return that ends a line is
    // stored as `{{sp}}`, `{{tab}}` or `{{cr}}`, so the file keeps none.
    let fixture: &str = &include_str!("export_secrets_reviewed.txt")
        .replace("{{~}}", "")
        .replace("{{sp}}", " ")
        .replace("{{tab}}", "\t")
        .replace("{{cr}}", "\r");
    let mut read = 0;
    let mut kept = Vec::new();
    for record in fixture.split("\n=====\n") {
        let (secrets, text) = record.split_once('\n').unwrap();
        let secrets: Vec<&str> = secrets.split_whitespace().collect();
        kept.extend(kept_on_a_surface(text, &secrets));
        read += 1;
    }
    assert_eq!(read, 3_914);
    assert!(kept.is_empty(), "{}", kept.join("\n"));
}

/// Inside its quotes a YAML value runs to the closing one, over deeper keys
/// and items and a closing line at its key's column; a tab-indented line
/// continues a value.
#[test]
fn a_quoted_yaml_value_runs_to_its_close() {
    r14_cases(&[
        (
            "- name: DB_PASSWORD\n  value: \"a\n    b: c\n    hunter2\"",
            Some("- name: DB_PASSWORD\n  value: \"***REDACTED***\""),
        ),
        (
            "- name: DB_PASSWORD\n  value: '{\n    \"primary\": \"S3cr3tVal-99\"\n  }'\n- name: API_TOKEN\n  value: tok-zzz-9",
            Some("- name: DB_PASSWORD\n  value: '***REDACTED***'\n- name: API_TOKEN\n  value: ***REDACTED***"),
        ),
        (
            "- name: DB_PASSWORD\n  value: \"first\n    CorrectHorseBattery\n  \"\n- name: LOG_LEVEL\n  value: debug",
            Some("- name: DB_PASSWORD\n  value: \"***REDACTED***\"\n- name: LOG_LEVEL\n  value: debug"),
        ),
        (
            "- name: DB_PASSWORD\n  value: \"first\n\t\tCorrectHorseBattery\"",
            Some("- name: DB_PASSWORD\n  value: \"***REDACTED***\""),
        ),
        (
            "- name: DB_PASSWORD\n  value:\n\thunter2",
            Some("- name: DB_PASSWORD\n  value:\n\t***REDACTED***"),
        ),
        (
            "- name: GREETING\n  value: \"Hello\n    world: it's me\n- name: DB_PASSWORD\n  value: hunter2",
            Some("- name: GREETING\n  value: \"Hello\n    world: it's me\n- name: DB_PASSWORD\n  value: ***REDACTED***"),
        ),
        // Unclosed, it holds its lines up to the next item.
        (
            "- name: DB_PASSWORD\n  value: \"hunter2\n    CorrectHorseBattery\n- name: LOG_LEVEL\n  value: debug",
            Some("- name: DB_PASSWORD\n  value: \"***REDACTED***\n- name: LOG_LEVEL\n  value: debug"),
        ),
    ]);
}

/// `private` closing a name after a key system names a key.
#[test]
fn a_key_system_private_names_a_secret() {
    assert!(secret_name("SSH_PRIVATE") && secret_name("gpg_private"));
    assert!(!secret_name("is_private") && !secret_name("private"));
    r14_cases(&[
        (
            "- name: SSH_PRIVATE\n  value: Zm9vYmFyYmF6cXV4c2VjcmV0",
            Some("- name: SSH_PRIVATE\n  value: ***REDACTED***"),
        ),
        ("- name: IS_PRIVATE\n  value: yes", None),
    ]);
}

/// The stand-ins of a text's documents are characters it does not hold: its
/// own private-use characters keep the whole-item reading.
#[test]
fn stand_ins_avoid_the_texts_own_characters() {
    r14_cases(&[
        (
            "- name: API_TOKEN\n  meta: {\"password\": \"zz-sec-8\"}\n  value: tok-zzz-9\nnote \u{E000}",
            Some("- name: API_TOKEN\n  meta: {\"password\": \"***REDACTED***\"}\n  value: ***REDACTED***\nnote \u{E000}"),
        ),
        (
            "{'Name': 'DB_PASSWORD',\n 'Meta': {\"token\": \"abc123def456\"},\n 'Value': 'hunter2'}\n\u{E001}",
            Some("{'Name': 'DB_PASSWORD',\n 'Meta': {\"token\": \"***REDACTED***\"},\n 'Value': '***REDACTED***'}\n\u{E001}"),
        ),
    ]);
}

/// A lone `=` or `:` sets an option's value apart; with no literal after it,
/// it is read as the value.
#[test]
fn a_spaced_separator_sets_an_option_value_apart() {
    for (text, want) in [
        // The baseline reads `=` as the value and masks the word after it too.
        (
            "x -password = hunter2",
            "x -password ***REDACTED*** ***REDACTED***",
        ),
        (
            "cmd --password = hunter2 && x",
            "cmd --password ***REDACTED*** ***REDACTED*** && x",
        ),
        ("hunter2 -passwd =", "hunter2 -passwd ***REDACTED***"),
    ] {
        assert_eq!(audited(text), want, "{text}");
        assert_eq!(stored(text), want, "{text}");
        assert_eq!(masked_line(text), REDACTED, "{text}");
    }
    let text = "{\"password\":\"1\"} -password = hunter2";
    for out in [audited(text), stored(text), masked_line(text)] {
        assert!(!out.contains("hunter2"), "{out:?}");
    }
    assert_eq!(masked_prompt("hunter2 -passwd = ,"), REDACTED);
}

/// In free text, a key after a password option is read as a key.
#[test]
fn a_key_after_a_password_option_is_read() {
    for text in [
        "--password password = hunter2",
        "Use --password password = hunter2 here",
        "--password password: hunter2",
    ] {
        assert_eq!(masked_prompt(text), REDACTED, "{text}");
    }
}

/// A document glued to a word is read in its run and apart, and a value
/// either reading masks is masked: a quote or a value opened before it reads
/// on after it, an option after it starts.
#[test]
fn a_glued_document_is_read_both_ways() {
    for (text, want) in [
        (
            "password=:{\"password\": \"1\"}hunter2",
            "password=***REDACTED***",
        ),
        (
            "password =&{\"password\":\"1\"}'hunter2",
            "password =***REDACTED***'***REDACTED***",
        ),
        (
            "e \"name: x {\"password\": \"1\"}--password 'shunter2",
            "e \"name: x {\"password\": \"***REDACTED***\"}--password '***REDACTED***",
        ),
    ] {
        assert_eq!(audited(text), want, "{text}");
        assert_eq!(
            crate::core::redact::redact_stored_text(text),
            want,
            "{text}"
        );
    }
    let text = "password=\u{E000}{\"password\": \"1\"}'\"password='s\"\nhunter2";
    for out in [audited(text), crate::core::redact::redact_stored_text(text)] {
        let stand_in = |c: char| ('\u{F0000}'..='\u{FFFFD}').contains(&c);
        assert!(
            !out.contains("hunter2") && !out.contains(stand_in),
            "{out:?}"
        );
    }
}

#[test]
fn the_round_27_readers_stay_linear() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let stored_text = |text: &str| {
        crate::core::redact::redact_stored_text(text);
    };
    for (label, make, size) in [
        (
            "glued documents",
            &(|n: usize| "x{\"password\": \"1\"}'a ".repeat(n)) as &dyn Fn(usize) -> String,
            300,
        ),
        (
            "ambiguous masks",
            &|n| {
                format!(
                    "password=\u{E000}{{\"a\": 1}}{}",
                    "'\"password='s\"\n".repeat(n)
                )
            },
            300,
        ),
        (
            "quoted value over keys",
            &|n| {
                format!(
                    "- name: DB_PASSWORD\n  value: \"a\n{}",
                    "    b: c\n".repeat(n)
                )
            },
            2_000,
        ),
        (
            "tab lines",
            &|n| format!("- name: DB_PASSWORD\n  value:\n{}", "\thunter2\n".repeat(n)),
            2_000,
        ),
        (
            "spaced separators",
            &|n| "-password = : = ".repeat(n),
            1_000,
        ),
    ] {
        assert_linear(&format!("{label}: audit"), make, size, &audit);
        assert_linear(&format!("{label}: stored"), make, size, &stored_text);
    }
}

// ── Round 28 ───────────────────────────────────────────

/// A quote closes a shell word only when that word opens it, and only when
/// no bare word follows: a lifetime or a possessive before it opens nothing.
#[test]
fn a_quote_closes_only_the_word_it_opens() {
    for text in [
        "let x: &'a str = \"\"; password=' CorrectHorseBattery",
        "the users' file; password=' CorrectHorseBattery",
    ] {
        assert!(!audited(text).contains("CorrectHorseBattery"), "{text}");
        assert!(!stored(text).contains("CorrectHorseBattery"), "{text}");
        assert_eq!(masked_prompt(text), REDACTED, "{text}");
    }
    // An option after it is a value too when no word opened the quote.
    for text in [
        "the users' file; password=' -s3cretvalue",
        "let x: &'a str = \"\"; password=' -s3cretvalue",
    ] {
        assert!(!audited(text).contains("s3cretvalue"), "{text}");
        assert!(!stored(text).contains("s3cretvalue"), "{text}");
    }
    let text = "curl -d 'a=1&password=' CorrectHorseBattery https://x.test";
    assert_eq!(audited(text), "curl -d 'a=1&password='***REDACTED***");
    // The baseline masks what follows such a quote: the union keeps that.
    let text = "curl -d 'a=1&password=' https://x.test && echo ok";
    assert_eq!(audited(text), "curl -d 'a=1&password='***REDACTED***");
}

/// A text with characters of several bytes is aligned on its masks without
/// cutting one: no panic, every secret masked.
#[test]
fn masks_are_aligned_between_characters() {
    for wide in ["🎉", "𝄞", "日本", "é"] {
        let text = format!(
            "password=hunter2 token=abc123def456 x{wide}y https://user:hunter2@db.example.com/{wide}"
        );
        let out = crate::core::redact::redact_stored_text(&text);
        assert!(
            !out.contains("hunter2") && !out.contains("abc123def456"),
            "{out}"
        );
    }
}

/// The line values a changed document's line gives hide no option from the
/// reading of the text after it.
#[test]
fn a_line_value_hides_no_option_after_a_document() {
    let text = "https://x.test/?token=zz-sec-9{\"password\":\"1\"}--password hunter2";
    for out in [audited(text), stored(text)] {
        assert!(
            !out.contains("hunter2") && !out.contains("zz-sec-9"),
            "{out}"
        );
    }
}

/// A prose word after a password option is set apart only for the option
/// rule: a secret's own shape around it still masks the field.
#[test]
fn a_prose_password_word_hides_no_key() {
    for text in [
        concat!(
            "Use --password\n-----BEGIN RSA PRIVATE ",
            "KEY-----\nMIIEowIBAAKCAQEA1234567890abcdefghij\n-----END RSA PRIVATE ",
            "KEY-----\n"
        ),
        concat!(
            "Use --password -----BEGIN OPENSSH PRIVATE ",
            "KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU1234567890\n-----END OPENSSH PRIVATE ",
            "KEY-----"
        ),
    ] {
        assert_eq!(masked_prompt(text), REDACTED, "{text}");
    }
    let text = "Run mysqldump with --password never inline";
    assert_eq!(masked_prompt(text), text);
}

#[test]
fn the_round_28_readers_stay_linear() {
    let audit = |text: &str| {
        crate::core::redact::redact_for_audit_artifact(text);
    };
    let stored_text = |text: &str| {
        crate::core::redact::redact_stored_text(text);
    };
    for (label, make, size) in [
        (
            "closing quotes",
            &(|n: usize| "x 'a&password=' -v ".repeat(n)) as &dyn Fn(usize) -> String,
            1_000,
        ),
        (
            "unopened quotes",
            &|n| format!("{}y", "&'a password=' ".repeat(n)),
            1_000,
        ),
        (
            "documents after line values",
            &|n| "?token=a{\"password\":\"1\"}--password b ".repeat(n),
            300,
        ),
        ("wide characters", &|n| "x🎉 password=a ".repeat(n), 1_000),
    ] {
        assert_linear(&format!("{label}: audit"), make, size, &audit);
        assert_linear(&format!("{label}: stored"), make, size, &stored_text);
    }
    let prompt = |text: &str| {
        masked_prompt(text);
    };
    assert_linear(
        "prose words: prompt",
        &|n| "Use --password never then ".repeat(n),
        300,
        &prompt,
    );
}

// ── Round 29 ───────────────────────────────────────────

/// Every surface masks at least what the baseline readers mask
/// ([`crate::core::baseline`]): no word they take out of a text shows on it,
/// and an export field they replace is replaced.
mod baseline_union {
    use super::*;
    use proptest::prelude::*;

    const FRAGMENTS: &[&str] = &[
        "password=",
        "password = ",
        "token: ",
        "api_key=",
        "\"api_key\": \"",
        "\"password\":\"1\"",
        "--password ",
        "--password=",
        "-p",
        " -u admin:",
        "mysql ",
        "curl -d ",
        "'a=1&password='",
        "hunter2Secret",
        "S3cr3tVal-99",
        "p@ss",
        "ab!cd@ef",
        "a$b$c$d",
        "secret123",
        "secret1234",
        " and ",
        concat!("g", "hp_abcdefghijklmnopqrstuvwxyz0123456789"),
        concat!("xo", "xb-1234567890-abcdefghijklmnop"),
        "https://user:hunter3pw@db.example.com/",
        "- name: DB_PASSWORD\n  value: ",
        "{'Name': 'DB_PASSWORD', 'Value': '",
        "{",
        "}",
        "[",
        "]",
        "'",
        "\"",
        " ",
        "\n",
        "\t",
        "=",
        ":",
        ",",
        ";",
        "&&",
        "|",
        ")",
        "(",
        "&'a ",
        "users' ",
        "é",
        "🎉",
        "日本",
        "x",
        "Use ",
        "\u{E000}",
    ];

    fn kept(input: &str, based: &str, head: &str) -> Vec<String> {
        let words = |text: &str| -> HashSet<String> {
            text.split(|c: char| !(c.is_alphanumeric() || "-_.+/~".contains(c)))
                .filter(|part| part.chars().count() >= 4)
                .map(str::to_owned)
                .collect()
        };
        let (input, based, head) = (words(input), words(based), words(head));
        input
            .difference(&based)
            .filter(|word| head.contains(*word))
            .cloned()
            .collect()
    }

    /// What the baseline masks in `input` and `head` shows: each run of four
    /// bytes (or the whole span, when shorter) of a span it masked that shows
    /// more often in `head` than in `based`, so a short secret, one repeated
    /// elsewhere or one partly masked counts. Unaligned, by words.
    fn kept_spans(input: &str, based: &str, head: &str) -> Vec<String> {
        let Some(spans) = crate::core::redact::masked_spans(input, based) else {
            return kept(input, based, head);
        };
        let plain = |text: &str| text.replace(crate::core::redact::VALUE_MASK, "\0");
        let (based, head) = (plain(based), plain(head));
        let kept: BTreeSet<&str> = spans
            .into_iter()
            .map(|span| &input[span])
            .filter(|text| !text.is_empty() && !text.contains('\0'))
            .flat_map(|text| {
                let starts: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
                let width = starts.len().min(4);
                (0..=starts.len() - width).map(move |first| {
                    let end = starts.get(first + width).copied().unwrap_or(text.len());
                    &text[starts[first]..end]
                })
            })
            .filter(|text| head.matches(text).count() > based.matches(text).count())
            .collect();
        kept.into_iter().map(str::to_owned).collect()
    }

    fn step_field(text: &str, prompt: bool, base: bool) -> String {
        let mut step = WorkflowStep {
            name: "hook".into(),
            ..WorkflowStep::default()
        };
        if prompt {
            step.prompt_template = text.into();
        } else {
            step.exec_setup_command = Some(text.into());
        }
        let mut workflow = workflow_of("wf", "n", std::iter::once(&step));
        if base {
            let mut found = vec![];
            let _ =
                crate::core::baseline::export_secrets::redact_workflow(&mut workflow, &mut found);
        } else {
            let mut found = vec![];
            let _ = redact_workflow(&mut workflow, &mut found);
        }
        let step = workflow.steps.remove(0);
        if prompt {
            step.prompt_template
        } else {
            step.exec_setup_command.unwrap_or_default()
        }
    }

    /// Whether `input` breaks the guarantee on a surface, and how.
    pub(super) fn broken(input: &str) -> Vec<String> {
        use crate::core::baseline::redact as base;
        let mut broken = Vec::new();
        for (surface, based, head) in [
            (
                "audit",
                base::redact_for_audit_artifact(input).0,
                crate::core::redact::redact_for_audit_artifact(input).0,
            ),
            (
                "stored",
                base::redact_stored_text(input),
                crate::core::redact::redact_stored_text(input),
            ),
            (
                "agent",
                base::redact_agent_output(input),
                crate::core::redact::redact_agent_output(input),
            ),
        ] {
            for word in kept_spans(input, &based, &head) {
                broken.push(format!("{surface} keeps {word:?} of {input:?}: {head:?}"));
            }
        }
        for (surface, prompt) in [("prompt", true), ("exec", false)] {
            if step_field(input, prompt, true) == REDACTED
                && step_field(input, prompt, false) != REDACTED
            {
                broken.push(format!("{surface} keeps {input:?}"));
            }
        }
        broken
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn no_surface_masks_less_than_the_baseline(
            parts in proptest::collection::vec(proptest::sample::select(FRAGMENTS), 0..14)
        ) {
            let input = parts.concat();
            let broken = broken(&input);
            prop_assert!(broken.is_empty(), "{}", broken.join("\n"));
        }
    }

    /// The reviewed inputs where these readers alone kept a secret the
    /// baseline masks.
    #[test]
    fn the_reviewed_inputs_mask_what_the_baseline_masks() {
        let broken: Vec<String> = REVIEWED.iter().flat_map(|(text, _)| broken(text)).collect();
        assert!(broken.is_empty(), "{}", broken.join("\n"));
    }

    /// Prose password words and the audit's masks are matched in one pass, at
    /// a size where a pass per word would show.
    #[test]
    fn prose_words_are_matched_in_one_pass() {
        let line = "Use --password never here.\n";
        assert!(!masks_beyond_prose_words(line));
        assert!(masks_beyond_prose_words(
            "Use --password never here. token=S3cr3tVal-99\n"
        ));
        let ranges =
            |n: usize| -> Vec<Range<usize>> { (0..n).map(|i| 10 * i..10 * i + 5).collect() };
        assert_linear(
            "prose words against masks",
            &|n| "x".repeat(n),
            20_000,
            &|text| {
                let words = ranges(text.len());
                assert!(!outside_words(&words, &words));
            },
        );
    }

    /// The export's union walks each field once, however deep or wide the
    /// item, and lists each field found once in time proportional to them.
    #[test]
    fn the_export_union_takes_linear_time() {
        let nested = |depth: usize, leaf: &str| {
            let mut value = json!(leaf);
            for _ in 0..depth {
                value = Value::Array(vec![value]);
            }
            value
        };
        let mut deep = nested(3, "b");
        unite_fields(&nested(3, "a"), &mut deep, &nested(3, "c"));
        assert_eq!(deep, nested(3, REDACTED));
        // A walk as deep as the item is nested: room for it on the stack.
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                assert_linear("deep nesting", &|n| "x".repeat(n), 1_000, &|text| {
                    let (original, based) = (nested(text.len(), "a"), nested(text.len(), "c"));
                    let mut value = nested(text.len(), "b");
                    unite_fields(&original, &mut value, &based);
                    // Freed one level at a time: a deep value dropped at once
                    // recurses as deep as it is nested.
                    for mut value in [original, value, based] {
                        while let Value::Array(mut items) = value {
                            value = items.pop().unwrap_or_default();
                        }
                    }
                });
            })
            .unwrap()
            .join()
            .unwrap();
        let wide = |n: usize, leaf: &str| -> Value {
            Value::Object((0..n).map(|i| (format!("k{i}"), json!(leaf))).collect())
        };
        assert_linear("many fields", &|n| "x".repeat(n), 5_000, &|text| {
            let mut value = wide(text.len(), "b");
            unite_fields(&wide(text.len(), "a"), &mut value, &wide(text.len(), "c"));
        });
        let fields = |n: usize, at: &str| -> Vec<RedactedField> {
            (0..n)
                .map(|i| RedactedField {
                    kind: "workflow_step".into(),
                    resource_id: "wf".into(),
                    name: "n".into(),
                    field: format!("{at}.{i}"),
                    keep: None,
                    keep_refused: None,
                    place: None,
                })
                .collect()
        };
        assert_linear("many fields found", &|n| "x".repeat(n), 2_000, &|text| {
            let mut found = fields(text.len(), "a");
            let base_found = fields(text.len(), "b")
                .into_iter()
                .map(
                    |field| crate::core::baseline::export_secrets::RedactedField {
                        kind: field.kind,
                        resource_id: field.resource_id,
                        name: field.name,
                        field: field.field,
                    },
                )
                .collect();
            join_found(&mut found, 0, base_found);
            assert_eq!(found.len(), 2 * text.len());
        });
    }

    /// A key longer than the baseline's leaf paths, over a secret, is masked.
    #[test]
    fn a_long_key_over_a_secret_is_masked() {
        let key = format!("{}password", "k".repeat(292));
        assert_eq!(key.len(), 300);
        let text = format!("{{\"{key}\": \"hunter2Secret\"}}");
        for out in [
            audited(&text),
            crate::core::redact::redact_stored_text(&text),
            stored(&text),
        ] {
            assert!(!out.contains("hunter2Secret"), "{out}");
        }
    }
}

/// KT-2343 — the readers the plugin masker shares with the export.
mod launch_readers {
    use super::*;

    fn list(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn the_argv_reader_names_each_argument_the_export_masks() {
        let login = list(&["login", "-p", "mysecretpassword", "registry.example.com"]);
        assert_eq!(
            secret_argv_positions(Some("docker"), &login),
            vec![false, false, true, false]
        );
        let flag = list(&["--api-key", "supersecretkey", "--verbose"]);
        assert_eq!(
            secret_argv_positions(Some("npx"), &flag),
            vec![false, true, false]
        );
        assert!(secret_argv_positions(None, &[]).is_empty());
    }

    #[test]
    fn the_command_reader_finds_a_secret_handed_to_an_option() {
        assert!(secret_command("server --api-key supersecretkey"));
        assert!(!secret_command("npx"));
    }

    #[test]
    fn a_launch_name_is_read_wider_than_the_export() {
        for name in [
            "--api-key",
            "DB_PASS",
            "X-Auth",
            "Cookie",
            "accessKey",
            "--token-file",
            "--bearer",
            "CREDENTIAL",
        ] {
            assert!(launch_secret_name(name), "{name}");
        }
        for name in [
            "--verbose",
            "--port",
            "-e",
            "--from",
            "--browser",
            "-y",
            "--tools",
        ] {
            assert!(!launch_secret_name(name), "{name}");
        }
    }

    /// Names the export calls ordinary, read as the import preview read them.
    #[test]
    fn a_launch_name_holding_a_preview_word_names_a_secret() {
        for name in ["--auth-type", "TOKEN_TTL"] {
            assert!(!secret_name(name), "{name}");
            assert!(launch_secret_name(name), "{name}");
        }
    }

    #[test]
    fn a_launch_name_ending_in_key_or_pass_names_a_secret() {
        for name in ["--key", "SESSION_KEY", "DBPASS", "--db-pw"] {
            assert!(!secret_name(name), "{name}");
            assert!(launch_secret_name(name), "{name}");
        }
    }
}
