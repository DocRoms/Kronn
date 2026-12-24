use super::*;
use crate::core::github_connection::set_grant;
use crate::db::Database;
use crate::models::GithubConnectionMode;
use serde_json::json;
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SLUG: &str = "docroms/kronn";

/// What GitHub answered about two commits of this repository, cut to the fields
/// that are read.
fn recorded(name: &str) -> Value {
    let text = match name {
        "green" => include_str!("pull_request_ci_test/green.json"),
        _ => include_str!("pull_request_ci_test/red.json"),
    };
    serde_json::from_str(text).unwrap()
}

fn reported(checks: &[Value], runs: &[Value], status: &Value) -> Reported {
    Reported {
        checks: checks.to_vec(),
        workflow_runs: runs.to_vec(),
        statuses: status["statuses"].as_array().cloned().unwrap_or_default(),
        combined: status["state"].as_str().map(str::to_string),
    }
}

fn verdict_of(payload: &Value) -> Verdict {
    let list = |of: &str, key: &str| payload[of][key].as_array().unwrap().clone();
    read_checks(
        &reported(
            &list("check_runs", "check_runs"),
            &list("workflow_runs", "workflow_runs"),
            &payload["status"],
        ),
        Utc::now(),
    )
}

fn check(id: u64, suite: u64, name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "name": name, "status": status, "conclusion": conclusion,
        "completed_at": conclusion.map(|_| "2026-12-01T10:00:00Z"),
        "check_suite": {"id": suite},
    })
}

fn run(id: u64, suite: u64, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "workflow_id": 1, "event": "pull_request", "check_suite_id": suite,
        "name": "CI", "status": status, "conclusion": conclusion,
        "updated_at": "2026-12-01T10:00:00Z",
    })
}

fn state_of(checks: &[Value], runs: &[Value]) -> Option<CiState> {
    read_checks(&reported(checks, runs, &Value::Null), Utc::now()).state
}

fn with_status(status: &Value) -> Verdict {
    let passed = check(1, 1, "test", "completed", Some("success"));
    let over = run(1, 1, "completed", Some("success"));
    read_checks(&reported(&[passed], &[over], status), Utc::now())
}

#[test]
fn the_recorded_commits_read_green_and_red() {
    let green = verdict_of(&recorded("green"));
    assert_eq!(green.state, Some(CiState::Green));
    assert_eq!(green.checks, 28);
    let red = verdict_of(&recorded("red"));
    assert_eq!(red.state, Some(CiState::Red));
    assert!(red.failure.is_some());
}

#[test]
fn a_verdict_is_only_given_when_it_is_certain() {
    let done = Some("success");
    let over = [run(1, 1, "completed", done)];
    let passed = check(1, 1, "test", "completed", done);
    assert_eq!(state_of(&[], &[]), None, "no check at all");
    assert_eq!(
        state_of(std::slice::from_ref(&passed), &over),
        Some(CiState::Green)
    );
    assert_eq!(
        state_of(&[check(1, 1, "test", "completed", Some("skipped"))], &over),
        None,
        "nothing ran"
    );
    assert_eq!(
        state_of(
            std::slice::from_ref(&passed),
            &[run(1, 1, "in_progress", None)]
        ),
        None,
        "the workflow has jobs to come"
    );
    assert_eq!(
        state_of(
            std::slice::from_ref(&passed),
            &[run(1, 1, "completed", Some("action_required"))]
        ),
        Some(CiState::Approval)
    );
    let mut fresh = passed.clone();
    fresh["completed_at"] = json!(Utc::now().to_rfc3339());
    assert_eq!(state_of(&[fresh], &over), None, "ended a moment ago");
    let old = "2026-12-01T10:00:00Z";
    let status =
        |state: &str, at: &str| json!({"context": "ext", "state": state, "updated_at": at});
    let combined = |state: &str, one: Value| json!({"state": state, "statuses": [one]});
    assert_eq!(
        with_status(&combined("success", status("success", old))).state,
        Some(CiState::Green)
    );
    let red = with_status(&combined("failure", status("error", old)));
    assert_eq!(red.state, Some(CiState::Red));
    assert_eq!(red.failure.unwrap().name, "ext");
    let now = Utc::now().to_rfc3339();
    for (unsure, why) in [
        (combined("pending", status("pending", old)), "in progress"),
        (
            combined("success", status("success", &now)),
            "published a moment ago",
        ),
        (
            combined("failure", status("success", old)),
            "GitHub says otherwise",
        ),
    ] {
        assert_eq!(with_status(&unsure).state, None, "{why}");
        let alone = reported(&[], &[], &unsure);
        assert_eq!(read_checks(&alone, Utc::now()).state, None, "{why}, alone");
    }
    // An earlier run started again, and one cancelled before any job started.
    let again = [run(1, 1, "in_progress", None), run(2, 2, "completed", done)];
    let rerun = check(1, 2, "test", "completed", done);
    assert_eq!(state_of(std::slice::from_ref(&rerun), &again), None);
    let stopped = [
        run(1, 1, "completed", done),
        run(2, 2, "completed", Some("cancelled")),
    ];
    assert_eq!(
        state_of(std::slice::from_ref(&passed), &stopped),
        Some(CiState::Red)
    );
    assert_eq!(
        state_of(
            &[
                passed.clone(),
                check(9, 1, "gone", "completed", Some("stale"))
            ],
            &over
        ),
        None
    );
    // A failure is told at once, whatever still runs.
    let failed = check(2, 1, "lint", "completed", Some("timed_out"));
    let running = check(3, 1, "e2e", "in_progress", None);
    assert_eq!(
        state_of(
            &[passed, failed, running],
            &[run(1, 1, "in_progress", None)]
        ),
        Some(CiState::Red)
    );
}

#[test]
fn a_check_is_replaced_only_by_one_that_ran_again() {
    let failed = check(1, 1, "test", "completed", Some("failure"));
    let cancelled = check(1, 1, "test (old)", "completed", Some("cancelled"));
    let old = run(1, 1, "completed", Some("failure"));
    let newer = run(2, 2, "completed", Some("success"));
    let runs = [old, newer];
    let again = |conclusion| check(2, 2, "test", "completed", Some(conclusion));
    assert_eq!(
        state_of(&[failed.clone(), again("success")], &runs),
        Some(CiState::Green)
    );
    assert_eq!(
        state_of(&[again("skipped"), failed], &runs),
        Some(CiState::Red),
        "a skipped job says nothing about the failure before it"
    );
    assert_eq!(
        state_of(&[cancelled.clone(), again("success")], &runs),
        Some(CiState::Green),
        "cancelled by the newer run"
    );
    assert_eq!(state_of(&[cancelled], &runs[..1]), Some(CiState::Red));
}

#[test]
fn a_text_from_github_stays_one_quoted_line() {
    assert_eq!(quoted("\n a`b\u{7}c \nnext"), Some("`abc`".into()));
    assert_eq!(quoted(" ` "), None);
    assert_eq!(
        quoted("a\u{2028}b\u{202e}c\u{2066}d\u{200b}"),
        Some("`abcd`".into())
    );
    assert_eq!(
        quoted(&"x".repeat(500)).unwrap().len(),
        MAX_QUOTED_CHARS + 2
    );
}

/// Two rooms of a project on GitHub whose plans link pull request 12, one in
/// French and one in English, and a room of no project that links it too.
async fn rooms(project: &str) -> AppState {
    let db = Arc::new(Database::open_in_memory().unwrap());
    let project = project.to_string();
    set_grant(&project, GithubConnectionMode::StoredToken, Some("fixture"));
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, repo_url, created_at, updated_at)
             VALUES (?1, 'P', '/nowhere/p', 'git@github.com:DocRoms/Kronn.git', 'now', 'now')",
            [&project],
        )?;
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, language, created_at, updated_at)
             VALUES ('fr', ?1, 'FR', 'fr', 'now', 'now'), ('en', ?1, 'EN', 'en', 'now', 'now'),
                    ('alone', NULL, 'Alone', 'en', 'now', 'now')",
            [&project],
        )?;
        conn.execute_batch(
            "INSERT INTO planning_tasks (id, task_number, title, status, created_at, updated_at)
             VALUES ('t', 1, 'T', 'in_progress', 'now', 'now'),
                    ('u', 2, 'U', 'in_progress', 'now', 'now');
             INSERT INTO planning_task_discussions (task_id, discussion_id, created_at)
             VALUES ('t', 'fr', 'now'), ('u', 'fr', 'now'), ('t', 'en', 'now'),
                    ('t', 'alone', 'now');
             INSERT INTO planning_task_links (id, task_id, label, url)
             VALUES ('l', 't', 'PR', 'https://github.com/DocRoms/Kronn/pull/12'),
                    ('m', 'u', 'PR', 'https://github.com/DocRoms/Kronn/pull/12/files'),
                    ('n', 't', 'Other', 'https://github.com/other/repo/pull/3');",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let config = crate::core::config::default_config();
    AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn pass(state: &AppState, api_base: &str) -> anyhow::Result<()> {
    check_once(state, api_base, &mut Attempts::new()).await
}

/// GitHub as `payload` recorded it, for pull request 12.
async fn github(server: &MockServer, payload: &Value, state: &str, mergeable: &str) {
    server.reset().await;
    let head = payload["head"].as_str().unwrap();
    let commit = format!("/repos/{SLUG}/commits/{head}");
    let mut answers = vec![
        (
            format!("/repos/{SLUG}/pulls/12"),
            json!({"state": state, "draft": false, "mergeable_state": mergeable,
                   "head": {"sha": head}}),
        ),
        (
            format!("{commit}/check-runs"),
            payload["check_runs"].clone(),
        ),
        (format!("{commit}/status"), payload["status"].clone()),
        (
            format!("/repos/{SLUG}/actions/runs"),
            payload["workflow_runs"].clone(),
        ),
    ];
    if let Some(id) = payload["job"]["id"].as_u64() {
        answers.push((
            format!("/repos/{SLUG}/actions/jobs/{id}"),
            payload["job"].clone(),
        ));
        answers.push((
            format!("/repos/{SLUG}/check-runs/{id}/annotations"),
            payload["annotations"].clone(),
        ));
    }
    for (at, body) in answers {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }
}

fn in_progress(payload: &Value) -> Value {
    let mut payload = payload.clone();
    payload["workflow_runs"]["workflow_runs"][0]["status"] = json!("in_progress");
    payload["workflow_runs"]["workflow_runs"][0]["conclusion"] = Value::Null;
    payload["check_runs"]["check_runs"][0]["status"] = json!("in_progress");
    payload["check_runs"]["check_runs"][0]["conclusion"] = Value::Null;
    payload
}

async fn messages(state: &AppState, room: &'static str) -> Vec<String> {
    state
        .db
        .with_conn(move |conn| {
            Ok(conn
                .prepare(
                    "SELECT content FROM messages WHERE discussion_id = ?1 ORDER BY sort_order",
                )?
                .query_map([room], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
        .unwrap()
}

#[test]
fn an_earlier_cancellation_does_not_hide_the_first_failing_test() {
    let runs = [run(1, 1, "completed", Some("failure"))];
    let mut cancelled = check(1, 1, "macOS", "completed", Some("cancelled"));
    cancelled["completed_at"] = json!("2026-12-01T10:16:00Z");
    let mut failed = check(2, 1, "tests", "completed", Some("failure"));
    failed["completed_at"] = json!("2026-12-01T10:20:00Z");
    let mut later = check(3, 1, "lint", "completed", Some("failure"));
    later["completed_at"] = json!("2026-12-01T10:21:00Z");
    let gate = check(4, 1, "ci-build-gates", "completed", Some("failure"));
    let only_cancelled = [cancelled.clone(), gate.clone()];
    let verdict = read_checks(&reported(&only_cancelled, &runs, &Value::Null), Utc::now());
    assert_eq!(verdict.failure.unwrap().name, "macOS");
    let checks = [cancelled, gate, later, failed];
    let verdict = read_checks(&reported(&checks, &runs, &Value::Null), Utc::now());
    let failure = verdict.failure.unwrap();
    assert_eq!(failure.name, "tests");
    assert_eq!(failure.others, 3);
}

#[tokio::test]
async fn a_real_failure_after_a_cancellation_is_news_once_on_the_same_commit() {
    let state = rooms("ci-red-after-queue").await;
    let server = MockServer::start().await;
    let address = server.uri();
    let mut payload = recorded("green");
    github(&server, &in_progress(&payload), "open", "blocked").await;
    pass(&state, &address).await.unwrap();

    let checks = &mut payload["check_runs"]["check_runs"];
    checks[0]["name"] = json!("macOS");
    checks[0]["conclusion"] = json!("cancelled");
    checks[0]["completed_at"] = json!("2026-12-21T10:16:50Z");
    let id = checks[0]["id"].clone();
    payload["job"] = unassigned_job();
    payload["job"]["id"] = id;
    github(&server, &payload, "open", "blocked").await;
    pass(&state, &address).await.unwrap();
    let initial = messages(&state, "en").await;
    assert_eq!(initial.len(), 1);
    assert!(initial[0].contains("before a runner was assigned"));

    let test = &mut payload["check_runs"]["check_runs"][1];
    test["name"] = json!("integration");
    test["conclusion"] = json!("failure");
    test["completed_at"] = json!("2026-12-21T10:20:00Z");
    payload["job"] =
        json!({"id":test["id"], "steps":[{"name":"Integration suite","conclusion":"failure"}]});
    payload["annotations"] =
        json!([{"annotation_level":"failure","message":"an assertion failed"}]);
    github(&server, &payload, "open", "blocked").await;
    pass(&state, &address).await.unwrap();
    pass(&state, &address).await.unwrap();
    let en = messages(&state, "en").await;
    assert_eq!(en.len(), 2, "{en:?}");
    assert!(en[1].contains("Integration suite") && en[1].contains("an assertion failed"));
    assert!(!en[1].contains("Re-run the workflow"));
}

// CI Build 50775212078, attempt 1. The queue populated started_at even
// though no runner picked up the job.
fn unassigned_job() -> Value {
    json!({
        "name":"test-backend-portability (macos-latest)", "run_attempt":1,
        "status":"completed", "conclusion":"cancelled", "runner_id":0,
        "runner_name":"", "steps":[], "created_at":"2026-12-21T10:01:49Z",
        "started_at":"2026-12-21T10:01:49Z", "completed_at":"2026-12-21T10:16:50Z"
    })
}

#[test]
fn only_a_confirmed_cancel_without_a_runner_is_reported_as_unstarted() {
    let job = unassigned_job();
    assert!(no_runner(&job));
    for (field, value) in [
        ("conclusion", json!("failure")),
        ("runner_id", json!(31)),
        ("runner_name", json!("runner")),
        ("steps", json!([{"name":"Checkout"}])),
    ] {
        let mut other = job.clone();
        other[field] = value;
        assert!(!no_runner(&other), "{field}");
        other.as_object_mut().unwrap().remove(field);
        assert!(!no_runner(&other), "missing {field}");
    }
}

#[tokio::test]
async fn cancellation_before_assignment_blocks_the_gate_and_names_the_retry_in_the_room() {
    let state = rooms("ci-queue").await;
    let server = MockServer::start().await;
    let address = server.uri();
    let green = recorded("green");
    github(&server, &in_progress(&green), "open", "blocked").await;
    pass(&state, &address).await.unwrap();

    let mut queued = green.clone();
    let mut job = unassigned_job();
    let check = &mut queued["check_runs"]["check_runs"][0];
    check["name"] = job["name"].clone();
    check["conclusion"] = json!("cancelled");
    job["id"] = check["id"].clone();
    queued["job"] = job;
    queued["annotations"] = json!([]);
    assert_eq!(verdict_of(&queued).state, Some(CiState::Red));
    github(&server, &queued, "open", "blocked").await;
    pass(&state, &address).await.unwrap();
    pass(&state, &address).await.unwrap();
    let en = messages(&state, "en").await;
    assert_eq!(en.len(), 1);
    for part in [
        "macos-latest",
        "before a runner was assigned",
        "Re-run the workflow",
        "https://github.com/",
    ] {
        assert!(en[0].contains(part), "{part}: {}", en[0]);
    }
    assert!(!en[0].contains("Failing job"));
    assert!(messages(&state, "fr").await[0].contains("avant l’attribution"));

    github(&server, &green, "open", "clean").await;
    pass(&state, &address).await.unwrap();
    let en = messages(&state, "en").await;
    assert_eq!(en.len(), 2);
    assert!(en[1].contains("CI green"));
}

#[tokio::test]
async fn a_required_gate_blocks_an_obsolete_revision_without_reporting_a_test_failure() {
    let state = rooms("ci-obsolete").await;
    let server = MockServer::start().await;
    let address = server.uri();
    let mut payload = recorded("green");
    github(&server, &in_progress(&payload), "open", "blocked").await;
    pass(&state, &address).await.unwrap();

    let check = &mut payload["check_runs"]["check_runs"][0];
    check["name"] = json!("ci-quality-gates");
    check["conclusion"] = json!("failure");
    payload["job"] = json!({
        "id": check["id"], "name": "ci-quality-gates",
        "steps":[{"name":"Block obsolete revision","conclusion":"failure"}]
    });
    payload["annotations"] = json!([]);
    assert_eq!(verdict_of(&payload).state, Some(CiState::Red));
    github(&server, &payload, "open", "blocked").await;
    pass(&state, &address).await.unwrap();
    let en = messages(&state, "en").await;
    assert_eq!(en.len(), 1);
    assert!(en[0].contains("Obsolete revision"), "{}", en[0]);
    assert!(!en[0].contains("failed"));
    assert!(messages(&state, "fr").await[0].contains("Révision dépassée"));
}

/// The recorded payloads, from a pull request whose checks run to a red commit,
/// then a corrected one: each room of the project hears of each verdict once.
#[tokio::test]
async fn a_linked_pull_requests_verdict_is_posted_once_in_each_of_its_rooms() {
    let state = rooms("ci-once").await;
    let mut events = state.ws_broadcast.subscribe();
    let server = MockServer::start().await;
    let (red, green) = (recorded("red"), recorded("green"));
    let address = server.uri();
    let pass = || pass(&state, &address);
    let told = |room| messages(&state, room);

    // First seen while its checks run: recorded, and nothing is said.
    let mut waiting = in_progress(&green);
    waiting["head"] = red["head"].clone();
    github(&server, &waiting, "open", "blocked").await;
    pass().await.unwrap();
    assert!(told("fr").await.is_empty());

    github(&server, &red, "open", "blocked").await;
    pass().await.unwrap();
    pass().await.unwrap();
    let french = told("fr").await;
    assert_eq!(french.len(), 1, "{french:?}");
    for part in [
        "CI en échec",
        "[PR #12](https://github.com/docroms/kronn/pull/12)",
        "`de7cd16`",
        "[`require-ci-label`](https://github.com/DocRoms/Kronn/actions/runs/",
        "étape `Require ci-test label for pull requests`",
        "Premier échec signalé : `This PR has no 'ci-test' label",
    ] {
        assert!(french[0].contains(part), "{part}: {}", french[0]);
    }
    assert!(!french[0].contains("@user"), "red wakes nobody");
    assert!(told("en").await[0].contains("CI failed"));
    assert!(told("alone").await.is_empty(), "a room of no project");

    // A new commit: nothing while it runs, then green, which a human may merge.
    github(&server, &in_progress(&green), "open", "blocked").await;
    pass().await.unwrap();
    assert_eq!(told("fr").await.len(), 1);
    github(&server, &green, "open", "clean").await;
    pass().await.unwrap();
    pass().await.unwrap();
    let french = told("fr").await;
    assert_eq!(french.len(), 2, "{french:?}");
    assert!(french[1].contains("CI verte") && french[1].contains("Contrôles réussis : 28"));
    assert!(french[1].contains("@user"));

    let mut heard = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let WsMessage::PullRequestCiChanged {
            discussion_id, ci, ..
        } = event
        {
            heard.push((discussion_id, ci));
        }
    }
    heard.sort_by_key(|(room, ci)| (ci.as_str(), room.clone()));
    let expected = [
        ("en", CiState::Green),
        ("fr", CiState::Green),
        ("en", CiState::Red),
        ("fr", CiState::Red),
    ];
    assert_eq!(heard, expected.map(|(room, ci)| (room.to_string(), ci)));
    let owed: i64 = state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT (SELECT COUNT(*) FROM messages) - (SELECT COUNT(*) FROM message_no_reply)",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(owed, 0, "nobody owes an answer");
}

#[tokio::test]
async fn a_rerun_of_the_same_commit_is_told_when_it_turns_green() {
    let state = rooms("ci-rerun").await;
    let server = MockServer::start().await;
    let mut red = recorded("red");
    let mut green = recorded("green");
    green["head"] = red["head"].clone();
    github(&server, &red, "open", "blocked").await;
    pass(&state, &server.uri()).await.unwrap();
    assert!(
        messages(&state, "fr").await.is_empty(),
        "already red when it was linked"
    );
    red = in_progress(&green);
    for (payload, count) in [(&red, 0), (&green, 1), (&green, 1)] {
        github(&server, payload, "open", "blocked").await;
        pass(&state, &server.uri()).await.unwrap();
        assert_eq!(messages(&state, "fr").await.len(), count);
    }
    assert!(!messages(&state, "fr").await[0].contains("@user"));
}

#[tokio::test]
async fn an_unreadable_answer_is_never_a_verdict() {
    let state = rooms("ci-unread").await;
    let server = MockServer::start().await;
    let green = recorded("green");
    github(&server, &in_progress(&green), "open", "clean").await;
    pass(&state, &server.uri()).await.unwrap();

    let mut short = green.clone();
    short["check_runs"]["total_count"] = json!(9_999);
    github(&server, &short, "open", "clean").await;
    pass(&state, &server.uri()).await.unwrap();
    short = green.clone();
    short["workflow_runs"]["total_count"] = json!(9_999);
    github(&server, &short, "open", "clean").await;
    pass(&state, &server.uri()).await.unwrap();
    short = green.clone();
    short["status"]["total_count"] = json!(9_999);
    github(&server, &short, "open", "clean").await;
    pass(&state, &server.uri()).await.unwrap();
    // A list the token may not read.
    for refused in ["/status", "/actions/runs", "/check-runs"] {
        github(&server, &green, "open", "clean").await;
        Mock::given(method("GET"))
            .and(wiremock::matchers::path_regex(format!("{refused}$")))
            .respond_with(ResponseTemplate::new(403))
            .with_priority(1)
            .mount(&server)
            .await;
        pass(&state, &server.uri()).await.unwrap();
        assert!(messages(&state, "fr").await.is_empty(), "{refused}");
    }
    server.reset().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&server)
        .await;
    pass(&state, &server.uri()).await.unwrap();
    assert!(messages(&state, "fr").await.is_empty());

    github(&server, &green, "open", "clean").await;
    pass(&state, &server.uri()).await.unwrap();
    assert_eq!(messages(&state, "fr").await.len(), 1);
}

#[tokio::test]
async fn a_closed_or_unlinked_pull_request_is_left_alone() {
    let state = rooms("ci-closed").await;
    let server = MockServer::start().await;
    let green = recorded("green");
    github(&server, &in_progress(&green), "open", "clean").await;
    pass(&state, &server.uri()).await.unwrap();
    github(&server, &green, "closed", "unknown").await;
    pass(&state, &server.uri()).await.unwrap();
    let asked = server.received_requests().await.unwrap().len();
    assert_eq!(asked, 1, "its checks are not read");
    pass(&state, &server.uri()).await.unwrap();
    assert_eq!(server.received_requests().await.unwrap().len(), asked);

    state
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM planning_task_links", [])?;
            Ok(())
        })
        .await
        .unwrap();
    pass(&state, &server.uri()).await.unwrap();
    let left: i64 = state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM pull_request_ci", [], |row| row.get(0))?)
        })
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert!(messages(&state, "fr").await.is_empty());
}

/// Statuses GitHub lists on two pages: the total each page gives, and its ids.
async fn two_pages(pages: [(u64, &[(u64, &str)]); 2]) -> anyhow::Result<(Vec<Value>, Value)> {
    let server = MockServer::start().await;
    for (index, (total, entries)) in pages.into_iter().enumerate() {
        let statuses: Vec<Value> = entries
            .iter()
            .map(|(id, state)| {
                json!({"id": id, "context": id.to_string(), "state": state,
                       "updated_at": "2026-12-01T10:00:00Z"})
            })
            .collect();
        let body = json!({"state": "failure", "total_count": total, "statuses": statuses});
        Mock::given(method("GET"))
            .and(wiremock::matchers::query_param(
                "page",
                (index + 1).to_string(),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    let address = server.uri();
    let client = Client {
        http: github::http_client(),
        api_base: &address,
        token: "fixture",
    };
    client.list("status?", "statuses").await
}

#[tokio::test]
async fn a_failure_on_the_second_page_is_read() {
    let (first, second) = ([(1, "success")], [(2, "failure")]);
    let (statuses, body) = two_pages([(2, &first), (2, &second)]).await.unwrap();
    assert_eq!(statuses.len(), 2);
    let status = json!({"state": body["state"], "statuses": statuses});
    let read = read_checks(&reported(&[], &[], &status), Utc::now());
    assert_eq!(read.state, Some(CiState::Red));
}

#[tokio::test]
async fn a_list_that_changes_between_two_pages_is_not_read() {
    let first = [(1, "success"), (2, "success")];
    let changed: [(u64, &[(u64, &str)]); 4] = [
        (2, &[]),                               // one entry fewer
        (4, &[(3, "success"), (4, "success")]), // one more
        (3, &[(2, "success")]),                 // the same one again
        (3, &[(3, "success"), (4, "success")]), // more than announced
    ];
    for second in changed {
        assert!(
            two_pages([(3, &first), second]).await.is_err(),
            "{second:?}"
        );
    }
}

/// More pull requests than a pass asks about, none of which GitHub answers for:
/// the next pass asks about the others.
#[tokio::test]
async fn an_unreadable_pull_request_does_not_hold_the_others_back() {
    let state = rooms("ci-rotation").await;
    let (first, second) = state
        .db
        .with_conn(|conn| {
            for number in 100..100 + MAX_PULLS_PER_PASS {
                conn.execute(
                    "INSERT INTO planning_task_links (id, task_id, label, url)
                     VALUES (?1, 't', 'PR', 'https://github.com/DocRoms/Kronn/pull/' || ?1)",
                    [number.to_string()],
                )?;
            }
            let mut attempts = Attempts::new();
            let now = Utc::now();
            let first = due(conn, now, &mut attempts)?;
            let later = now + chrono::Duration::minutes(3);
            Ok((first, due(conn, later, &mut attempts)?))
        })
        .await
        .unwrap();
    assert_eq!(first.len(), MAX_PULLS_PER_PASS);
    let asked: Vec<_> = first.iter().map(|linked| &linked.pull).collect();
    assert!(
        !asked.contains(&&second[0].pull),
        "the one left out comes first"
    );
}
