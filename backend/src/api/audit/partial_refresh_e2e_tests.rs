//! KT-1207 — a stale-sections refresh that re-verifies a section without
//! rewriting it completes, an interrupted one keeps what it did, and a human
//! can acknowledge a stale section without any agent.
use super::*;

const AGENTS: &str = "docs/AGENTS.md";

/// Sections judged by their checksum mapping, as on a project whose citations
/// were never recorded: `README.md` feeds the `docs/AGENTS.md` mapping.
fn checksum_drift_on_agents(project: &Path) {
    std::fs::remove_file(crate::core::citation_drift::citations_path(project)).unwrap();
    std::fs::write(project.join("README.md"), "# Fixture\n\nA new paragraph.\n").unwrap();
    assert!(stale(project).contains(&AGENTS.to_string()));
}

fn stale(project: &Path) -> Vec<String> {
    crate::core::checksums::check_drift(project)
        .stale_sections
        .into_iter()
        .map(|s| s.ai_file)
        .collect()
}

/// The doc's baseline mapping matches its sources as they are now.
fn mapping_is_current(project: &Path, doc: &str) -> bool {
    let file = crate::core::checksums::read_checksums_file_strict(project)
        .unwrap()
        .expect("baseline");
    let mapping = file
        .mappings
        .iter()
        .find(|m| m.ai_file == doc)
        .expect("mapped");
    let patterns: Vec<&str> = mapping.sources.iter().map(String::as_str).collect();
    mapping.checksums == crate::core::checksums::compute_step_checksums(project, &patterns)
}

fn validated_at(project: &Path) -> Option<String> {
    crate::core::kronn_state::read(project).and_then(|s| s.validated_at)
}

async fn run_of(state: &AppState, done: &Value) -> crate::models::AuditRun {
    persisted(state, done["audit_run_id"].as_str().unwrap())
        .await
        .0
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_section_re_verified_unchanged_completes_and_gives_the_validation_back() {
    let fx = Validated::new(|_| {}).await;
    let before = validated_at(fx.project()).expect("validated");
    checksum_drift_on_agents(fx.project());

    arm(fx.h.tools.path(), "noop", &[AGENTS]);
    let body = fx.partial(vec![fx.step_of(AGENTS) as usize]).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(done["status"], "no_change", "{body}");
    assert_eq!(done["discussion_id"], Value::Null, "{body}");
    let run = run_of(&fx.h.state, &done).await;
    assert_eq!(run.status, "Completed");
    assert!(run.validation_discussion_id.is_none());
    // Re-verified: the section is fresh and the validation is back as it was.
    assert!(mapping_is_current(fx.project(), AGENTS));
    assert!(!stale(fx.project()).contains(&AGENTS.to_string()));
    assert_eq!(validated_at(fx.project()), Some(before));
    assert_eq!(fx.audit_status(), crate::models::AiAuditStatus::Validated);
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn an_unchanged_target_cannot_restore_validation_after_another_doc_changed() {
    let fx = Validated::new(|_| {}).await;
    checksum_drift_on_agents(fx.project());
    arm(fx.h.tools.path(), "noop", &[AGENTS]);
    std::fs::write(
        fx.h.tools.path().join("undo"),
        format!(
            "printf '\\nAgent changed another document.\\n' >> '{}'\n",
            fx.project().join(RULES).display()
        ),
    )
    .unwrap();
    let body = fx.partial(vec![fx.step_of(AGENTS) as usize]).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert!(validated_at(fx.project()).is_none(), "{body}");
    assert!(
        done["discussion_id"].is_string(),
        "changed docs require validation: {body}"
    );
    let provenance = crate::core::doc_provenance::report(fx.project(), false).unwrap();
    assert!(provenance
        .docs
        .iter()
        .any(|d| d.doc == RULES
            && d.state == crate::core::doc_provenance::ProvenanceState::ToReconfirm));
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_reverified_unchanged_section_refreshes_its_citation_fingerprints() {
    let fx = Validated::new(|_| {}).await;
    let validated_before = validated_at(fx.project()).expect("validated");
    fx.edit_source(|lines| lines[2] = "fn renamed_error_mapper() {}".into());
    assert!(stale(fx.project()).contains(&RULES.to_string()));
    let doc_before = std::fs::read(fx.project().join(RULES)).unwrap();

    arm(fx.h.tools.path(), "noop", &[RULES]);
    let body = fx.partial(vec![fx.step_of(RULES) as usize]).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(done["status"], "no_change", "{body}");
    assert_eq!(run_of(&fx.h.state, &done).await.status, "Completed");
    assert!(done["discussion_id"].is_null(), "{body}");
    assert!(!stale(fx.project()).contains(&RULES.to_string()));
    assert_eq!(std::fs::read(fx.project().join(RULES)).unwrap(), doc_before);
    assert_eq!(validated_at(fx.project()), Some(validated_before));
    assert_eq!(
        fx.sources_state(),
        crate::core::citation_drift::SourcesState::Clean
    );
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn an_unvalidated_project_re_verified_unchanged_can_be_validated() {
    let fx = Audited::new().await;
    checksum_drift_on_agents(fx.project.path());
    assert!(validated_at(fx.project.path()).is_none());

    // Partial runs also require unresolved templates to be settled before
    // human validation, even when their selected target was unchanged.
    settle_on_validation(fx.tools.path());
    arm(fx.tools.path(), "noop", &[AGENTS]);
    let response = crate::api::audit::drift::partial_audit(
        axum::extract::State(fx.state.clone()),
        axum::extract::Path(PROJECT_ID.to_string()),
        axum::Json(crate::models::PartialAuditRequest {
            model: None,
            agent: AgentType::ClaudeCode,
            connection_id: None,
            tier: None,
            steps: vec![fx.step_of(AGENTS) as usize],
            accept_unverified_agents: None,
        }),
    )
    .await
    .into_response();
    let body = sse_body(response).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(done["status"], "no_change", "{body}");
    let (run, _, prompt) = persisted(&fx.state, done["audit_run_id"].as_str().unwrap()).await;
    assert_eq!(run.status, "Completed");
    assert_eq!(
        run.validation_discussion_id.as_deref(),
        done["discussion_id"].as_str()
    );
    let prompt = prompt.expect("a scoped validation discussion");
    assert!(prompt.contains(&format!("`{AGENTS}`")), "{prompt}");
    assert!(!stale(fx.project.path()).contains(&AGENTS.to_string()));

    // The validate gate no longer refuses: the latest run is Completed.
    validation_settled(&fx.state, &done).await;
    let validated = fx.validate().await;
    assert!(validated.success, "{:?}", validated.error);
    assert!(validated_at(fx.project.path()).is_some());
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_refresh_stopped_before_any_write_gives_the_validation_back() {
    let fx = Validated::new(|_| {}).await;
    let before = validated_at(fx.project()).expect("validated");
    // A tree the baseline did not record, or the refresh would end `unchanged`
    // without ever starting the agent that is stopped here (KT-1357).
    std::fs::write(
        fx.project().join("README.md"),
        "# Fixture\n\nA new paragraph.\n",
    )
    .unwrap();
    arm(fx.h.tools.path(), "noop", &[GLOSSARY]);
    let body = fx
        .stopped_during_step(fx.partial(vec![fx.step_of(GLOSSARY) as usize]))
        .await;
    assert_eq!(sse_events(&body, "cancelled").len(), 1, "{body}");
    assert_eq!(validated_at(fx.project()), Some(before));
    assert_eq!(fx.audit_status(), crate::models::AiAuditStatus::Validated);
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn an_interrupted_refresh_merges_its_done_steps_and_opens_their_validation() {
    let fx = Validated::new(|_| {}).await;
    checksum_drift_on_agents(fx.project());
    let (agents_step, glossary_step) = (fx.step_of(AGENTS), fx.step_of(GLOSSARY));

    arm(fx.h.tools.path(), "fill", &[AGENTS, GLOSSARY]);
    fail_steps(fx.h.tools.path(), &[2]);
    let body = fx
        .partial(vec![agents_step as usize, glossary_step as usize])
        .await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(done["status"], "interrupted", "{body}");
    assert_eq!(done["succeeded_steps"], json!([agents_step]), "{body}");
    assert_eq!(done["failed_steps"], json!([glossary_step]), "{body}");
    let disc = done["discussion_id"].as_str().expect("a scoped validation");

    let (run, _, prompt) = persisted(&fx.h.state, done["audit_run_id"].as_str().unwrap()).await;
    assert_eq!(run.status, "Interrupted");
    assert_eq!(run.validation_discussion_id.as_deref(), Some(disc));
    let prompt = prompt.unwrap();
    let total = fx.chain.len();
    assert!(
        prompt.contains(&format!("- {glossary_step}/{total} — `{GLOSSARY}`")),
        "the failed section is named out of scope: {prompt}"
    );
    assert!(prompt.contains(&format!("`{AGENTS}`")), "{prompt}");
    // The done step's baseline is merged; the run still cannot be validated.
    assert!(mapping_is_current(fx.project(), AGENTS));
    assert!(!stale(fx.project()).contains(&AGENTS.to_string()));
    validation_settled(&fx.h.state, &done).await;
    let refused = fx.validate().await;
    assert!(!refused.success);
    assert!(
        refused
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Interrupted"),
        "{:?}",
        refused.error
    );
}

async fn acknowledge(
    fx: &Validated,
    sections: &[&str],
    agent: bool,
) -> crate::models::ApiResponse<crate::models::DriftCheckResponse> {
    let bridge = agent.then(|| {
        axum::Extension(crate::core::bridge_token::BridgeCaller {
            token_id: "t".into(),
            project: Some(PROJECT_ID.into()),
            own_discussions: vec![],
            own_run: None,
            agent: None,
            room_agent_of: Vec::new(),
            own_execution: None,
            own_sessions: Vec::new(),
            full_access: false,
        })
    });
    crate::api::audit::acknowledge_drift(
        axum::extract::State(fx.h.state.clone()),
        axum::extract::Path(PROJECT_ID.to_string()),
        bridge,
        None,
        axum::Json(crate::models::AcknowledgeDriftRequest {
            sections: sections.iter().map(|s| s.to_string()).collect(),
            shown_paths: Vec::new(),
        }),
    )
    .await
    .0
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn verified_unchanged_freshens_a_checksum_section_for_a_human_only() {
    let fx = Validated::new(|_| {}).await;
    checksum_drift_on_agents(fx.project());
    let docs_before = docs_snapshot(fx.project());
    let manifest = || std::fs::read(fx.project().join("docs/checksums.json")).unwrap();
    let manifest_before = manifest();

    // Never an agent's decision, and never while an audit holds the lease.
    let refused = acknowledge(&fx, &[AGENTS], true).await;
    assert!(!refused.success);
    assert!(
        crate::core::bridge_token::route_for("POST", "/api/projects/{id}/drift/acknowledge")
            .is_none()
    );
    assert!(fx
        .h
        .state
        .audit_tracker
        .lock()
        .unwrap()
        .try_acquire_lease(PROJECT_ID));
    let refused = acknowledge(&fx, &[AGENTS], false).await;
    assert!(!refused.success);
    fx.h.state
        .audit_tracker
        .lock()
        .unwrap()
        .release_lease(PROJECT_ID);
    let refused = acknowledge(&fx, &["docs/not-a-section.md"], false).await;
    assert!(!refused.success);
    assert_eq!(manifest(), manifest_before);

    let acknowledged = acknowledge(&fx, &[AGENTS], false).await;
    assert!(acknowledged.success, "{:?}", acknowledged.error);
    let drift = acknowledged.data.unwrap();
    assert!(drift.stale_sections.iter().all(|s| s.ai_file != AGENTS));
    assert!(!stale(fx.project()).contains(&AGENTS.to_string()));
    // No doc is created or removed. The `.json` sidecars may appear: the
    // acknowledgement records the doc's fingerprints (KT-1168), the docs
    // themselves are compared byte for byte below.
    let docs_of = |snapshot: &std::collections::BTreeMap<String, Vec<u8>>| {
        snapshot.keys().filter(|p| !p.ends_with(".json")).count()
    };
    assert_eq!(docs_of(&docs_snapshot(fx.project())), docs_of(&docs_before));
    for (path, bytes) in &docs_before {
        if path != "docs/checksums.json" && !path.ends_with(".json") {
            assert_eq!(docs_snapshot(fx.project()).get(path), Some(bytes), "{path}");
        }
    }
    // The lease is released once the acknowledgement is written.
    assert!(fx
        .h
        .state
        .audit_tracker
        .lock()
        .unwrap()
        .try_acquire_lease(PROJECT_ID));
    fx.h.state
        .audit_tracker
        .lock()
        .unwrap()
        .release_lease(PROJECT_ID);
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn verified_unchanged_also_settles_a_section_judged_by_its_citations() {
    let fx = Validated::new(|_| {}).await;
    fx.edit_source(|lines| lines[2] = "fn renamed_error_mapper() {}".into());
    assert!(stale(fx.project()).contains(&RULES.to_string()));
    let before = std::fs::read(fx.project().join(RULES)).unwrap();

    let acknowledged = acknowledge(&fx, &[RULES], false).await;
    assert!(acknowledged.success, "{:?}", acknowledged.error);
    assert!(!stale(fx.project()).contains(&RULES.to_string()));
    assert_eq!(std::fs::read(fx.project().join(RULES)).unwrap(), before);
    assert_eq!(
        fx.record_of(RULES).reason,
        crate::core::citation_drift::RecordReason::Acknowledged
    );
}

#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn acknowledging_drift_refuses_with_docs_busy_and_settles_nothing() {
    let fx = Validated::new(|_| {}).await;
    checksum_drift_on_agents(fx.project());
    let docs_before = docs_snapshot(fx.project());
    let lease = crate::api::audit::docs_write::DocsWriteLease::try_acquire(&fx.h.state, PROJECT_ID)
        .unwrap();
    let refused = acknowledge(&fx, &[AGENTS], false).await;
    assert!(!refused.success, "{refused:?}");
    assert_eq!(
        refused.error.as_deref(),
        Some(crate::api::audit::docs_write::DOCS_BUSY)
    );
    assert_eq!(
        docs_snapshot(fx.project()),
        docs_before,
        "a refused acknowledgement wrote docs"
    );
    assert!(stale(fx.project()).contains(&AGENTS.to_string()));
    // The refusal came from the lease alone: released, the same call settles it.
    drop(lease);
    let acknowledged = acknowledge(&fx, &[AGENTS], false).await;
    assert!(acknowledged.success, "{:?}", acknowledged.error);
    assert!(!stale(fx.project()).contains(&AGENTS.to_string()));
}

async fn operate_as(state: &AppState, pseudo: &str) {
    state.config.write().await.server.pseudo = Some(pseudo.to_string());
}

/// The opener recorded on the run `done` announces.
async fn opener_of(state: &AppState, done: &Value) -> Option<String> {
    let run_id = done["audit_run_id"].as_str().unwrap().to_string();
    state
        .db
        .with_conn(move |conn| crate::db::audit_validation::record(conn, &run_id))
        .await
        .unwrap()
        .started_by
}

async fn shown_validation(state: &AppState) -> crate::api::audit::run::AuditTimelineValidation {
    crate::api::audit::run::audit_timeline(
        axum::extract::State(state.clone()),
        axum::extract::Path(PROJECT_ID.to_string()),
    )
    .await
    .0
    .data
    .expect("timeline")
    .latest_validation
    .expect("a validation on the latest run")
}

async fn validate_as(state: &AppState, pseudo: &str) {
    operate_as(state, pseudo).await;
    let validated = crate::api::audit::validate_audit(
        axum::extract::State(state.clone()),
        axum::extract::Path(PROJECT_ID.to_string()),
    )
    .await
    .0;
    assert!(validated.success, "{:?}", validated.error);
}

/// KT-1122 — who opened a validation is recorded by the REAL launches, not by
/// a direct write: a Full audit and a partial refresh, each launched under one
/// operator pseudo and validated under another, leave that pair on the run, in
/// the timeline and in `docs/.kronn.json`.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn full_and_partial_launches_record_who_opened_and_who_validated() {
    let h = harness().await;
    let (state, project) = (&h.state, h.project.path());
    let chain: Vec<&'static str> =
        crate::api::audit::assemble_chained_steps(crate::models::AuditKind::Full)
            .iter()
            .map(|s| s.target_file)
            .collect();
    settle_on_validation(h.tools.path());

    // ── Full launch, by the first operator ──
    operate_as(state, "Launcher-Full").await;
    arm(h.tools.path(), "fill", &chain);
    let body = run_full(state, None).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(done["status"], "complete", "{body}");
    assert!(
        done["discussion_id"].is_string(),
        "a validation opens: {body}"
    );
    validation_settled(state, &done).await;
    assert_eq!(
        opener_of(state, &done).await.as_deref(),
        Some("Launcher-Full"),
        "{body}"
    );
    let shown = shown_validation(state).await;
    assert_eq!(shown.started_by.as_deref(), Some("Launcher-Full"));
    assert_eq!(shown.validated_by, None);

    validate_as(state, "Validator-Full").await;
    let file = crate::core::kronn_state::read(project).expect(".kronn.json written");
    assert_eq!(file.validation_started_by.as_deref(), Some("Launcher-Full"));
    assert_eq!(file.validated_by.as_deref(), Some("Validator-Full"));
    let shown = shown_validation(state).await;
    assert_eq!(shown.started_by.as_deref(), Some("Launcher-Full"));
    assert_eq!(shown.validated_by.as_deref(), Some("Validator-Full"));

    // ── Partial launch, by another operator, on a stale section ──
    checksum_drift_on_agents(project);
    operate_as(state, "Launcher-Partial").await;
    arm(h.tools.path(), "fill", &[AGENTS]);
    let step = chain.iter().position(|t| *t == AGENTS).unwrap() + 1;
    let response = crate::api::audit::drift::partial_audit(
        axum::extract::State(state.clone()),
        axum::extract::Path(PROJECT_ID.to_string()),
        axum::Json(crate::models::PartialAuditRequest {
            model: None,
            agent: AgentType::ClaudeCode,
            connection_id: None,
            tier: None,
            steps: vec![step],
            accept_unverified_agents: None,
        }),
    )
    .await
    .into_response();
    let body = sse_body(response).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert!(
        done["discussion_id"].is_string(),
        "a scoped validation: {body}"
    );
    validation_settled(state, &done).await;
    assert_eq!(
        opener_of(state, &done).await.as_deref(),
        Some("Launcher-Partial"),
        "{body}"
    );
    let shown = shown_validation(state).await;
    assert_eq!(
        Some(shown.discussion_id.as_str()),
        done["discussion_id"].as_str()
    );
    assert_eq!(shown.started_by.as_deref(), Some("Launcher-Partial"));
    assert_eq!(shown.validated_by, None, "the new run is not validated yet");

    validate_as(state, "Validator-Partial").await;
    let file = crate::core::kronn_state::read(project).expect(".kronn.json written");
    assert_eq!(
        file.validation_started_by.as_deref(),
        Some("Launcher-Partial")
    );
    assert_eq!(file.validated_by.as_deref(), Some("Validator-Partial"));
    let shown = shown_validation(state).await;
    assert_eq!(shown.started_by.as_deref(), Some("Launcher-Partial"));
    assert_eq!(shown.validated_by.as_deref(), Some("Validator-Partial"));
}

/// KT-1357 — a Node service's second refresh of the glossary rewrote it again: a section
/// built from the whole source tree is `unchanged` while that tree is the one its
/// baseline recorded, with no agent launched, and an agent runs again as soon as
/// the tree differs.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_refresh_of_a_section_whose_source_tree_is_unchanged_launches_no_agent() {
    const GLOSSARY: &str = "docs/glossary.md";
    let fx = Audited::new().await;
    let step = fx.step_of(GLOSSARY) as usize;
    let refresh = || async {
        let response = crate::api::audit::drift::partial_audit(
            axum::extract::State(fx.state.clone()),
            axum::extract::Path(PROJECT_ID.to_string()),
            axum::Json(crate::models::PartialAuditRequest {
                model: None,
                agent: AgentType::ClaudeCode,
                connection_id: None,
                tier: None,
                steps: vec![step],
                accept_unverified_agents: None,
            }),
        )
        .await
        .into_response();
        sse_body(response).await
    };
    let before = std::fs::read(fx.project.path().join(GLOSSARY)).unwrap();

    // A `fill` agent would append a line: it must not even be started.
    arm(fx.tools.path(), "fill", &[GLOSSARY]);
    let body = refresh().await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(done["status"], "no_change", "{body}");
    assert_eq!(done["unchanged_steps"], json!([step]), "{body}");
    assert_eq!(sse_events(&body, "step_unchanged").len(), 1, "{body}");
    let finished = sse_events(&body, "step_done").pop().unwrap();
    assert_eq!(finished["outcome"], "unchanged", "{body}");
    assert_eq!(finished["success"], true, "{body}");
    assert_eq!(launched(fx.tools.path()), 0, "{body}");
    assert_eq!(
        std::fs::read(fx.project.path().join(GLOSSARY)).unwrap(),
        before
    );
    let (_, steps, _) = persisted(&fx.state, done["audit_run_id"].as_str().unwrap()).await;
    let row = steps
        .iter()
        .find(|s| s.step_index as usize == step)
        .unwrap();
    assert!(row.cli_success && row.unchanged, "{row:?}");

    // The tree changed: the baseline no longer describes it, the agent runs.
    std::fs::write(
        fx.project.path().join("README.md"),
        "# Fixture\n\nA new paragraph.\n",
    )
    .unwrap();
    arm(fx.tools.path(), "noop", &[GLOSSARY]);
    let body = refresh().await;
    assert_eq!(launched(fx.tools.path()), 1, "{body}");
}

/// How many step prompts the scripted agent has received since `arm`.
fn launched(tools: &Path) -> u32 {
    std::fs::read_to_string(tools.join("counter"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

// KT-2473 — a template update left raw pages no step targets: the drift
// selection offers the docs entry's step, its refresh fills them, and the
// validation then passes.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_refresh_fills_the_raw_pages_a_template_update_left_and_validates() {
    let fx = Validated::new(|_| {}).await;
    let templates = Path::new(crate::BACKEND_DIR).join("../templates/docs");
    let pages = ["docs/environments.md", "docs/project.md"];
    for page in pages {
        let name = page.trim_start_matches("docs/");
        std::fs::copy(templates.join(name), fx.project().join(page)).unwrap();
    }
    let agents_step = fx.step_of(AGENTS) as usize;
    let offered =
        crate::api::projects::template_reinstall::placeholder_docs(fx.project(), &templates);
    for page in pages {
        let step = offered.iter().find(|d| d.path == page).and_then(|d| d.step);
        assert_eq!(step, Some(agents_step), "{page}: {offered:?}");
    }

    // The validation agent settles nothing: only the refresh can fill them.
    std::fs::remove_file(fx.h.tools.path().join("settle")).unwrap();
    arm(fx.h.tools.path(), "noop", &[AGENTS]);
    let body = fx.partial(vec![agents_step]).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert!(
        done["discussion_id"].is_string(),
        "a scoped validation: {body}"
    );
    for page in pages {
        let content = std::fs::read_to_string(fx.project().join(page)).unwrap();
        assert!(
            !crate::core::anti_halluc::contains_placeholder(&content),
            "{page}: {content}"
        );
    }
    let (_, _, prompt) = persisted(&fx.h.state, done["audit_run_id"].as_str().unwrap()).await;
    let prompt = prompt.expect("the validation prompt");
    assert!(prompt.contains("`docs/environments.md`"), "{prompt}");

    validation_settled(&fx.h.state, &done).await;
    let validated = fx.validate().await;
    assert!(validated.success, "{:?}", validated.error);
}

/// The validation's writable surface: the line of its prompt that lists it.
fn allowlist(prompt: &str) -> &str {
    prompt
        .lines()
        .find(|line| line.contains("allowlist"))
        .expect("the validation prompt names its allowlist")
}

/// A Validated project after a template update replaced `pages` with the raw
/// template, its validation agent settling nothing.
async fn template_update_left_raw(pages: &[&str]) -> Validated {
    let fx = Validated::new(|_| {}).await;
    let templates = Path::new(crate::BACKEND_DIR).join("../templates/docs");
    for page in pages {
        let name = page.trim_start_matches("docs/");
        std::fs::copy(templates.join(name), fx.project().join(page)).unwrap();
    }
    std::fs::remove_file(fx.h.tools.path().join("settle")).unwrap();
    fx
}

// KT-2473 — a project.md its owner took over (marker removed, a slot left raw)
// is neither rendered nor handed to the agent, and the run says why.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_project_page_its_owner_took_over_is_left_as_is_and_named() {
    let fx = template_update_left_raw(&["docs/environments.md", "docs/project.md"]).await;
    let page = fx.project().join("docs/project.md");
    let raw = std::fs::read_to_string(&page).unwrap();
    let owned = raw.split_once('\n').unwrap().1.to_string();
    std::fs::write(&page, &owned).unwrap();

    arm(fx.h.tools.path(), "noop", &[AGENTS]);
    let body = fx.partial(vec![fx.step_of(AGENTS) as usize]).await;
    let done = sse_events(&body, "done").pop().expect("terminal done");
    assert_eq!(std::fs::read_to_string(&page).unwrap(), owned, "{body}");
    let (run, _, prompt) = persisted(&fx.h.state, done["audit_run_id"].as_str().unwrap()).await;
    let prompt = prompt.expect("a scoped validation");
    assert!(
        allowlist(&prompt).contains("`docs/environments.md`"),
        "{prompt}"
    );
    assert!(!allowlist(&prompt).contains("docs/project.md"), "{prompt}");
    let notes = run.documentary_notes.unwrap_or_default();
    assert!(
        notes.contains("template_page_kept") && notes.contains("docs/project.md"),
        "{notes}"
    );
}

// KT-2473 — a requested page the step deleted or emptied is not filled: the
// step fails and the page never enters the validation's scope.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_template_page_deleted_or_emptied_by_the_step_is_never_in_scope() {
    for undo in ["rm -f", ": >"] {
        let fx = template_update_left_raw(&["docs/environments.md"]).await;
        let page = fx.project().join("docs/environments.md");
        std::fs::write(
            fx.h.tools.path().join("after"),
            format!("{undo} '{}'\n", page.display()),
        )
        .unwrap();
        arm(fx.h.tools.path(), "noop", &[AGENTS]);
        let agents_step = fx.step_of(AGENTS) as usize;
        let body = fx.partial(vec![agents_step]).await;
        let done = sse_events(&body, "done").pop().expect("terminal done");
        assert_eq!(done["failed_steps"], json!([agents_step]), "{undo}: {body}");
        assert!(body.contains("docs/environments.md"), "{undo}: {body}");
        let (_, _, prompt) = persisted(&fx.h.state, done["audit_run_id"].as_str().unwrap()).await;
        assert!(
            prompt.is_none_or(|p| !allowlist(&p).contains("docs/environments.md")),
            "{undo}: {body}"
        );
    }
}

// KT-2473 — stopped mid-step once the agent changed only the raw page: the
// change stays and the earlier validation does not come back over it.
#[tokio::test]
#[serial_test::serial]
#[serial_test::serial(kronn_templates_env)]
async fn a_refresh_stopped_after_filling_only_a_template_page_keeps_it_unvalidated() {
    let fx = template_update_left_raw(&["docs/environments.md"]).await;
    let page = fx.project().join("docs/environments.md");
    let filled = "# Environments\n\n| prod | Not formalized - ask before assuming. |\n";
    std::fs::write(
        fx.h.tools.path().join("undo"),
        format!(
            "printf '{}' > '{}'\n",
            filled.replace('\n', "\\n"),
            page.display()
        ),
    )
    .unwrap();
    let agents_before = std::fs::read(fx.project().join(AGENTS)).unwrap();
    arm(fx.h.tools.path(), "noop", &[AGENTS]);
    let body = fx
        .stopped_during_step(fx.partial(vec![fx.step_of(AGENTS) as usize]))
        .await;
    assert_eq!(sse_events(&body, "cancelled").len(), 1, "{body}");
    assert_eq!(std::fs::read_to_string(&page).unwrap(), filled);
    assert_eq!(
        std::fs::read(fx.project().join(AGENTS)).unwrap(),
        agents_before
    );
    assert!(validated_at(fx.project()).is_none(), "{body}");
    assert_ne!(fx.audit_status(), crate::models::AiAuditStatus::Validated);
}
