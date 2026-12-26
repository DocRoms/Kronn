use super::*;
use serde_json::json;
use wiremock::matchers::{body_partial_json, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ROOM: &str = "room";

fn write(repo: &FsPath, name: &str, content: &str) {
    std::fs::write(repo.join(name), content).unwrap();
}

fn run(repo: &FsPath, args: &[&str]) {
    let done = crate::core::cmd::project_git_cmd() // lane-git-allow: this test's own repository
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?} {done:?}");
}

fn commit(repo: &FsPath, message: &str) -> String {
    run(repo, &["add", "-f", "."]);
    let who = ["-c", "user.name=T", "-c", "user.email=t@example.test"];
    run(repo, &[&who[..], &["commit", "-q", "-m", message]].concat());
    crate::core::worktree::resolve_commit(repo, "HEAD").unwrap()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), &["init", "-q", "-b", "main"]);
    write(dir.path(), "kept.rs", "fn one() {}\n");
    commit(dir.path(), "first");
    dir
}

/// Built at run time: a secret scanner must not find one in this file.
fn token() -> String {
    format!("ghp_{}", "a1B2c3D4e5F6".repeat(3))
}

#[test]
fn a_reviewer_reads_the_change_and_its_files_without_a_secret() {
    let dir = repo();
    let root = dir.path();
    write(
        root,
        "kept.rs",
        &format!("fn one() {{}}\nconst K: &str = \"{}\";\n", token()),
    );
    write(root, ".env", "PASSWORD=hunter2hunter2\n");
    write(root, "server.pem", "private");
    let head = commit(root, "second");
    // What the working folder holds now is not what is reviewed.
    write(root, "kept.rs", "uncommitted");
    let context = build_context(root, &head, None, MAX_CONTEXT_CHARS).unwrap();
    assert!(context.text.contains("+const K"), "{}", context.text);
    assert!(context
        .text
        .contains("===== kept.rs after the change ====="));
    for hidden in [token().as_str(), "hunter2", "private", "uncommitted"] {
        assert!(!context.text.contains(hidden), "{hidden}");
    }
    assert_eq!(context.files_read, 1);
    assert_eq!(
        context.left_out,
        [".env (holds secrets)", "server.pem (holds secrets)"]
    );
    write(root, &token(), &"long line\n".repeat(40));
    let named = commit(root, "third");
    let context_named = build_context(root, &named, None, 300);
    let said = context_named
        .map(|c| c.left_out.join(","))
        .unwrap_or_else(|e| e);
    assert!(
        said.contains("over the size limit") && !said.contains(&token()),
        "{said}"
    );
    let asked = format!("is {} fine?", token());
    assert!(!prompt(&context, GENERAL, Some(&asked)).contains(&token()));
}

#[test]
fn a_base_gives_what_the_branch_adds_and_not_what_main_gained() {
    let dir = repo();
    let root = dir.path();
    run(root, &["checkout", "-q", "-b", "work"]);
    write(root, "mine.rs", "fn mine() {}\n");
    commit(root, "mine");
    run(root, &["checkout", "-q", "main"]);
    write(root, "theirs.rs", "fn theirs() {}\n");
    commit(root, "theirs");
    let context = build_context(root, "work", Some("main"), MAX_CONTEXT_CHARS).unwrap();
    assert!(context.text.contains("fn mine"));
    assert!(!context.text.contains("theirs"));
    // The first commit of a repository has no parent.
    let first = format!("{}^", context.head);
    assert!(build_context(root, &first, None, MAX_CONTEXT_CHARS).is_ok());
    assert!(build_context(root, "--output=x", None, MAX_CONTEXT_CHARS).is_err());
    assert!(build_context(root, "main", Some("main"), MAX_CONTEXT_CHARS)
        .err()
        .unwrap()
        .contains("changes no file"));
}

#[test]
fn what_does_not_fit_is_named() {
    let dir = repo();
    let root = dir.path();
    write(root, "big.rs", &"// line\n".repeat(400));
    write(root, "small.rs", &format!("// {}\n", "s".repeat(100)));
    let head = commit(root, "two");
    let context = build_context(root, &head, None, 300).unwrap();
    assert_eq!(context.left_out, ["big.rs (over the size limit)"]);
    assert_eq!(context.diff_only, ["small.rs"]);
    write(root, "huge.rs", &"x".repeat(MAX_BLOB_BYTES as usize + 1));
    #[cfg(unix)] // Windows cannot hold a newline in a file name
    write(root, "a\nb.rs", "fn odd() {}\n");
    let huge = commit(root, "three");
    let refused = build_context(root, &huge, None, usize::MAX).err().unwrap();
    assert!(
        refused.contains("huge.rs (over the size limit)"),
        "{refused}"
    );
    #[cfg(unix)]
    assert!(refused.contains("a b.rs (unusual name)"), "{refused}");
    let text = prompt(&context, "masking", None);
    assert!(text.contains("big.rs (over the size limit), small.rs (diff only)"));
    assert!(text.contains("in this scope only: masking"));
}

#[test]
fn findings_are_read_wherever_the_model_wrote_them() {
    let one = r#"{"findings": [{"file": "a.rs", "line": 3, "problem": "wrong", "failure_scenario": "s"}]}"#;
    for answer in [
        one.to_string(),
        format!("Here {{it}} is:\n```json\n{one}\n```\nDone."),
    ] {
        let found = read_findings(&answer).unwrap();
        assert_eq!((found.len(), found[0].line), (1, Some(3)), "{answer}");
    }
    assert_eq!(read_findings(r#"{"findings": []}"#), Some(vec![]));
    assert_eq!(read_findings("Nothing is wrong."), None);
    // Unsure: inside another object, twice, or of another shape.
    assert_eq!(read_findings(&format!(r#"{{"example": {one}}}"#)), None);
    assert_eq!(read_findings(&format!("[{one}]")), None);
    assert_eq!(read_findings(&format!("{one} then {one}")), None);
    assert_eq!(read_findings(r#"{"findings": "none"}"#), None);
    // A finding that lacks a field, or leaves it empty, is not one to count.
    let whole = json!({"file": "a", "line": null, "problem": "p", "failure_scenario": "s"});
    let answer = |finding: &serde_json::Value| json!({"findings": [finding]}).to_string();
    assert_eq!(read_findings(&answer(&whole)).unwrap().len(), 1);
    for field in ["file", "line", "problem", "failure_scenario"] {
        let mut partial = whole.clone();
        partial.as_object_mut().unwrap().remove(field);
        assert_eq!(read_findings(&answer(&partial)), None, "{field}");
    }
    let mut empty = whole;
    empty["failure_scenario"] = json!(" ");
    assert_eq!(read_findings(&answer(&empty)), None);
}

#[test]
fn only_a_surely_different_maker_is_independent() {
    let by = |agent_type, model: Option<&str>| AgentIdentity {
        agent_type,
        model: model.map(str::to_string),
    };
    let claude = by(AgentType::ClaudeCode, None);
    assert!(independent(Some(&claude), Some("gemini-4-argon")));
    assert!(!independent(Some(&claude), Some("vertex/claude-opus")));
    assert!(!independent(Some(&claude), Some("fast")));
    assert!(!independent(Some(&claude), Some("deepseek-distill-qwen")));
    assert!(!independent(None, Some("gemini-4-argon")));
    let routed = by(AgentType::ClaudeCode, Some("glm-5"));
    assert!(!independent(Some(&routed), Some("glm-5")));
    assert!(independent(
        Some(&by(AgentType::ClaudeCode, Some("opus"))),
        Some("glm-5")
    ));
    let gemini = by(AgentType::Custom, Some("gemini-4-argon"));
    assert!(!independent(Some(&gemini), Some("gemma-4")));
    assert!(independent(Some(&gemini), Some("glm-5")));
}

/// A room of a project, and one connection to `server`.
async fn state(repo: &FsPath, server: &MockServer) -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let (path, endpoint) = (repo.to_string_lossy().into_owned(), server.uri());
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p', 'Project', ?1, datetime('now'), datetime('now'))",
            [path],
        )?;
        for (id, project) in [(ROOM, Some("p")), ("alone", None)] {
            conn.execute(
                "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at)
                 VALUES (?1, ?2, 'Room', 'ClaudeCode', 'en', datetime('now'), datetime('now'))",
                rusqlite::params![id, project],
            )?;
        }
        conn.execute(
            "INSERT INTO external_api_connections
                 (id, display_name, mention_alias, credential_slug, origin_preset, endpoint)
             VALUES ('c', 'C', 'c', 'c', 'other', ?1)",
            [endpoint],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn answers(server: &MockServer, model: &str, response: ResponseTemplate) {
    Mock::given(path("/v1/chat/completions"))
        .and(body_partial_json(json!({"model": model})))
        .respond_with(response)
        .mount(server)
        .await;
}

fn says(content: &str) -> ResponseTemplate {
    served_by(None, content)
}

fn served_by(model: Option<&str>, content: &str) -> ResponseTemplate {
    let frame = json!({"model": model, "choices": [{"index": 0, "delta": {"content": content}, "finish_reason": "stop"}]});
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(format!("data: {frame}\n\ndata: [DONE]\n\n"))
}

async fn start(
    state: &AppState,
    room: &str,
    body: serde_json::Value,
) -> Result<ReviewView, Refusal> {
    let requester = AgentIdentity {
        agent_type: AgentType::ClaudeCode,
        model: None,
    };
    request(
        state,
        room,
        Some(requester),
        serde_json::from_value(body).unwrap(),
    )
    .await
}

#[tokio::test]
async fn reviewers_answer_together_and_only_a_named_fallback_replaces_one() {
    let dir = repo();
    let server = MockServer::start().await;
    let found = r#"{"findings": [{"file": "kept.rs", "line": 1, "problem": "p", "failure_scenario": "s"}]}"#;
    answers(&server, "gemini-good", says(found)).await;
    answers(&server, "glm-prose", says("All fine to me.")).await;
    answers(
        &server,
        "gone",
        ResponseTemplate::new(404).set_body_string("no such model"),
    )
    .await;
    let state = state(dir.path(), &server).await;
    let to = |model: &str| json!({"target": "http:c", "model": model});
    let mut replaced = to("gone");
    replaced["fallbacks"] = json!([to("gemini-good")]);
    let view = start(
        &state,
        ROOM,
        json!({"head": "main", "angle": "masking", "reviewers": [
            to("gemini-good"), to("glm-prose"), replaced, to("gone"), {"target": "agent:codex"},
        ]}),
    )
    .await
    .unwrap();
    assert_eq!(
        (view.status.as_str(), view.angle.as_str()),
        ("done", "masking")
    );
    let facts: Vec<_> = view
        .reviewers
        .iter()
        .map(|r| {
            (
                r.status.as_str(),
                r.findings.len(),
                r.failed.len(),
                r.independent,
            )
        })
        .collect();
    assert_eq!(
        facts,
        [
            ("answered", 1, 0, true),
            ("unreadable", 0, 0, false),
            ("answered", 1, 1, true),
            ("failed", 0, 1, false),
            ("failed", 0, 1, false),
        ]
    );
    assert_eq!(view.reviewers[1].text.as_deref(), Some("All fine to me."));
    assert_eq!(
        view.reviewers[2].model.model.as_deref(),
        Some("gemini-good")
    );
    let refused = &view.reviewers[4].failed[0].reason;
    assert!(refused.contains("tools of its own"), "{refused}");

    // No reviewer was offered a tool.
    for sent in server.received_requests().await.unwrap() {
        let body: serde_json::Value = serde_json::from_slice(&sent.body).unwrap();
        assert!(body.get("tools").is_none(), "{body}");
    }
    // Another feature reads the proof without the text of the review.
    let id = view.review_id.clone();
    let rows: Vec<(String, i64, bool)> = state
        .db
        .with_read_conn(move |conn| {
            let mut read = conn.prepare(
                "SELECT w.status, w.findings_count, w.independent FROM review_request_reviewers w
                 JOIN review_requests r ON r.id = w.review_id
                 WHERE r.id = ?1 AND r.project_id = 'p' AND r.status = 'done'
                   AND r.requested_by = 'ClaudeCode' AND length(r.tree_sha) = 40
                 ORDER BY w.position",
            )?;
            let rows = read.query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
        .unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[2], ("answered".to_string(), 1, true));
    // Read again, from its own discussion only.
    let again = json!({"review_id": view.review_id});
    assert_eq!(
        start(&state, ROOM, again.clone()).await.unwrap().status,
        "done"
    );
    assert!(start(&state, "alone", again).await.is_err());
}

#[tokio::test]
async fn who_asks_is_read_from_the_session_that_joined() {
    let dir = repo();
    let server = MockServer::start().await;
    let state = state(dir.path(), &server).await;
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussion_sessions (disc_id, agent_type, session_id, role, status, joined_at)
                 VALUES (?1, 'Codex', 'here', 'peer', 'active', datetime('now')),
                        ('alone', 'Codex', 'elsewhere', 'peer', 'active', datetime('now')),
                        (?1, 'Codex', 'gone', 'peer', 'left', datetime('now'))",
                [ROOM],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let asks = |session: &str| joined_agent(&state, ROOM, session.to_string());
    assert_eq!(asks("here").await.unwrap().agent_type, AgentType::Codex);
    for unknown in ["elsewhere", "gone", "invented"] {
        assert!(asks(unknown).await.is_none(), "{unknown}");
    }
}

#[tokio::test]
async fn an_alias_gives_the_model_that_really_answered() {
    let dir = repo();
    let server = MockServer::start().await;
    let fine = r#"{"findings": []}"#;
    answers(
        &server,
        "gemini-alias",
        served_by(Some("claude-opus"), fine),
    )
    .await;
    answers(&server, "the-tier", served_by(Some("the-tier"), fine)).await;
    let state = state(dir.path(), &server).await;
    state
        .db
        .with_conn(|conn| {
            let set = "UPDATE external_api_connections SET default_model = 'the-tier'";
            Ok(conn.execute(set, [])?)
        })
        .await
        .unwrap();
    let view = start(
        &state,
        ROOM,
        json!({"head": "main", "reviewers": [
            {"target": "http:c", "model": "gemini-alias"}, {"target": "http:c"},
        ]}),
    )
    .await
    .unwrap();
    let [alias, tier] = &view.reviewers[..] else {
        panic!("{view:?}")
    };
    assert_eq!(alias.served_model.as_deref(), Some("claude-opus"));
    assert!(!alias.independent, "the requester is Claude too");
    assert_eq!(tier.model.model.as_deref(), Some("the-tier"));
    assert_eq!(
        (tier.status.as_str(), tier.served_model.as_deref()),
        ("answered", None)
    );
}

#[tokio::test]
async fn no_secret_comes_back_in_an_answer_or_a_refusal() {
    let dir = repo();
    let server = MockServer::start().await;
    let found = format!(
        r#"{{"findings": [{{"file": "a", "line": null, "problem": "{} is public", "failure_scenario": "s"}}]}}"#,
        token()
    );
    answers(&server, "finds", says(&found)).await;
    answers(&server, "talks", says(&format!("I saw {}", token()))).await;
    let state = state(dir.path(), &server).await;
    state
        .db
        .with_conn(|conn| {
            Ok(conn.execute(
                "INSERT INTO external_api_connections
                     (id, display_name, mention_alias, credential_slug, origin_preset)
                 VALUES ('empty', 'E', 'e', 'e', 'litellm')",
                [],
            )?)
        })
        .await
        .unwrap();
    let view = start(
        &state,
        ROOM,
        json!({"head": "main", "reviewers": [
            {"target": "http:c", "model": "finds"}, {"target": "http:c", "model": "talks"},
            {"target": "http:empty", "model": "m"},
        ]}),
    )
    .await
    .unwrap();
    assert_eq!(view.reviewers[0].findings.len(), 1);
    assert_eq!(view.reviewers[1].status, "unreadable");
    assert!(view.reviewers[2].failed[0].reason.contains("no address"));
    assert!(!serde_json::to_string(&view).unwrap().contains(&token()));
    let one = json!([{"target": "http:c", "model": "finds"}]);
    let head = json!({"head": token(), "reviewers": one});
    let (_, refusal) = start(&state, ROOM, head).await.unwrap_err();
    assert!(!refusal.contains(&token()), "{refusal}");
}

#[tokio::test]
async fn a_request_that_cannot_run_starts_nothing() {
    let dir = repo();
    let server = MockServer::start().await;
    let state = state(dir.path(), &server).await;
    let one = json!([{"target": "http:c", "model": "m"}]);
    let many: Vec<_> = (0..=MAX_REVIEWERS).map(|_| one[0].clone()).collect();
    for (room, body, why) in [
        (
            "alone",
            json!({"head": "main", "reviewers": one}),
            "bound to a project",
        ),
        (ROOM, json!({"reviewers": one}), "`head` is required"),
        (ROOM, json!({"head": "main", "reviewers": []}), "reviewers"),
        (
            ROOM,
            json!({"head": "main", "reviewers": many}),
            "reviewers",
        ),
        (
            ROOM,
            json!({"head": "nowhere", "reviewers": one}),
            "nowhere",
        ),
        (
            ROOM,
            json!({"head": "main", "angle": "a\nb", "reviewers": one}),
            "`angle`",
        ),
    ] {
        let (_, refusal) = start(&state, room, body).await.unwrap_err();
        assert!(refusal.contains(why), "{refusal}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_review_cut_by_a_stop_of_kronn_says_so() {
    let dir = repo();
    let server = MockServer::start().await;
    let state = state(dir.path(), &server).await;
    let view = ReviewView {
        review_id: "cut".into(),
        status: "running".into(),
        head: "h".into(),
        base: "b".into(),
        angle: GENERAL.into(),
        reviewers: vec![],
        files_read: 0,
        left_out: vec![],
        diff_only: vec![],
    };
    let asked = Asked {
        discussion_id: ROOM.into(),
        project_id: "p".into(),
        tree: "t".into(),
        requester: None,
    };
    insert(&state, &asked, &view).await.unwrap();
    let read = |wait: u64| start(&state, ROOM, json!({"review_id": "cut", "wait_secs": wait}));
    assert_eq!(read(0).await.unwrap().status, "interrupted");
    let here = Running::enter("cut");
    assert_eq!(read(0).await.unwrap().status, "running");
    drop(here);
    assert_eq!(read(5).await.unwrap().status, "interrupted");
}
