// An audit follows the personal-settings value of the project it audits: the
// launcher hands its project id to every agent it starts (`bind_project` in
// `full.rs`, `drift.rs`; `user_config_project_id` in `agent_launch.rs`), and a
// project saved as "ignore" gets `--setting-sources project,local` in the argv of a
// Claude step while the global value still reads the machine's settings.
//
// The agent is a scripted `claude` put first on PATH, started by Kronn's own
// adapter spawn, that records the arguments it was started with: what the CLI is
// handed, not a flag the test assembled. No socket.
use super::*;
use crate::api::other_projects_fixture::{fresh_state, project_among_others, PROJECT_ID};
use axum::response::IntoResponse;

const IGNORED: &str = "--setting-sources project,local";

/// Puts the project's own value back to "follow the global one" and the global one
/// back to what it was, whatever the test did.
/// Every test that writes the switch carries the `agent_user_config` serial key.
///
/// It also holds the lane snapshot's shared guard while the value is set: a snapshot
/// owner's rebuild replaces every project value (`set_projects`), and an audit lasts
/// long enough (about 90 s for the full one) for one to land in the middle of it. The
/// guard is released after the values are put back.
struct UserConfigValues {
    global_before: bool,
    _snapshot: tokio::sync::RwLockReadGuard<'static, ()>,
}
impl UserConfigValues {
    async fn set(project: Option<bool>) -> Self {
        let _snapshot = crate::core::task_worker_lane_settings::test_guard::shared_async().await;
        let global_before = crate::core::agent_user_config::global_reads();
        crate::core::agent_user_config::set_global(true);
        crate::core::agent_user_config::set_project(PROJECT_ID, project);
        Self {
            global_before,
            _snapshot,
        }
    }
}
impl Drop for UserConfigValues {
    fn drop(&mut self) {
        crate::core::agent_user_config::set_project(PROJECT_ID, None);
        crate::core::agent_user_config::set_global(self.global_before);
    }
}

#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn the_values_guard_puts_the_global_value_back() {
    crate::core::agent_user_config::set_global(false);
    {
        let _values = UserConfigValues::set(Some(false)).await;
        assert!(crate::core::agent_user_config::global_reads());
    }
    let restored = crate::core::agent_user_config::global_reads();
    crate::core::agent_user_config::set_global(true);
    assert!(!restored, "the guard left the global value it set");
}

#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn a_snapshot_rebuild_waits_while_a_test_holds_a_project_value() {
    use crate::core::task_worker_lane_settings::test_guard;
    let values = UserConfigValues::set(Some(false)).await;
    // `rebuild` only runs for a test that owns the snapshot: while the value is held,
    // no one can.
    let owner = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        test_guard::exclusive_async(),
    )
    .await;
    assert!(owner.is_err(), "a rebuild could replace the value held");
    drop(values);
    let owner = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        test_guard::exclusive_async(),
    )
    .await;
    assert!(owner.is_ok(), "the guard was not released with the values");
}

/// A scripted `claude` first on `PATH`, logging the arguments of every start;
/// puts the environment back afterwards, even when the test fails.
struct ScriptedClaudeOnPath {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    log: std::path::PathBuf,
    _bin: tempfile::TempDir,
}

impl ScriptedClaudeOnPath {
    fn install() -> Self {
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("argv.log");
        let script = bin.path().join("claude");
        crate::core::test_mode::write_executable(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$* url=$ANTHROPIC_BASE_URL\" >> '{}'\n{}",
                log.display(),
                crate::acp::test_support::CLAUDE_TURN_WITH_CACHE
            ),
        );
        let saved: Vec<_> = ["PATH", "KRONN_ACP_ADAPTER_CLAUDE", "KRONN_TEMPLATES_DIR"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect();
        let path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
            std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
        ))
        .unwrap();
        crate::core::child_env::set_var("PATH", path);
        crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
        crate::core::child_env::set_var(
            "KRONN_TEMPLATES_DIR",
            Path::new(crate::BACKEND_DIR).join("../templates"),
        );
        Self {
            saved,
            log,
            _bin: bin,
        }
    }

    /// The arguments of every step the scripted `claude` was started for.
    fn step_arguments(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("--session-id"))
            .map(str::to_owned)
            .collect()
    }
}

impl Drop for ScriptedClaudeOnPath {
    fn drop(&mut self) {
        for (name, value) in &self.saved {
            match value {
                Some(value) => crate::core::child_env::set_var(name, value),
                None => crate::core::child_env::remove_var(name),
            }
        }
    }
}

/// A fresh state at Accès complet: only there does an audit run Claude
/// unconfined, with the user's settings these tests follow (KT-2451).
async fn full_state() -> crate::AppState {
    let state = fresh_state();
    state
        .db
        .with_conn(|conn| {
            use crate::models::{TrustLevel, TrustScope};
            crate::db::trust::set_level(conn, TrustScope::Instance, None, TrustLevel::Full, "t")
        })
        .await
        .unwrap();
    state
}

/// One step started by the launcher itself, `bind` giving it the audited project.
async fn launcher_step_arguments(project_value: Option<bool>, bind: bool) -> Vec<String> {
    let claude = ScriptedClaudeOnPath::install();
    let state = full_state().await;
    let project = tempfile::tempdir().unwrap();
    project_among_others(&state, project.path(), false).await;
    let _values = UserConfigValues::set(project_value).await;

    let launcher = AuditAgentLauncher::with_route(
        &state,
        &AgentType::ClaudeCode,
        crate::acp::AcpProductionRoute::AdaptedAcp,
    )
    .await;
    if bind {
        launcher.bind_project(PROJECT_ID);
    }
    let tokens = state.config.read().await.tokens.clone();
    let mut process = launcher
        .start(
            &AgentType::ClaudeCode,
            ModelTier::Default,
            project.path(),
            &project.path().to_string_lossy(),
            "step",
            &tokens,
            None,
            "docs/AGENTS.md",
            None,
        )
        .await
        .expect("the audit agent starts");
    while process.next_line().await.is_some() {}
    claude.step_arguments()
}

#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn an_audit_step_of_a_project_set_to_ignore_gets_no_user_settings_source() {
    let ignoring = launcher_step_arguments(Some(false), true).await;
    assert_eq!(ignoring.len(), 1, "{ignoring:?}");
    assert!(ignoring[0].contains(IGNORED), "{ignoring:?}");

    // Not bound to its project, the launcher knows only the global value (on).
    let unbound = launcher_step_arguments(Some(false), false).await;
    assert_eq!(unbound.len(), 1, "{unbound:?}");
    assert!(!unbound[0].contains(IGNORED), "{unbound:?}");

    // Bound, a project that follows the global value reads the settings as before.
    let following = launcher_step_arguments(None, true).await;
    assert_eq!(following.len(), 1, "{following:?}");
    assert!(!following[0].contains(IGNORED), "{following:?}");
}

// KT-2451 — an audit runs Claude Code at the level of what launched it: the
// instance's for a human, the room's for an agent's bridge call (Standard
// under a Full instance), Standard for an opener that names no room. Never
// unconfined below Full, as every audit used to be.
#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn an_audit_runs_claude_at_the_level_of_what_launched_it() {
    use crate::db::trust::TrustOrigin;
    use crate::models::{TrustLevel, TrustScope};
    let held = TrustOrigin::room("room-held");
    for (instance, opener, unconfined) in [
        (TrustLevel::Standard, None, false),
        (TrustLevel::Full, None, true),
        (TrustLevel::Full, Some(held.clone()), false),
        (TrustLevel::Full, Some(TrustOrigin::default()), false),
    ] {
        let claude = ScriptedClaudeOnPath::install();
        let state = fresh_state();
        let project = tempfile::tempdir().unwrap();
        project_among_others(&state, project.path(), false).await;
        let _values = UserConfigValues::set(None).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::trust::set_level(conn, TrustScope::Instance, None, instance, "t")?;
                crate::db::trust::set_level(
                    conn,
                    TrustScope::Room,
                    Some("room-held"),
                    TrustLevel::Standard,
                    "t",
                )
            })
            .await
            .unwrap();
        let launcher =
            AuditAgentLauncher::for_request(&state, &AgentType::ClaudeCode, None, opener.as_ref())
                .await
                .unwrap();
        let tokens = state.config.read().await.tokens.clone();
        let mut process = launcher
            .start(
                &AgentType::ClaudeCode,
                ModelTier::Default,
                project.path(),
                &project.path().to_string_lossy(),
                "step",
                &tokens,
                None,
                "docs/AGENTS.md",
                None,
            )
            .await
            .expect("the audit agent starts");
        while process.next_line().await.is_some() {}
        let started = claude.step_arguments();
        assert_eq!(started.len(), 1, "{instance:?} {opener:?}: {started:?}");
        assert_eq!(
            started[0].contains("--dangerously-skip-permissions"),
            unconfined,
            "{instance:?} {opener:?}: {started:?}"
        );
    }
}

// The level is read again at each step: one lowered during the audit confines
// its next step.
#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn an_audit_step_runs_at_the_level_read_when_it_starts() {
    use crate::models::{TrustLevel, TrustScope};
    let claude = ScriptedClaudeOnPath::install();
    let state = fresh_state();
    let project = tempfile::tempdir().unwrap();
    project_among_others(&state, project.path(), false).await;
    let _values = UserConfigValues::set(None).await;
    let set_instance = |level: TrustLevel| {
        state.db.with_conn(move |conn| {
            crate::db::trust::set_level(conn, TrustScope::Instance, None, level, "t")
        })
    };
    set_instance(TrustLevel::Full).await.unwrap();
    let launcher = AuditAgentLauncher::for_request(&state, &AgentType::ClaudeCode, None, None)
        .await
        .unwrap();
    let tokens = state.config.read().await.tokens.clone();
    for (level, unconfined) in [(TrustLevel::Full, true), (TrustLevel::Standard, false)] {
        set_instance(level).await.unwrap();
        let mut process = launcher
            .start(
                &AgentType::ClaudeCode,
                ModelTier::Default,
                project.path(),
                &project.path().to_string_lossy(),
                "step",
                &tokens,
                None,
                "docs/AGENTS.md",
                None,
            )
            .await
            .expect("the audit agent starts");
        while process.next_line().await.is_some() {}
        let started = claude.step_arguments();
        let last = started.last().expect("a step started");
        assert_eq!(
            last.contains("--dangerously-skip-permissions"),
            unconfined,
            "{level:?}: {started:?}"
        );
    }
}

/// The step arguments of one real pipeline run on a project set to ignore.
async fn pipeline_arguments(pipeline: &str) -> Vec<String> {
    let claude = ScriptedClaudeOnPath::install();
    let state = full_state().await;
    let project = tempfile::tempdir().unwrap();
    project_among_others(&state, project.path(), false).await;
    let _values = UserConfigValues::set(Some(false)).await;

    let response = if pipeline == "full" {
        crate::api::audit::full::full_audit(
            axum::extract::State(state.clone()),
            axum::extract::Path(PROJECT_ID.to_string()),
            axum::Json(crate::models::LaunchAuditRequest {
                model: None,
                agent: AgentType::ClaudeCode,
                connection_id: None,
                tier: None,
                kind: None,
                custom_prompt: None,
                resume_run_id: None,
                retry_steps: None,
                redo_steps: None,
                accept_unverified_agents: None,
                fresh: None,
            }),
        )
        .await
        .into_response()
    } else {
        let first = (1..)
            .find(|step| {
                crate::api::audit::assemble_chained_steps(crate::models::AuditKind::Full)
                    .get(step - 1)
                    .is_some_and(|candidate| {
                        crate::api::audit::partial_selectable(
                            candidate,
                            &crate::core::docs_location::DocsRoot::default(),
                        )
                    })
            })
            .expect("a section a partial audit may refresh");
        crate::api::audit::drift::partial_audit(
            axum::extract::State(state.clone()),
            axum::extract::Path(PROJECT_ID.to_string()),
            axum::Json(crate::models::PartialAuditRequest {
                model: None,
                agent: AgentType::ClaudeCode,
                connection_id: None,
                tier: None,
                steps: vec![first],
                accept_unverified_agents: None,
            }),
        )
        .await
        .into_response()
    };
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        axum::body::to_bytes(response.into_body(), 1 << 22),
    )
    .await
    .expect("the audit stream ends")
    .unwrap();
    let stream = String::from_utf8_lossy(&body);
    assert!(
        !stream.contains("event: error"),
        "the {pipeline} audit must start: {stream}"
    );
    claude.step_arguments()
}

#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn the_full_audit_binds_its_project_to_every_step() {
    let lines = pipeline_arguments("full").await;
    assert!(!lines.is_empty(), "the full audit started no agent");
    for line in &lines {
        assert!(line.contains(IGNORED), "{line}");
    }
}

#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn the_partial_audit_binds_its_project_to_every_step() {
    let lines = pipeline_arguments("partial").await;
    assert!(!lines.is_empty(), "the partial audit started no agent");
    for line in &lines {
        assert!(line.contains(IGNORED), "{line}");
    }
}

/// One cross-audit call, through the production runner, for a project set to ignore.
async fn cross_audit_step_arguments(bind_project_id: &str) -> Vec<String> {
    use crate::api::audit::cross_audit::{CrossAgentRunner, LauncherRunner};
    let claude = ScriptedClaudeOnPath::install();
    let state = full_state().await;
    let project = tempfile::tempdir().unwrap();
    project_among_others(&state, project.path(), false).await;
    let _values = UserConfigValues::set(Some(false)).await;
    let runner = LauncherRunner {
        tokens: state.config.read().await.tokens.clone(),
        state: state.clone(),
        tier: ModelTier::Default,
        project_path: project.path().to_path_buf(),
        project_path_str: project.path().to_string_lossy().into_owned(),
        project_id: bind_project_id.to_string(),
        step_target: "docs/AGENTS.md".into(),
        opener: None,
        fetches: Default::default(),
    };
    runner
        .run(&AgentType::ClaudeCode, "prompt".into())
        .await
        .expect("the cross-audit agent answers");
    claude.step_arguments()
}

#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn a_cross_audit_agent_follows_the_value_of_the_project_it_audits() {
    let audited = cross_audit_step_arguments(PROJECT_ID).await;
    assert_eq!(audited.len(), 1, "{audited:?}");
    assert!(audited[0].contains(IGNORED), "{audited:?}");

    // A project the runner is not bound to keeps the global value (on).
    let other = cross_audit_step_arguments("another-project").await;
    assert_eq!(other.len(), 1, "{other:?}");
    assert!(!other[0].contains(IGNORED), "{other:?}");
}

// KT-2457 — a confined Claude step reads the repositories linked to its project by a
// rule, on both routes: no added directory, no edit there, no shell. Unconfined, its
// command line is unchanged.
#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn a_confined_claude_step_reads_the_linked_repositories_by_rule() {
    use crate::api::other_projects_fixture::register_project;
    use crate::models::{TrustLevel, TrustScope};
    for (level, open) in [(TrustLevel::Standard, true), (TrustLevel::Full, false)] {
        let claude = ScriptedClaudeOnPath::install();
        let state = fresh_state();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for name in ["work", "api"] {
            std::fs::create_dir(root.join(name)).unwrap();
            let init = crate::core::cmd::git_cmd()
                .arg("init")
                .arg(root.join(name))
                .output()
                .unwrap();
            assert!(init.status.success());
        }
        let api = root.join("api").to_string_lossy().into_owned();
        let work = root.join("work").to_string_lossy().into_owned();
        let links = serde_json::json!({"linked_repos": [{
            "id": "l", "name": "api", "kind": "api", "location": api, "description": ""
        }]});
        register_project(&state, PROJECT_ID, "work", &work, links).await;
        register_project(&state, "api", "api", &api, serde_json::json!({})).await;
        let _values = UserConfigValues::set(None).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::trust::set_level(conn, TrustScope::Instance, None, level, "t")
            })
            .await
            .unwrap();
        let launcher = AuditAgentLauncher::for_request(&state, &AgentType::ClaudeCode, None, None)
            .await
            .unwrap();
        launcher.bind_project(PROJECT_ID);
        let tokens = state.config.read().await.tokens.clone();
        let mut process = launcher
            .start(
                &AgentType::ClaudeCode,
                ModelTier::Default,
                &root.join("work"),
                &work,
                "step",
                &tokens,
                None,
                "docs/AGENTS.md",
                None,
            )
            .await
            .expect("the audit agent starts");
        while process.next_line().await.is_some() {}
        let started = claude.step_arguments();
        assert_eq!(started.len(), 1, "{started:?}");
        let line = &started[0];
        assert!(!line.contains("--add-dir"), "{line}");
        for rule in [
            format!("\"allow\":[\"Read(/{api}/**)\"]"),
            format!("\"Edit(/{api}/**)\""),
            format!("\"Write(/{api}/**)\""),
            format!("\"Read(/{api}/**/.env*)\""),
            "\"Bash\"".to_string(),
        ] {
            assert_eq!(line.contains(&rule), open, "{level:?} {rule}: {line}");
        }
        assert!(!line.contains(&format!("\"Read(/{api})\"")), "{line}");
    }
}

// KT-2734 — below Full access a Claude step of a run edits the documentation folder
// and nothing else, whatever the user's own default mode; a cross-audit call, which
// pins no folder, and a step at Full access start as before.
#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, agent_user_config, kronn_templates_env)]
async fn a_confined_claude_step_edits_the_documentation_folder_only() {
    use crate::core::docs_location::DocsRoot;
    use crate::models::{TrustLevel, TrustScope};
    // Below Full access none of the user's settings are loaded, their sign-in is kept.
    crate::agents::claude_sign_in::test_settings::set(serde_json::json!({
        "apiKeyHelper": "/opt/key.sh",
        "permissions": { "allow": ["Bash(owner)"] },
        "env": { "ANTHROPIC_BASE_URL": "https://gateway.test" }
    }));
    for (level, bind, open) in [
        (TrustLevel::Standard, true, true),
        (TrustLevel::Trusted, true, true),
        (TrustLevel::Standard, false, false),
        (TrustLevel::Full, true, false),
    ] {
        let claude = ScriptedClaudeOnPath::install();
        let state = fresh_state();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        project_among_others(&state, &root, false).await;
        let _values = UserConfigValues::set(None).await;
        state
            .db
            .with_conn(move |conn| {
                crate::db::trust::set_level(conn, TrustScope::Instance, None, level, "t")
            })
            .await
            .unwrap();
        let launcher = AuditAgentLauncher::for_request(&state, &AgentType::ClaudeCode, None, None)
            .await
            .unwrap();
        launcher.bind_project(PROJECT_ID);
        launcher.bind_run("run-1");
        if bind {
            launcher.bind_docs(&root, &DocsRoot::default_root());
        }
        let tokens = state.config.read().await.tokens.clone();
        let path = root.to_string_lossy().into_owned();
        let start = || {
            launcher.start(
                &AgentType::ClaudeCode,
                ModelTier::Default,
                &root,
                &path,
                "step",
                &tokens,
                None,
                "docs/AGENTS.md",
                None,
            )
        };
        let mut process = start().await.expect("the audit agent starts");
        while process.next_line().await.is_some() {}
        let started = claude.step_arguments();
        assert_eq!(started.len(), 1, "{started:?}");
        for part in [
            format!("\"Edit(/{path}/docs/**)\",\"Write(/{path}/docs/**)\""),
            format!("\"Edit(/{path}/docs/.kronn.json)\""),
            "--setting-sources  --".to_string(),
            "\"apiKeyHelper\":\"/opt/key.sh\"".to_string(),
            "url=https://gateway.test".to_string(),
        ] {
            assert_eq!(started[0].contains(&part), open, "{part}: {}", started[0]);
        }
        // Kronn's mode below Full access, with or without the folder.
        assert_eq!(
            started[0].contains("--permission-mode dontAsk"),
            level != TrustLevel::Full,
            "{}",
            started[0]
        );

        assert!(!started[0].contains("Bash(owner)"), "{}", started[0]);
        let on_argv = started[0].rsplit_once(" url=").unwrap().0;
        assert!(!on_argv.contains("gateway.test"), "{on_argv}");

        // Another folder in its place: refused below Full access, before any start.
        std::fs::rename(root.join("docs"), root.join("old")).unwrap();
        std::fs::create_dir(root.join("docs")).unwrap();
        let again = start().await;
        assert_eq!(again.is_err(), open, "{level:?} {bind}");
        match again {
            Err(reason) => {
                assert!(reason.contains("was replaced during the audit"), "{reason}")
            }
            // The agent starts in the background: left unread, it could start in the
            // next case and be counted there.
            Ok(mut process) => {
                while process.next_line().await.is_some() {}
                assert_eq!(claude.step_arguments().len(), 2, "{level:?} {bind}");
            }
        }
    }
}
