use super::super::tests::{
    github as mock_pull, in_progress, messages, pass, recorded, rooms, rooms_with_db, test_app,
};
use super::*;
use crate::api::disc_invite::{wait_for_peer, WaitForPeerQuery};
use crate::db::{discussion_sessions, Database};
use axum::extract::{Path, Query, State};
use serde_json::json;
use wiremock::{matchers::path, Mock, MockServer, ResponseTemplate};

fn subscribe(
    conn: &Connection,
    room: &str,
    credential: &str,
    spec: &str,
) -> anyhow::Result<Option<String>> {
    match register(conn, room, credential, spec, None)? {
        Registration::Complete(id) => Ok(id),
        Registration::Check(_) => bail!("unexpected GitLab check"),
    }
}

fn join(conn: &Connection, session: &str) -> anyhow::Result<i64> {
    let id = discussion_sessions::create_session(conn, "en", "Codex", Some(session), "peer")?;
    conn.execute(
        "UPDATE discussion_sessions SET resume_token_hash=?2 WHERE id=?1",
        params![id, discussion_sessions::sha256_hex(session)],
    )?;
    Ok(id)
}

async fn wait(
    state: crate::AppState,
    session: &str,
    timeout: u64,
) -> crate::api::disc_invite::WaitForPeerResponse {
    wait_for_peer(
        State(state),
        Path("en".to_string()),
        Query(WaitForPeerQuery {
            since_sort_order: Some(-1),
            timeout_secs: Some(timeout),
            exclude_agent_type: Some("Codex".into()),
            session_id: Some(session.into()),
            conversation_id: None,
            ack_awareness_upto: None,
        }),
    )
    .await
    .0
    .data
    .unwrap()
}

async fn review(server: &MockServer, id: i64) {
    Mock::given(path("/repos/docroms/kronn/pulls/12/reviews"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!([{"id":id,"state":"APPROVED"}])),
        )
        .mount(server)
        .await;
}

#[tokio::test]
async fn explicit_pull_wakes_the_waiting_cli_once_and_shares_linked_checks() {
    let state = rooms("explicit-pull").await;
    let seat = state
        .db
        .with_conn(|conn| {
            let seat = join(conn, "first")?;
            join(conn, "sibling")?;
            let id = subscribe(conn, "en", "first", "pr:12")?;
            assert_eq!(subscribe(conn, "en", "first", "pr:12")?, id);
            assert!(subscribe(conn, "fr", "first", "pr:12")?.is_none());
            assert!(subscribe(conn, "en", "fake", "pr:12")?.is_none());
            assert!(subscribe(conn, "en", "first", "pr:../1").is_err());
            assert_eq!(list(conn, "en")?.len(), 1);
            Ok(seat)
        })
        .await
        .unwrap();
    let server = MockServer::start().await;
    let address = server.uri();
    let (red, green) = (recorded("red"), recorded("green"));
    let mut pending = in_progress(&green);
    pending["head"] = red["head"].clone();
    mock_pull(&server, &pending, "open", "blocked").await;
    review(&server, 1).await;
    pass(&state, &address).await.unwrap();
    assert_eq!(
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|req| req.url.path().ends_with("/pulls/12"))
            .count(),
        1
    );
    let waiting = tokio::spawn(wait(state.clone(), "first", 6));
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    assert!(!waiting.is_finished());
    mock_pull(&server, &red, "open", "blocked").await;
    review(&server, 1).await;
    pass(&state, &address).await.unwrap();
    let answer = waiting.await.unwrap();
    assert_eq!(answer.messages.len(), 1);
    let turn = &answer.messages[0];
    assert!(turn.addressed_to_caller && turn.no_reply_expected);
    assert_eq!(turn.targets[0].cli_session_id, Some(seat));
    assert_eq!(turn.content.matches("[PR #12]").count(), 1);
    assert!(
        turn.content.contains("require-ci-label") && turn.content.contains("https://github.com/")
    );
    assert!(wait(state.clone(), "sibling", 0).await.messages.is_empty());
    // An intervening pending observation and an identical failure (label rerun).
    mock_pull(&server, &pending, "open", "blocked").await;
    review(&server, 1).await;
    pass(&state, &address).await.unwrap();
    mock_pull(&server, &red, "open", "blocked").await;
    review(&server, 1).await;
    pass(&state, &address).await.unwrap();
    assert_eq!(messages(&state, "en").await.len(), 1);
    // New SHA, same failure. A new review without any CI change is separate.
    let mut next = red.clone();
    next["head"] = json!("c".repeat(40));
    mock_pull(&server, &next, "open", "blocked").await;
    review(&server, 1).await;
    pass(&state, &address).await.unwrap();
    mock_pull(&server, &next, "open", "blocked").await;
    review(&server, 2).await;
    pass(&state, &address).await.unwrap();
    pass(&state, &address).await.unwrap();
    let heard = messages(&state, "en").await;
    assert_eq!(heard.len(), 3);
    assert!(heard[1].contains("new commit"));
    assert!(heard[2].contains("new review"));
    mock_pull(&server, &next, "closed", "blocked").await;
    pass(&state, &address).await.unwrap();
    assert!(state
        .db
        .with_conn(|c| list(c, "en"))
        .await
        .unwrap()
        .is_empty());
    assert_eq!(messages(&state, "en").await.len(), 4);
}

#[tokio::test]
async fn follows_survive_database_restart_stop_with_their_room_and_ignore_late_replies() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("db.sqlite");
    let state = rooms_with_db("explicit-restart", Database::open_path(&path).unwrap()).await;
    let original = state
        .db
        .with_conn(|conn| {
            join(conn, "returning")?;
            subscribe(conn, "en", "returning", "pr:23")?;
            let (target, ids) = due(conn)?.pop_first().context("missing target")?;
            let reading = Reading {
                target,
                ids,
                snapshot: Snapshot {
                    head: "a".repeat(40),
                    verdict: Some("green"),
                    ..Default::default()
                },
            };
            reading.post(conn, reading.record(conn)?)?;
            Ok(reading)
        })
        .await
        .unwrap();
    drop(state);
    let state = test_app(Database::open_path(&path).unwrap());
    state
        .db
        .with_conn(move |conn| {
            let mut reading = original;
            assert_eq!(list(conn, "en")?.len(), 1);
            assert!(reading.record(conn)?.is_empty());
            reading.snapshot.closed = Some("merged");
            reading.post(conn, reading.record(conn)?)?;
            assert!(list(conn, "en")?.is_empty());
            let Some(id) = subscribe(conn, "en", "returning", "run:32")? else {
                bail!("no subscription")
            };
            let (target, ids) = due(conn)?.pop_first().context("missing target")?;
            assert!(!stop(conn, "fr", &id)?);
            assert!(stop(conn, "en", &id)?);
            let late = Reading {
                target,
                ids,
                snapshot: Snapshot {
                    head: "b".repeat(40),
                    verdict: Some("green"),
                    ..Default::default()
                },
            };
            assert!(late.record(conn)?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
    let turns = messages(&state, "en").await;
    assert_eq!(turns.len(), 2);
    assert!(turns[1].contains("merged"));
}

#[tokio::test]
async fn standalone_runs_report_the_final_result_and_failure_links_once() {
    let state = rooms("explicit-runs").await;
    state
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM planning_task_links", [])?;
            join(conn, "runner")?;
            for spec in ["run:123456789012", "run:24"] {
                subscribe(conn, "en", "runner", spec)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let server = MockServer::start().await;
    for (id, result) in [(123456789012_i64, "success"), (24, "failure")] {
        Mock::given(path(format!("/repos/docroms/kronn/actions/runs/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"head_sha":"c".repeat(40),"status":"completed","conclusion":result}),
            ))
            .mount(&server)
            .await;
    }
    Mock::given(path("/repos/docroms/kronn/actions/runs/24/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"total_count":2,"jobs":[
            {"id":35,"name":"linux","conclusion":"failure","html_url":"https://github.com/docroms/kronn/actions/runs/24/job/35?token=hidden"},
            {"id":36,"name":"mac","conclusion":"failure","html_url":"https://unrelated.invalid/secret"}
        ]}))).mount(&server).await;
    pass(&state, &server.uri()).await.unwrap();
    pass(&state, &server.uri()).await.unwrap();
    let turns = messages(&state, "en").await;
    assert_eq!(turns.len(), 2);
    let result = turns.join(" ");
    for part in [
        "CI passed",
        "CI failed",
        "linux",
        "mac",
        "/24/job/35",
        "/runs/36",
    ] {
        assert!(result.contains(part), "{result}");
    }
    assert!(!result.contains("hidden") && !result.contains("unrelated"));
    assert!(state
        .db
        .with_conn(|c| list(c, "en"))
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn gitlab_uses_project_namespace_and_pipeline_jobs_via_the_same_subscription() {
    let state = rooms("explicit-gitlab").await;
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE projects SET repo_url='git@gitlab.com:team/sub/repo.git'",
                [],
            )?;
            join(conn, "lab")?;
            Ok(())
        })
        .await
        .unwrap();
    subscribe_with(&state.db, "en".into(), "lab".into(), "pr:12".into(), |r| {
        r.host() == "gitlab.com"
    })
    .await
    .unwrap();
    state
        .db
        .with_conn(|conn| {
            let (target, ids) = due(conn)?.pop_first().context("missing target")?;
            assert_eq!(
                target.url(),
                "https://gitlab.com/team/sub/repo/-/merge_requests/12"
            );
            let snapshot = forge::gitlab(&target, |endpoint| {
                assert!(endpoint.starts_with("projects/team%2Fsub%2Frepo/"));
                Ok(if endpoint.ends_with("merge_requests/12") {
                    json!({"state":"opened","project_id":2,"sha":"abc",
                       "head_pipeline":{"id":21,"status":"failed","sha":"abc","project_id":2}})
                } else if endpoint.contains("/notes?") {
                    json!([{"id":13,"system":true},{"id":11,"system":false}])
                } else {
                    assert!(endpoint.contains("/pipelines/21/jobs?"));
                    json!([{"id":32,"name":"compile","status":"failed"}])
                })
            })?;
            assert_eq!(snapshot.review.as_deref(), Some("11"));
            let reading = Reading {
                target,
                ids,
                snapshot,
            };
            reading.post(conn, reading.record(conn)?)?;
            let merged = forge::gitlab(&reading.target, |_| {
                Ok(json!({"state":"merged","sha":"abc"}))
            })?;
            let reading = Reading {
                snapshot: merged,
                ..reading
            };
            reading.post(conn, reading.record(conn)?)?;
            assert!(list(conn, "en")?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
    let turns = messages(&state, "en").await;
    assert_eq!(turns.len(), 2);
    assert!(turns[0].contains("compile") && turns[0].contains("/-/jobs/32"));
}

#[tokio::test]
async fn one_read_and_turn_for_two_followers_with_different_cursors() {
    let state = rooms("explicit-shared").await;
    state
        .db
        .with_conn(|conn| {
            let first = join(conn, "older")?;
            let second = join(conn, "later")?;
            subscribe(conn, "en", "older", "pr:43")?;
            let (target, ids) = due(conn)?.pop_first().context("missing target")?;
            let baseline = Reading {
                target,
                ids,
                snapshot: Snapshot {
                    head: "abc".into(),
                    review: Some("12".into()),
                    ..Default::default()
                },
            };
            assert!(baseline.record(conn)?.is_empty());
            subscribe(conn, "en", "later", "pr:43")?;
            let mut batch = due(conn)?;
            assert_eq!(batch.len(), 1);
            let (target, mut ids) = batch.pop_first().context("missing target")?;
            assert_eq!(ids.len(), 2);
            // Deliberately visit the subscriber without a baseline first.
            if ids[0] == baseline.ids[0] {
                ids.reverse();
            }
            unavailable(conn, &ids)?;
            assert!(list(conn, "en")?.iter().all(|f| f.unavailable));
            let reading = Reading {
                target,
                ids,
                snapshot: Snapshot {
                    head: "def".into(),
                    verdict: Some("green"),
                    review: Some("13".into()),
                    ..Default::default()
                },
            };
            let notices = reading.record(conn)?;
            assert_eq!(notices.len(), 1);
            let targets = &notices["en"].targets;
            assert_eq!(targets.len(), 2);
            for id in [first, second] {
                assert!(targets
                    .iter()
                    .any(|target| target.cli_session_id == Some(id)));
            }
            reading.post(conn, notices)?;
            assert!(reading.record(conn)?.is_empty());
            let public = serde_json::to_string(&list(conn, "en")?)?;
            for private in [
                "older",
                "later",
                "/nowhere",
                "resume_token",
                "cli_session_id",
            ] {
                assert!(!public.contains(private));
            }
            assert!(list(conn, "en")?.iter().all(|f| !f.unavailable));
            conn.execute("UPDATE discussions SET archived=1 WHERE id='en'", [])?;
            assert!(due(conn)?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
    let turns = messages(&state, "en").await;
    assert_eq!(turns.len(), 1);
    for fact in ["new commit", "new review", "CI passed"] {
        assert!(turns[0].contains(fact));
    }
}

#[tokio::test]
async fn bounded_batches_rotate_even_when_the_first_page_is_unavailable() {
    let state = rooms("explicit-bound").await;
    state
        .db
        .with_conn(|conn| {
            join(conn, "watcher")?;
            for n in 1..=64 {
                subscribe(conn, "en", "watcher", &format!("run:{n}"))?;
            }
            assert!(subscribe(conn, "en", "watcher", "pr:100").is_err());
            assert!(subscribe(conn, "en", "watcher", "run:1")?.is_some());
            let mut visited = std::collections::BTreeSet::new();
            for _ in 0..3 {
                let batch = due(conn)?;
                assert_eq!(batch.len(), MAX_PULLS_PER_PASS);
                for (target, ids) in batch {
                    visited.insert(target.number);
                    unavailable(conn, &ids)?;
                }
            }
            assert_eq!(visited.len(), 64);
            conn.execute(
                "UPDATE projects SET repo_url='https://gitlab.com/team/other.git'",
                [],
            )?;
            assert!(list(conn, "en")?.is_empty());
            assert!(due(conn)?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn self_hosted_gitlab_requires_the_project_host_login_and_pins_all_links() {
    let state = rooms("explicit-private").await;
    state.db.with_conn(|conn| {
        conn.execute("UPDATE projects SET repo_url='https://code.example.test:8443/group/sub/service.git'",[])?;
        join(conn, "private")?;
        Ok(())
    }).await.unwrap();
    let denied = subscribe_with(
        &state.db,
        "en".into(),
        "private".into(),
        "run:21".into(),
        |r| {
            assert_eq!(r.host(), "code.example.test:8443");
            false
        },
    )
    .await
    .unwrap_err();
    assert!(denied
        .to_string()
        .contains("glab auth status --hostname code.example.test:8443"));
    assert!(state
        .db
        .with_conn(|conn| list(conn, "en"))
        .await
        .unwrap()
        .is_empty());
    subscribe_with(
        &state.db,
        "en".into(),
        "private".into(),
        "run:21".into(),
        |r| r.host() == "code.example.test:8443",
    )
    .await
    .unwrap();
    state
        .db
        .with_conn(|conn| {
            let (target, ids) = due(conn)?.pop_first().context("missing target")?;
            assert_eq!(
                target.url(),
                "https://code.example.test:8443/group/sub/service/-/pipelines/21"
            );
            let snapshot = forge::gitlab(&target, |endpoint| {
                assert!(endpoint.starts_with("projects/group%2Fsub%2Fservice/pipelines/21"));
                Ok(if endpoint.contains("/jobs?") {
                    json!([{"id":32,"name":"compile","status":"failed"}])
                } else {
                    json!({"id":21,"sha":"abc","status":"failed"})
                })
            })?;
            let reading = Reading {
                target,
                ids,
                snapshot,
            };
            reading.post(conn, reading.record(conn)?)?;
            Ok(())
        })
        .await
        .unwrap();
    let turns = messages(&state, "en").await;
    assert_eq!(turns.len(), 1);
    assert!(turns[0].contains("https://code.example.test:8443/group/sub/service/-/jobs/32"));
    assert!(!turns[0].contains("gitlab.com"));
}

#[test]
fn private_gitlab_normalizes_ssh_and_rejects_malformed_hosts() {
    for remote in [
        "git@code.example.test:team/repo.git",
        "ssh://git@code.example.test:2222/team/repo.git",
    ] {
        assert_eq!(
            repository(remote),
            Some((
                Forge::Gitlab("code.example.test".into()),
                "team/repo".into()
            ))
        );
    }
    for remote in [
        "https://--help/team/repo",
        "https://bad host/team/repo",
        "https://lab.invalid:0/team/repo",
        "https://lab.invalid/team/../repo",
        "https://lab.invalid/team/repo?x=1",
        "https://lab.invalid/team/repo@other/path/slug",
    ] {
        assert!(repository(remote).is_none(), "{remote}");
    }
}
