//! The owner's browser as `execute_step` wires it: one browser step at a time
//! across every run (the second says it waits), and the Full trust level asked
//! again once the turn is taken, since the wait has no bound and a human may
//! lower the level meanwhile. The routed test transport stands for the adapter.

use super::owner_browser_trust::set_instance_level;
use super::*;
use crate::models::TrustLevel;
use std::time::Duration;

struct Browser {
    _dir: tempfile::TempDir,
    _route: runner::test_acp_routes::RouteGuard,
    project: String,
    db: crate::db::Database,
}

async fn browser() -> Browser {
    browser_running(|_| crate::acp::test_support::CLAUDE_TURN_WITH_CACHE.to_string()).await
}

/// The agent's script, given the directory it runs in.
async fn browser_running(script: impl FnOnce(&std::path::Path) -> String) -> Browser {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_string_lossy().into_owned();
    let fixture = crate::acp::test_support::write_fixture_script(dir.path(), &script(dir.path()));
    let work_dir = runner::resolve_agent_work_dir(Some(&project), &project).unwrap();
    let route = runner::test_acp_routes::route(
        &work_dir,
        Arc::new(crate::acp::ClaudeAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
        )),
    );
    let db = crate::db::Database::open_in_memory().unwrap();
    set_instance_level(&db, TrustLevel::Full).await;
    Browser {
        _dir: dir,
        _route: route,
        project,
        db,
    }
}

fn browser_step() -> WorkflowStep {
    WorkflowStep {
        name: "browse".into(),
        step_type: StepType::Agent,
        agent: AgentType::ClaudeCode,
        prompt_template: "Browse".into(),
        agent_settings: Some(AgentSettings {
            owner_browser: Some(true),
            ..Default::default()
        }),
        ..WorkflowStep::default()
    }
}

fn no_tokens() -> TokensConfig {
    TokensConfig {
        anthropic: None,
        openai: None,
        google: None,
        keys: vec![],
        disabled_overrides: vec![],
    }
}

async fn run_browser_step(host: &Browser, progress: Option<ProgressSender>) -> StepOutcome {
    run_step(host, &browser_step(), progress).await
}

/// Polls the queued step until it says it waits for the browser: its setup comes
/// first, and a loaded machine stretches that far past a fixed window (KT-2403).
/// A step that ends before saying so did not wait.
async fn until_it_says_it_waits(
    step: &mut std::pin::Pin<&mut impl std::future::Future<Output = StepOutcome>>,
    rx: &mut tokio::sync::mpsc::Receiver<String>,
) {
    let notice = tokio::time::timeout(Duration::from_secs(60), async {
        tokio::select! {
            notice = rx.recv() => notice,
            early = step.as_mut() => panic!("the step ended without waiting: {}", early.result.output),
        }
    })
    .await
    .expect("the queued step says it waits for the browser");
    assert_eq!(notice.as_deref(), Some(OWNER_BROWSER_WAIT_NOTICE));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), step.as_mut())
            .await
            .is_err(),
        "the step still waits once it said so"
    );
}

/// Lets the browser go. The lock hands it straight to the step queued on it, so it
/// stays taken; a step that went on without waiting leaves it free.
fn let_go_to_the_waiter(holder: tokio::sync::MutexGuard<'static, ()>) {
    drop(holder);
    assert!(
        runner::OWNER_BROWSER_LOCK.try_lock().is_err(),
        "the queued step takes the browser as the holder lets go"
    );
}

async fn run_step(
    host: &Browser,
    step: &WorkflowStep,
    progress: Option<ProgressSender>,
) -> StepOutcome {
    execute_step(
        step,
        &host.project,
        None,
        &host.project,
        &no_tokens(),
        false,
        &TemplateContext::new(),
        progress,
        None,
        None,
        None,
        None,
        None,
        Some(&host.db),
        None,
        Some("test-run"),
    )
    .await
}

/// A second browser step does not start while another holds the browser: it
/// says it waits, and runs once the holder lets go. Deleting the turn taken in
/// `run_agent_with_timeout` lets it through at once, without the notice.
#[tokio::test]
#[serial_test::serial(owner_browser_lock)]
async fn a_second_browser_step_waits_for_the_first_and_gets_the_notice() {
    if crate::core::env::is_docker() {
        return;
    }
    let host = browser().await;
    let holder = runner::OWNER_BROWSER_LOCK.lock().await;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(16);
    let second = run_browser_step(&host, Some(tx));
    tokio::pin!(second);
    until_it_says_it_waits(&mut second, &mut rx).await;
    let_go_to_the_waiter(holder);
    let outcome = tokio::time::timeout(Duration::from_secs(60), second)
        .await
        .expect("it takes its turn once the holder lets go");
    assert_eq!(
        outcome.result.status,
        RunStatus::Success,
        "{}",
        outcome.result.output
    );
}

/// The level lowered while a step waits: once it gets the browser it asks again
/// and is refused, it never launches `--chrome`. Without the second question the
/// step runs on the level it had when it queued.
#[tokio::test]
#[serial_test::serial(owner_browser_lock)]
async fn a_level_lowered_while_a_step_waits_for_the_browser_refuses_it() {
    if crate::core::env::is_docker() {
        return;
    }
    let host = browser().await;
    let holder = runner::OWNER_BROWSER_LOCK.lock().await;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(16);
    let queued = run_browser_step(&host, Some(tx));
    tokio::pin!(queued);
    until_it_says_it_waits(&mut queued, &mut rx).await;
    set_instance_level(&host.db, TrustLevel::Trusted).await;
    let_go_to_the_waiter(holder);
    let outcome = tokio::time::timeout(Duration::from_secs(60), queued)
        .await
        .expect("the refusal comes as soon as the browser is free");
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("Full trust level"),
        "{}",
        outcome.result.output
    );
    assert!(
        runner::OWNER_BROWSER_LOCK.try_lock().is_ok(),
        "the refused step gave the browser back"
    );
}

/// The refusal asked after the wait ends the step on the spot: the retry loop
/// does not replay it, so the step does not wait for the browser again and the
/// failure is the refusal itself, not "Failed after N attempts".
#[tokio::test]
#[serial_test::serial(owner_browser_lock)]
async fn a_refusal_asked_after_the_wait_is_not_retried() {
    if crate::core::env::is_docker() {
        return;
    }
    let host = browser().await;
    let mut step = browser_step();
    step.retry = Some(crate::models::RetryConfig {
        max_retries: 2,
        backoff: "fixed".into(),
    });
    let holder = runner::OWNER_BROWSER_LOCK.lock().await;
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(16);
    let queued = run_step(&host, &step, Some(tx));
    tokio::pin!(queued);
    until_it_says_it_waits(&mut queued, &mut rx).await;
    set_instance_level(&host.db, TrustLevel::Trusted).await;
    let_go_to_the_waiter(holder);
    let outcome = tokio::time::timeout(Duration::from_secs(60), queued)
        .await
        .expect("the refusal comes as soon as the browser is free");
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("Full trust level")
            && !outcome.result.output.contains("Failed after"),
        "{}",
        outcome.result.output
    );
}

/// A first attempt that fails, then the level lowered before the second: the
/// refusal keeps the first attempt in the result (its launch and its duration),
/// as the quota path does, instead of an empty provenance and zero tokens.
#[tokio::test]
#[serial_test::serial(owner_browser_lock)]
async fn a_refusal_after_a_failed_attempt_keeps_that_attempt() {
    if crate::core::env::is_docker() {
        return;
    }
    // The first start waits for the test to lower the level, then fails; a start
    // after that would succeed, so only the refusal can end the step as Failed.
    let host = browser_running(|marks| {
        format!(
            "cat >/dev/null\nif [ ! -e '{m}/started' ]; then\n  touch '{m}/started'\n  while [ ! -e '{m}/go' ]; do sleep 0.05; done\n  echo 'boom' >&2\n  exit 1\nfi\n{ok}",
            m = marks.display(),
            ok = crate::acp::test_support::CLAUDE_TURN_WITH_CACHE
        )
    })
    .await;
    let marks = std::path::PathBuf::from(&host.project);
    let mut step = browser_step();
    step.retry = Some(crate::models::RetryConfig {
        max_retries: 2,
        backoff: "fixed".into(),
    });
    let run = run_step(&host, &step, None);
    tokio::pin!(run);
    while !marks.join("started").exists() {
        if let Ok(early) = tokio::time::timeout(Duration::from_millis(50), &mut run).await {
            panic!(
                "the step ended before its first attempt: {:?}",
                early.result
            );
        }
    }
    set_instance_level(&host.db, TrustLevel::Trusted).await;
    std::fs::write(marks.join("go"), "").unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(60), run)
        .await
        .expect("the second attempt is refused");
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("Full trust level"),
        "{}",
        outcome.result.output
    );
    let provenance = outcome.result.agent_provenance.expect("provenance kept");
    assert_eq!(provenance.attempts.len(), 1, "{provenance:?}");
    assert_eq!(provenance.selected_attempt, None);
    assert_eq!(outcome.result.tokens_used, None);
    assert!(outcome.result.duration_ms > 0);
}

/// The real launch path, not the routed test transport: a scripted `claude` first
/// on `PATH`, started by `start_agent_with_config` and the adapter spawn, records
/// its argv. A browser step is started with `--chrome` and the extension's tools
/// (`chrome: config.owner_browser` in `runner.rs`); a step without the setting is
/// not. With `chrome: false` there the step would also skip the `init` check and
/// end green without a browser.
#[tokio::test]
#[serial_test::serial(owner_browser_lock, acp_adapter_env_toggle, kronn_templates_env)]
async fn a_browser_step_is_started_with_chrome_by_the_real_launch() {
    if crate::core::env::is_docker() {
        return;
    }
    struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            for (name, value) in &self.0 {
                match value {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
        }
    }
    let mut host = browser().await;
    // The route of `browser()` is keyed on its own project directory and would
    // stand in for the adapter: the step runs in another one, so the real launch
    // is the point here.
    let real_project = tempfile::tempdir().unwrap();
    host.project = real_project.path().to_string_lossy().into_owned();
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("argv.log");
    let script = bin.path().join("claude");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\",\"model\":\"claude-opus-5-5\",\"mcp_servers\":[{{\"name\":\"claude-in-chrome\",\"status\":\"connected\"}}]}}'\nprintf '%s\\n' '{{\"type\":\"stream_event\",\"event\":{{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"done\"}}}}}}'\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}'\n",
            log.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _restore = Restore(
        ["PATH", "KRONN_ACP_ADAPTER_CLAUDE", "KRONN_TEMPLATES_DIR"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect(),
    );
    let search_path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    crate::core::child_env::set_var("PATH", search_path);
    crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
    crate::core::child_env::set_var(
        "KRONN_TEMPLATES_DIR",
        std::path::Path::new(crate::BACKEND_DIR).join("../templates"),
    );

    let mut plain = browser_step();
    plain.name = "plain".into();
    plain.agent_settings = None;
    for (step, chrome) in [(browser_step(), true), (plain, false)] {
        let _ = std::fs::remove_file(&log);
        let outcome = run_step(&host, &step, None).await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{}",
            outcome.result.output
        );
        let started: Vec<String> = std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("--session-id"))
            .map(str::to_owned)
            .collect();
        assert_eq!(started.len(), 1, "{started:?}");
        assert_eq!(started[0].contains("--chrome"), chrome, "{}", started[0]);
        assert_eq!(
            started[0].contains("mcp__claude-in-chrome__*"),
            chrome,
            "{}",
            started[0]
        );
    }
}
