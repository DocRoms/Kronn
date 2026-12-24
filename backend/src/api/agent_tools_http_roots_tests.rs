//! KT-2103: an HTTP agent's file tools in a room follow the room's access.
use super::*;
use crate::models::{TrustLevel, TrustScope};

struct Rooms {
    _temp: tempfile::TempDir,
    own: std::path::PathBuf,
    other: std::path::PathBuf,
    state: AppState,
}

async fn rooms() -> Rooms {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().canonicalize().unwrap();
    let mut paths = Vec::new();
    for name in ["own", "other"] {
        let dir = parent.join(name);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join(".env"), "TOKEN=secret\n").unwrap();
        std::fs::write(dir.join("CLAUDE.md"), "rules\n").unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        paths.push(dir.canonicalize().unwrap());
    }
    let state = super::quick_prompt_tests::state_with_prompts().await;
    let (own, other) = (
        paths[0].to_string_lossy().into_owned(),
        paths[1].to_string_lossy().into_owned(),
    );
    state
        .db
        .with_conn(move |conn| {
            conn.execute("UPDATE projects SET path=?1 WHERE id='a'", [own])?;
            conn.execute("UPDATE projects SET path=?1 WHERE id='b'", [other])?;
            Ok(())
        })
        .await
        .unwrap();
    Rooms {
        own: paths[0].clone(),
        other: paths[1].clone(),
        _temp: temp,
        state,
    }
}

async fn run(executor: &KronnToolExecutor, name: &str, arguments: Value) -> ToolOutcome {
    executor
        .execute(&ToolCall {
            id: name.into(),
            name: name.into(),
            arguments,
        })
        .await
}

fn room(rooms: &Rooms) -> KronnToolExecutor {
    KronnToolExecutor::new(rooms.state.clone(), Some("room-a".into()))
}

async fn set_room(rooms: &Rooms, level: TrustLevel, grant: Option<(&str, &str)>) {
    let grant = grant.map(|(project, access)| (project.to_string(), access.to_string()));
    rooms
        .state
        .db
        .with_conn(move |conn| {
            crate::db::trust::set_level(conn, TrustScope::Room, Some("room-a"), level, "t")?;
            if let Some((project, access)) = grant {
                crate::db::discussion_scope::grant(
                    conn,
                    "room-a",
                    Some(&project),
                    match access.as_str() {
                        "code" => crate::models::discussion_scope::ScopeAccess::Code,
                        _ => crate::models::discussion_scope::ScopeAccess::Read,
                    },
                    crate::models::discussion_scope::ScopeGrantSource::Link,
                    "human",
                    &[],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

fn executor(rooms: &Rooms) -> KronnToolExecutor {
    let mut executor = room(rooms);
    executor.actor_type = Some(AgentType::Ollama);
    executor
}

#[tokio::test]
async fn standard_keeps_the_own_project_and_never_hands_over_a_credential() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Standard, None).await;
    let agent = executor(&rooms);
    assert!(
        run(&agent, "read_file", json!({"path": "src/lib.rs"}))
            .await
            .ok
    );
    let outside = rooms.other.join("src/lib.rs");
    let refused = run(&agent, "read_file", json!({"path": outside})).await;
    assert!(!refused.ok, "{}", refused.content);
    let secret = run(&agent, "read_file", json!({"path": ".env"})).await;
    assert!(!secret.ok, "{}", secret.content);
    // A search never quotes a credential line either.
    let found = run(&agent, "search_text", json!({"query": "TOKEN"})).await;
    assert_eq!(found.content["count"], 0, "{}", found.content);
    let rules = run(
        &agent,
        "write_file",
        json!({"path": "CLAUDE.md", "content": "x"}),
    )
    .await;
    assert!(!rules.ok, "{}", rules.content);
}

#[tokio::test]
async fn a_code_grant_opens_its_project_and_a_read_grant_does_not() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Standard, Some(("b", "code"))).await;
    let agent = executor(&rooms);
    let target = rooms.other.join("src/new.rs");
    let written = run(
        &agent,
        "write_file",
        json!({"path": target, "content": "pub fn x() {}\n"}),
    )
    .await;
    // Below Full access an extra root requires a verified checkout, which
    // Windows cannot provide (docs/operations/windows-boot-gate.md).
    assert_eq!(written.ok, cfg!(unix), "{}", written.content);
    assert_eq!(rooms.other.join("src/new.rs").is_file(), cfg!(unix));
    set_room(&rooms, TrustLevel::Standard, Some(("b", "read"))).await;
    let read = run(
        &agent,
        "read_file",
        json!({"path": rooms.other.join("src/lib.rs")}),
    )
    .await;
    assert_eq!(read.ok, cfg!(unix), "{}", read.content);
    let refused = run(
        &agent,
        "write_file",
        json!({"path": rooms.other.join("src/other.rs"), "content": "x"}),
    )
    .await;
    assert!(!refused.ok, "{}", refused.content);
}

async fn set_discussion(rooms: &Rooms, column: &'static str, value: String) {
    rooms
        .state
        .db
        .with_conn(move |conn| {
            conn.execute(
                &format!("UPDATE discussions SET {column} = ?1 WHERE id = 'room-a'"),
                [value],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// KT-2513 — every refusal of the file tools reads in the room's language: the
/// room shows it, and the agent reads it.
#[tokio::test]
async fn the_file_tools_refuse_in_the_room_language() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Standard, Some(("b", "read"))).await;
    let agent = executor(&rooms);
    let mode = rooms
        .state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT workspace_mode FROM discussions WHERE id = 'room-a'",
                [],
                |row| row.get::<_, String>(0),
            )?)
        })
        .await
        .unwrap();
    for (language, read_only, outside, parent, other_project, worktree) in [
        (
            "fr",
            "est dans un projet ouvert en lecture seule pour vous : seul un accès `code` vous permet de le modifier",
            "est hors des projets que cette discussion vous ouvre",
            "Les chemins parents sont refusés. Réessayez avec le chemin absolu de kronn_retry_path",
            "refusé : `general` appartient à un autre projet (ou à aucun)",
            "refusé : le worktree Isolated est introuvable ou n'a pas pu être vérifié",
        ),
        (
            "en",
            "is in a project opened read-only for you: only a `code` grant lets you edit it",
            "is outside the projects this room opens for you",
            "Parent paths are refused. Retry with the absolute path in kronn_retry_path",
            "refused: `general` belongs to another project (or none)",
            "refused: the Isolated worktree is missing or could not be verified",
        ),
    ] {
        set_discussion(&rooms, "language", language.into()).await;
        let error = |outcome: ToolOutcome| {
            assert!(!outcome.ok, "{}", outcome.content);
            outcome.content["error"].as_str().unwrap_or_default().to_string()
        };
        set_room(&rooms, TrustLevel::Standard, None).await;
        let write = json!({"path": rooms.other.join("src/other.rs"), "content": "x"});
        let refused = error(run(&agent, "write_file", write).await);
        let expected = if cfg!(windows) { outside } else { read_only };
        assert!(refused.contains(expected), "{language}: {refused}");

        set_room(&rooms, TrustLevel::Full, None).await;
        let sibling = run(&agent, "read_file", json!({"path": "../other/src/lib.rs"})).await;
        assert!(sibling.content["kronn_retry_path"].is_string(), "{}", sibling.content);
        let refused = error(sibling);
        assert!(refused.contains(parent), "{language}: {refused}");

        let read = json!({"discussion_id": "general"});
        let refused = error(run(&agent, "disc_read", read).await);
        assert!(refused.contains(other_project), "{language}: {refused}");

        set_discussion(&rooms, "workspace_mode", "Isolated".into()).await;
        let refused = error(run(&agent, "read_file", json!({"path": "src/lib.rs"})).await);
        assert!(refused.contains(worktree), "{language}: {refused}");
        set_discussion(&rooms, "workspace_mode", mode.clone()).await;
    }
}

#[tokio::test]
async fn full_access_reaches_every_registered_project_and_lowering_applies_at_once() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = executor(&rooms);
    let target = rooms.other.join("src/lib.rs");
    assert!(run(&agent, "read_file", json!({"path": target})).await.ok);
    assert!(
        run(&agent, "write_file", json!({"path": "CLAUDE.md", "content": "new\n", "expected_sha256": content_sha(&rooms.own, "CLAUDE.md")}))
            .await
            .ok
    );
    assert!(
        !run(&agent, "read_file", json!({"path": rooms.own.join(".env")}))
            .await
            .ok
    );
    set_room(&rooms, TrustLevel::Standard, None).await;
    assert!(!run(&agent, "read_file", json!({"path": target})).await.ok);
}

#[tokio::test]
async fn full_access_temporarily_supersedes_a_read_grant() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Full, Some(("b", "read"))).await;
    let agent = executor(&rooms);
    let read = run(
        &agent,
        "read_file",
        json!({"path": rooms.other.join("src/lib.rs")}),
    )
    .await;
    assert!(read.ok, "{}", read.content);
    let target = rooms.other.join("notes.txt");
    let written = run(
        &agent,
        "write_file",
        json!({"path": target, "content": "x\n"}),
    )
    .await;
    assert!(written.ok, "{}", written.content);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "x\n");
    set_room(&rooms, TrustLevel::Standard, None).await;
    let refused = run(
        &agent,
        "write_file",
        json!({"path": rooms.other.join("other.txt"), "content": "y"}),
    )
    .await;
    assert!(!refused.ok, "{}", refused.content);
    assert!(!rooms.other.join("other.txt").exists());
}

fn content_sha(root: &std::path::Path, relative: &str) -> String {
    crate::api::agent_workspace_tools::content_sha256(&std::fs::read(root.join(relative)).unwrap())
}

#[tokio::test]
#[cfg(unix)] // creates symlinks through std::os::unix::fs
async fn the_single_root_refuses_credential_files_and_dangling_links() {
    let rooms = rooms().await;
    std::fs::write(rooms.own.join(".env.example"), "TOKEN=\n").unwrap();
    std::os::unix::fs::symlink(rooms.own.join("nowhere"), rooms.own.join("dangling")).unwrap();
    let step = KronnToolExecutor::workflow_executor(
        rooms.state.clone(),
        Some("a".into()),
        "run".into(),
        "step".into(),
        false,
    );
    let audit = KronnToolExecutor::audit_arc_for_step(
        rooms.state.clone(),
        rooms.own.clone(),
        None,
        Vec::new(),
    );
    let mut worker = executor(&rooms);
    worker.worker_room = true;
    for (name, agent) in [("step", &step), ("worker", &worker)] {
        for tool in ["read_file", "git_diff"] {
            let refused = run(agent, tool, json!({"path": ".env"})).await;
            assert!(!refused.ok, "{name} {tool}: {}", refused.content);
        }
        let written = run(agent, "write_file", json!({"path": ".env", "content": "x"})).await;
        assert!(!written.ok, "{name}: {}", written.content);
        assert_eq!(
            std::fs::read_to_string(rooms.own.join(".env")).unwrap(),
            "TOKEN=secret\n"
        );
        assert!(
            run(agent, "read_file", json!({"path": ".env.example"}))
                .await
                .ok,
            "{name}"
        );
        let dangling = run(agent, "read_file", json!({"path": "dangling"})).await;
        assert!(!dangling.ok, "{name}: {}", dangling.content);
        let found = run(agent, "search_text", json!({"query": "TOKEN=secret"})).await;
        assert_eq!(found.content["count"], 0, "{name}: {}", found.content);
    }
    for (tool, arguments) in [
        ("read_file", json!({"path": ".env"})),
        ("read_file", json!({"path": "dangling"})),
    ] {
        let refused = audit
            .execute(&ToolCall {
                id: "r".into(),
                name: tool.into(),
                arguments,
            })
            .await;
        assert!(!refused.ok, "audit: {}", refused.content);
    }
    let example = audit
        .execute(&ToolCall {
            id: "r".into(),
            name: "read_file".into(),
            arguments: json!({"path": ".env.example"}),
        })
        .await;
    assert!(example.ok, "{}", example.content);
}

#[tokio::test]
async fn a_step_an_audit_and_a_worker_room_keep_the_single_root() {
    let rooms = rooms().await;
    let absolute = rooms.other.join("src/lib.rs");
    let step = KronnToolExecutor::workflow_executor(
        rooms.state.clone(),
        Some("a".into()),
        "run".into(),
        "step".into(),
        false,
    );
    let audit = KronnToolExecutor::audit_arc_for_step(
        rooms.state.clone(),
        rooms.own.clone(),
        None,
        Vec::new(),
    );
    let mut worker = executor(&rooms);
    worker.worker_room = true;
    for (name, agent) in [("step", &step), ("worker", &worker)] {
        assert!(
            agent.http_roots(&rooms.own).await.unwrap().is_none(),
            "{name}"
        );
        let refused = run(agent, "read_file", json!({"path": absolute})).await;
        assert!(!refused.ok, "{name}: {}", refused.content);
        assert!(
            run(agent, "read_file", json!({"path": "src/lib.rs"}))
                .await
                .ok,
            "{name}"
        );
    }
    let refused = audit
        .execute(&ToolCall {
            id: "r".into(),
            name: "read_file".into(),
            arguments: json!({"path": absolute}),
        })
        .await;
    assert!(!refused.ok, "{}", refused.content);
}

// Item 9 — the single root (a step, an audit, a worker room) closes what a room's
// own root closes: Git hooks and config, hook managers, direnv, agent settings
// and Kronn's files. A step closes the instruction files too; an audit or a
// worker delivers them.
#[tokio::test]
async fn the_single_root_closes_what_a_room_closes() {
    let rooms = rooms().await;
    std::fs::create_dir_all(rooms.own.join("tools/hooks")).unwrap();
    assert!(std::process::Command::new("git")
        .arg("-C")
        .arg(&rooms.own)
        .args(["config", "core.hooksPath", "tools/hooks"])
        .status()
        .unwrap()
        .success());
    let step: std::sync::Arc<dyn ToolExecutor> =
        std::sync::Arc::new(KronnToolExecutor::workflow_executor(
            rooms.state.clone(),
            Some("a".into()),
            "run".into(),
            "step".into(),
            false,
        ));
    let audit = KronnToolExecutor::audit_arc_for_step(
        rooms.state.clone(),
        rooms.own.clone(),
        None,
        Vec::new(),
    );
    let mut worker = executor(&rooms);
    worker.worker_room = true;
    let worker: std::sync::Arc<dyn ToolExecutor> = std::sync::Arc::new(worker);
    for (name, agent, instructions) in [
        ("step", &step, false),
        ("audit", &audit, true),
        ("worker", &worker, true),
    ] {
        std::fs::create_dir(rooms.own.join(name)).unwrap();
        let write = |path: &str| {
            let agent = agent.clone();
            let path = path.to_string();
            let call = ToolCall {
                id: "w".into(),
                name: "write_file".into(),
                arguments: json!({"path": path, "content": "x"}),
            };
            async move { agent.execute(&call).await }
        };
        for closed in [
            ".husky/pre-commit",
            ".envrc",
            ".claude/settings.json",
            ".git/hooks/pre-commit",
            ".git/config",
            "tools/hooks/pre-commit",
            ".mcp.json",
            "vendor/.git/config",
        ] {
            let before = std::fs::read(rooms.own.join(closed)).ok();
            let refused = write(closed).await;
            assert!(!refused.ok, "{name} {closed}: {}", refused.content);
            assert_eq!(
                std::fs::read(rooms.own.join(closed)).ok(),
                before,
                "{name} {closed}"
            );
        }
        // A new file: overwriting one asks for its receipt, whoever writes.
        let delivered = write(&format!("{name}/AGENTS.md")).await;
        assert_eq!(delivered.ok, instructions, "{name}: {}", delivered.content);
        let open = write(&format!("{name}/new.txt")).await;
        assert!(open.ok, "{name}: {}", open.content);
    }
}

// Argon B RED-1 — a link to a credential file is refused through every path
// tool on the single root, as in a room.
#[tokio::test]
#[cfg(unix)] // creates symlinks through std::os::unix::fs
async fn the_single_root_refuses_a_link_to_a_credential_file() {
    let rooms = rooms().await;
    std::os::unix::fs::symlink(rooms.own.join(".env"), rooms.own.join("notes.txt")).unwrap();
    let step = KronnToolExecutor::workflow_executor(
        rooms.state.clone(),
        Some("a".into()),
        "run".into(),
        "step".into(),
        false,
    );
    let mut worker = executor(&rooms);
    worker.worker_room = true;
    for (name, agent) in [("step", &step), ("worker", &worker)] {
        for tool in ["read_file", "git_diff"] {
            let refused = run(agent, tool, json!({"path": "notes.txt"})).await;
            assert!(!refused.ok, "{name} {tool}: {}", refused.content);
            assert!(
                !refused.content.to_string().contains("TOKEN=secret"),
                "{name} {tool}"
            );
        }
        let found = run(agent, "search_text", json!({"query": "TOKEN=secret"})).await;
        assert_eq!(found.content["count"], 0, "{name}: {}", found.content);
    }
}

// KT-2400 — at Accès complet a room's HTTP agent commits what it wrote, one
// repository per call; below it, git_commit is neither offered nor run.
fn identify(repo: &std::path::Path) {
    for (key, value) in [
        ("user.name", "Kronn test"),
        ("user.email", "test@localhost"),
    ] {
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["config", key, value])
            .status()
            .unwrap()
            .success());
    }
}

fn last_subject(repo: &std::path::Path) -> Option<String> {
    let out = crate::core::cmd::sync_cmd("git", crate::core::child_env::ChildRoute::Tool)
        .arg("-C")
        .arg(repo)
        .args(["log", "-1", "--format=%s"])
        .output()
        .unwrap();
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn room_turn(rooms: &Rooms) -> std::sync::Arc<dyn ToolExecutor> {
    KronnToolExecutor::arc_for_room(
        rooms.state.clone(),
        Some("room-a".into()),
        AgentType::Ollama,
        None,
        None,
    )
    .await
}

fn offers_commit(agent: &std::sync::Arc<dyn ToolExecutor>) -> bool {
    agent
        .catalogue()
        .iter()
        .any(|tool| tool["function"]["name"] == "git_commit")
}

async fn exec(
    agent: &std::sync::Arc<dyn ToolExecutor>,
    name: &str,
    arguments: Value,
) -> ToolOutcome {
    agent
        .execute(&ToolCall {
            id: name.into(),
            name: name.into(),
            arguments,
        })
        .await
}

#[tokio::test]
async fn full_access_commits_in_the_own_repository_and_in_an_opened_one() {
    let rooms = rooms().await;
    identify(&rooms.own);
    identify(&rooms.other);
    set_room(&rooms, TrustLevel::Full, Some(("b", "code"))).await;
    let agent = room_turn(&rooms).await;
    assert!(offers_commit(&agent));
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    std::fs::write(rooms.other.join("notes.md"), "other\n").unwrap();
    let own = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md"], "message": "own notes"}),
    )
    .await;
    assert!(own.ok, "{}", own.content);
    assert_eq!(
        own.content["repository"],
        rooms.own.to_string_lossy().as_ref()
    );
    let other = exec(
        &agent,
        "git_commit",
        json!({"files": [rooms.other.join("notes.md")], "message": "other notes"}),
    )
    .await;
    assert!(other.ok, "{}", other.content);
    assert_eq!(last_subject(&rooms.own).as_deref(), Some("own notes"));
    assert_eq!(last_subject(&rooms.other).as_deref(), Some("other notes"));
    // Only the named file: the rest of the work tree stays uncommitted.
    let status = exec(
        &agent,
        "git_status",
        json!({"path": rooms.other.join("src")}),
    )
    .await;
    assert!(status.ok, "{}", status.content);
    assert_eq!(
        status.content["repository"],
        rooms.other.to_string_lossy().as_ref()
    );
    assert!(status.content["changes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|change| change["path"]
            .as_str()
            .is_some_and(|path| path.starts_with("src"))));
}

#[tokio::test]
async fn below_full_access_git_commit_is_neither_offered_nor_run() {
    let rooms = rooms().await;
    identify(&rooms.own);
    for level in [TrustLevel::Standard, TrustLevel::Trusted] {
        set_room(&rooms, level, Some(("b", "code"))).await;
        let agent = room_turn(&rooms).await;
        assert!(!offers_commit(&agent), "{level:?}");
        std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
        let forged = exec(
            &agent,
            "git_commit",
            json!({"files": ["notes.md"], "message": "forged"}),
        )
        .await;
        assert!(!forged.ok, "{level:?}: {}", forged.content);
        assert_eq!(last_subject(&rooms.own), None, "{level:?}");
    }
    // Launched at Accès complet, lowered before the call: the call is refused.
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    assert!(offers_commit(&agent));
    set_room(&rooms, TrustLevel::Standard, None).await;
    let lowered = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md"], "message": "late"}),
    )
    .await;
    assert!(!lowered.ok, "{}", lowered.content);
    assert_eq!(last_subject(&rooms.own), None);
}

#[tokio::test]
async fn a_full_room_commit_stays_in_one_repository_and_respects_credentials() {
    let rooms = rooms().await;
    identify(&rooms.own);
    identify(&rooms.other);
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    std::fs::write(rooms.other.join("notes.md"), "other\n").unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let both = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md", rooms.other.join("notes.md")], "message": "both"}),
    )
    .await;
    assert!(!both.ok, "{}", both.content);
    assert!(
        both.content
            .to_string()
            .contains("one commit is one repository"),
        "{}",
        both.content
    );
    let secret = exec(
        &agent,
        "git_commit",
        json!({"files": [".env"], "message": "secret"}),
    )
    .await;
    assert!(!secret.ok, "{}", secret.content);
    let stray = tempfile::tempdir().unwrap();
    let outside = exec(
        &agent,
        "git_commit",
        json!({"files": [stray.path().join("x.md")], "message": "outside"}),
    )
    .await;
    assert!(!outside.ok, "{}", outside.content);
    set_room(&rooms, TrustLevel::Full, Some(("b", "read"))).await;
    let read = exec(
        &agent,
        "git_commit",
        json!({"files": [rooms.other.join("notes.md")], "message": "read grant"}),
    )
    .await;
    assert!(read.ok, "{}", read.content);
    assert_eq!(last_subject(&rooms.own), None);
    assert_eq!(last_subject(&rooms.other).as_deref(), Some("read grant"));
}

// Review RED 1 — a run never offered git_commit (a debate round, or launched
// below Accès complet) commits nothing, even once the room is at Accès complet.
#[tokio::test]
async fn a_run_not_offered_git_commit_commits_nothing_at_full_access() {
    let rooms = rooms().await;
    identify(&rooms.own);
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    set_room(&rooms, TrustLevel::Standard, None).await;
    let launched_below = room_turn(&rooms).await;
    set_room(&rooms, TrustLevel::Full, None).await;
    let debate_round = KronnToolExecutor::arc(
        rooms.state.clone(),
        Some("room-a".into()),
        AgentType::Ollama,
        None,
        None,
    );
    for agent in [&launched_below, &debate_round] {
        assert!(!offers_commit(agent));
        let forged = exec(
            agent,
            "git_commit",
            json!({"files": ["notes.md"], "message": "forged"}),
        )
        .await;
        assert!(!forged.ok, "{}", forged.content);
    }
    assert_eq!(last_subject(&rooms.own), None);
}

// Review RED 2 — a folder would commit what lies below it, a credential included.
#[tokio::test]
async fn a_room_commit_names_files_never_a_folder() {
    let rooms = rooms().await;
    identify(&rooms.own);
    std::fs::create_dir_all(rooms.own.join("apps/api")).unwrap();
    std::fs::write(rooms.own.join("apps/api/.env.local"), "TOKEN=x\n").unwrap();
    std::fs::write(rooms.own.join("apps/api/main.rs"), "fn main() {}\n").unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    for folder in ["apps", "apps/api", "."] {
        let refused = exec(
            &agent,
            "git_commit",
            json!({"files": [folder], "message": "folder"}),
        )
        .await;
        assert!(!refused.ok, "{folder}: {}", refused.content);
    }
    assert_eq!(last_subject(&rooms.own), None);
    let file = exec(
        &agent,
        "git_commit",
        json!({"files": ["apps/api/main.rs"], "message": "main"}),
    )
    .await;
    assert!(file.ok, "{}", file.content);
    let tracked = crate::core::cmd::sync_cmd("git", crate::core::child_env::ChildRoute::Tool)
        .arg("-C")
        .arg(&rooms.own)
        .args(["ls-files"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&tracked.stdout).trim(),
        "apps/api/main.rs"
    );
}

// Review YELLOW 1 — a human's unfinished merge is theirs to finish.
#[tokio::test]
async fn a_room_commit_never_finishes_a_merge_in_progress() {
    let rooms = rooms().await;
    identify(&rooms.own);
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&rooms.own)
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    git(&["add", "src/lib.rs"]);
    git(&["commit", "-q", "-m", "base"]);
    let head = crate::core::cmd::sync_cmd("git", crate::core::child_env::ChildRoute::Tool)
        .arg("-C")
        .arg(&rooms.own)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    std::fs::write(rooms.own.join(".git/MERGE_HEAD"), &head.stdout).unwrap();
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let refused = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md"], "message": "during merge"}),
    )
    .await;
    assert!(!refused.ok, "{}", refused.content);
    assert!(
        refused.content.to_string().contains("merge is in progress"),
        "{}",
        refused.content
    );
    assert_eq!(last_subject(&rooms.own).as_deref(), Some("base"));
}

fn git_ok(repo: &std::path::Path, args: &[&str]) {
    assert!(std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .status()
        .unwrap()
        .success());
}

fn tracked(repo: &std::path::Path) -> String {
    let out = crate::core::cmd::sync_cmd("git", crate::core::child_env::ChildRoute::Tool)
        .arg("-C")
        .arg(repo)
        .args(["ls-files"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

// Review round 2 RED — git read a named path as a pattern: a file named `*`
// committed every file of the repository, a credential included.
#[tokio::test]
#[cfg(unix)] // Windows has no file named `*`
async fn a_room_commit_takes_a_path_literally_never_as_a_pattern() {
    let rooms = rooms().await;
    identify(&rooms.own);
    std::fs::create_dir_all(rooms.own.join("apps/api")).unwrap();
    std::fs::write(rooms.own.join("apps/api/.env.local"), "TOKEN=x\n").unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let star = exec(
        &agent,
        "write_file",
        json!({"path": "*", "content": "star\n"}),
    )
    .await;
    assert!(star.ok, "{}", star.content);
    let committed = exec(
        &agent,
        "git_commit",
        json!({"files": ["*"], "message": "star"}),
    )
    .await;
    assert!(committed.ok, "{}", committed.content);
    assert_eq!(tracked(&rooms.own), "*");
    for magic in [":(glob)**", ":/", "apps/*"] {
        let refused = exec(
            &agent,
            "git_commit",
            json!({"files": [magic], "message": "magic"}),
        )
        .await;
        assert!(!refused.ok, "{magic}: {}", refused.content);
    }
    assert_eq!(tracked(&rooms.own), "*");
}

// Review round 2 YELLOW — a deleted folder would commit the deletion of every
// tracked file below it.
#[tokio::test]
async fn a_room_commit_deletes_one_tracked_file_never_a_folder() {
    let rooms = rooms().await;
    identify(&rooms.own);
    git_ok(&rooms.own, &["add", "src/lib.rs"]);
    git_ok(&rooms.own, &["commit", "-q", "-m", "base"]);
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    std::fs::remove_dir_all(rooms.own.join("src")).unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let folder = exec(
        &agent,
        "git_commit",
        json!({"files": ["src", "notes.md"], "message": "folder"}),
    )
    .await;
    assert!(!folder.ok, "{}", folder.content);
    assert_eq!(last_subject(&rooms.own).as_deref(), Some("base"));
    let file = exec(
        &agent,
        "git_commit",
        json!({"files": ["src/lib.rs"], "message": "drop lib"}),
    )
    .await;
    assert!(file.ok, "{}", file.content);
    assert_eq!(tracked(&rooms.own), "");
}

// Argon round 1 RED — git strips the quotes of a quoted name after the checks.
#[tokio::test]
async fn a_room_commit_refuses_a_quoted_path() {
    let rooms = rooms().await;
    identify(&rooms.own);
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    // A file really named `".env"` passes every check, then git would commit `.env`.
    #[cfg(unix)]
    std::fs::write(rooms.own.join("\".env\""), "decoy\n").unwrap();
    for quoted in ["\".\"", "\".env\"", "\"src\""] {
        let refused = exec(
            &agent,
            "git_commit",
            json!({"files": [quoted], "message": "quoted"}),
        )
        .await;
        assert!(!refused.ok, "{quoted}: {}", refused.content);
    }
    assert_eq!(tracked(&rooms.own), "");
}

// Argon round 1 YELLOW — a rebase or a pick left unfinished is the person's too.
#[tokio::test]
async fn a_room_commit_never_lands_in_a_rebase_or_a_pick() {
    let rooms = rooms().await;
    identify(&rooms.own);
    git_ok(&rooms.own, &["add", "src/lib.rs"]);
    git_ok(&rooms.own, &["commit", "-q", "-m", "base"]);
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    for (marker, operation) in [
        ("rebase-merge", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        let at = rooms.own.join(".git").join(marker);
        if marker == "rebase-merge" {
            std::fs::create_dir(&at).unwrap();
        } else {
            std::fs::write(&at, "0000000000000000000000000000000000000000\n").unwrap();
        }
        let refused = exec(
            &agent,
            "git_commit",
            json!({"files": ["notes.md"], "message": "during"}),
        )
        .await;
        assert!(
            refused.content.to_string().contains(operation),
            "{marker}: {}",
            refused.content
        );
        assert!(!refused.ok);
        if at.is_dir() {
            std::fs::remove_dir(&at).unwrap()
        } else {
            std::fs::remove_file(&at).unwrap()
        }
    }
    assert_eq!(last_subject(&rooms.own).as_deref(), Some("base"));
    let file = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md"], "message": "after"}),
    )
    .await;
    assert!(file.ok, "{}", file.content);
}

// Argon round 1 YELLOW — git_status names no credential, as list_files.
#[tokio::test]
async fn git_status_names_no_credential() {
    let rooms = rooms().await;
    identify(&rooms.own);
    git_ok(&rooms.own, &["add", "CLAUDE.md"]);
    git_ok(&rooms.own, &["commit", "-q", "-m", "base"]);
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let status = exec(&agent, "git_status", json!({})).await;
    assert!(status.ok, "{}", status.content);
    let shown = status.content.to_string();
    assert!(shown.contains("src/"), "{shown}");
    assert!(!shown.contains(".env"), "{shown}");
}

// Argon round 2 RED — `./ src` was checked as the file ` src`, then trimmed
// to the folder `src` and committed with what lies below it.
#[tokio::test]
async fn a_room_commit_never_trims_a_checked_path_into_another() {
    let rooms = rooms().await;
    identify(&rooms.own);
    std::fs::write(rooms.own.join("src/.env.local"), "TOKEN=x\n").unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let decoy = exec(
        &agent,
        "write_file",
        json!({"path": " src", "content": "decoy\n"}),
    )
    .await;
    assert!(decoy.ok, "{}", decoy.content);
    for spaced in ["./ src", " src"] {
        let refused = exec(
            &agent,
            "git_commit",
            json!({"files": [spaced], "message": "spaced"}),
        )
        .await;
        assert!(!refused.ok, "{spaced:?}: {}", refused.content);
    }
    assert_eq!(tracked(&rooms.own), "");
}

// Argon round 3 RED — a rename whose source is 1-3 bytes long shifted the
// NUL records: the next entry became its source and `.env` was named. Renames
// are now reported as a deletion and an addition (round 4: a source outside
// the opened folder is never named).
#[tokio::test]
async fn git_status_reads_a_short_rename_source_and_still_names_no_credential() {
    let rooms = rooms().await;
    identify(&rooms.own);
    std::fs::write(rooms.own.join("a"), "a\n").unwrap();
    std::fs::write(rooms.own.join("aé"), "b\n").unwrap();
    git_ok(&rooms.own, &["add", "a", "aé"]);
    git_ok(&rooms.own, &["commit", "-q", "-m", "base"]);
    git_ok(&rooms.own, &["mv", "a", "b.txt"]);
    git_ok(&rooms.own, &["mv", "aé", "c.txt"]);
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let status = exec(&agent, "git_status", json!({})).await;
    assert!(status.ok, "{}", status.content);
    let shown = status.content.to_string();
    let mut changes: Vec<(String, String)> = status.content["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| {
            (
                change["state"].as_str().unwrap().to_string(),
                change["path"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    changes.sort();
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    };
    // `.env`, `src/` and `CLAUDE.md` of the fixture: the credential is not named.
    assert_eq!(
        changes,
        pairs(&[
            ("??", "CLAUDE.md"),
            ("??", "src/"),
            ("A", "b.txt"),
            ("A", "c.txt"),
            ("D", "a"),
            ("D", "aé"),
        ]),
        "{shown}"
    );
}

// Argon round 3 YELLOW — a worker's `./"src` settled on the file `"src`, which
// git unquoted into the folder `src`, committing what lies below it.
#[test]
#[cfg(unix)] // a file named `"src`, which cannot exist on Windows
fn a_worker_commit_refuses_a_path_git_would_unquote_after_settling() {
    let repo = tempfile::tempdir().unwrap();
    git_ok(repo.path(), &["init", "-q"]);
    identify(repo.path());
    std::fs::create_dir(repo.path().join("src")).unwrap();
    std::fs::write(repo.path().join("src/notes.md"), "below\n").unwrap();
    std::fs::write(repo.path().join("\"src"), "decoy\n").unwrap();
    let refused = crate::api::agent_workspace_tools::git_commit_payload_with_hooks(
        repo.path(),
        &["./\"src".to_string()],
        "decoy",
        None,
        Default::default(),
    );
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(tracked(repo.path()), "");
}

// KT-2419 — Ollama named another repository's file by a relative path: it settled
// in the own repository, which had nothing left to commit, and the reason was empty.
#[tokio::test]
async fn a_room_commit_with_no_change_names_the_repository_it_settled_in() {
    let rooms = rooms().await;
    identify(&rooms.own);
    identify(&rooms.other);
    set_room(&rooms, TrustLevel::Full, Some(("b", "code"))).await;
    let agent = room_turn(&rooms).await;
    let catalogue = agent.catalogue();
    let files = catalogue
        .iter()
        .find(|tool| tool["function"]["name"] == "git_commit")
        .and_then(|tool| {
            tool["function"]["parameters"]["properties"]["files"]["description"].as_str()
        })
        .unwrap();
    assert!(files.contains("absolute"), "{files}");
    std::fs::write(rooms.own.join("notes.md"), "own\n").unwrap();
    std::fs::write(rooms.other.join("notes.md"), "other\n").unwrap();
    let first = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md"], "message": "own notes"}),
    )
    .await;
    assert!(first.ok, "{}", first.content);
    let again = exec(
        &agent,
        "git_commit",
        json!({"files": ["notes.md"], "message": "other notes"}),
    )
    .await;
    assert!(!again.ok, "{}", again.content);
    let reason = again.content["error"].as_str().unwrap();
    assert!(
        reason.contains("no change") && reason.contains(rooms.own.to_string_lossy().as_ref()),
        "{reason}"
    );
    assert_eq!(last_subject(&rooms.own).as_deref(), Some("own notes"));
    assert_eq!(last_subject(&rooms.other), None);
}

// KT-2419: Liza edited the API from the front-end room. A relative path
// pointed to a nonexistent file in the front end, even after git_status.
#[tokio::test]
async fn a_room_commit_reports_a_missing_file_in_the_own_repo_and_recovers_in_the_api() {
    let rooms = rooms().await;
    for repo in [&rooms.own, &rooms.other] {
        identify(repo);
        git_ok(repo, &["add", "src/lib.rs"]);
    }
    set_room(&rooms, TrustLevel::Full, Some(("b", "code"))).await;
    let agent = room_turn(&rooms).await;
    let target = rooms.other.join("user.js");
    let write = exec(
        &agent,
        "write_file",
        json!({"path": target, "content": "export const name = 'Liza';"}),
    )
    .await;
    assert!(write.ok, "{}", write.content);
    let refused = exec(
        &agent,
        "git_commit",
        json!({"files": ["user.js"], "message": "profile"}),
    )
    .await;
    assert!(!refused.ok);
    let reason = refused.content["error"].as_str().unwrap();
    assert!(
        reason.contains(rooms.own.to_str().unwrap()) && reason.contains("absolute"),
        "{reason}"
    );
    assert_eq!(last_subject(&rooms.own), None);
    assert_eq!(last_subject(&rooms.other), None);
    let status = exec(&agent, "git_status", json!({"path": rooms.other})).await;
    assert!(status.ok, "{}", status.content);
    assert_eq!(status.content["repository"], json!(rooms.other));
    assert_eq!(write.content["path"], json!(target));
    assert_eq!(write.call.arguments["path"], json!(target));
    let read = exec(&agent, "read_file", json!({"path": target})).await;
    assert!(read.ok, "{}", read.content);
    assert_eq!(read.content["path"], write.content["path"]);
    let retry = exec(
        &agent,
        "git_commit",
        json!({"files": [write.content["path"]], "message": "profile"}),
    )
    .await;
    assert!(retry.ok, "{}", retry.content);
    assert_eq!(last_subject(&rooms.own), None);
    assert_eq!(last_subject(&rooms.other).as_deref(), Some("profile"));
    git_ok(&rooms.other, &["cat-file", "-e", "HEAD:user.js"]);
    for repo in [&rooms.own, &rooms.other] {
        let staged = crate::core::cmd::sync_cmd("git", crate::core::child_env::ChildRoute::Tool)
            .arg("-C")
            .arg(repo)
            .args(["diff", "--name-only", "--cached"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&staged.stdout).trim(), "src/lib.rs");
    }
}

// All six READMEs share a name. A repository supplied like git_status.path
// must never be silently ignored, even when both checkouts have changes.
#[tokio::test]
async fn a_room_commit_obeys_the_status_root_and_never_redirects_a_conflicting_path() {
    let rooms = rooms().await;
    for repo in [&rooms.own, &rooms.other] {
        identify(repo);
        std::fs::write(repo.join("README.md"), "changed").unwrap();
    }
    set_room(&rooms, TrustLevel::Full, Some(("b", "code"))).await;
    let agent = room_turn(&rooms).await;
    let room_tools = agent.catalogue();
    let schema = room_tools
        .iter()
        .find(|t| t["function"]["name"] == "git_commit")
        .unwrap();
    assert_eq!(
        schema["function"]["parameters"]["properties"]["path"]["type"],
        "string"
    );
    let worker = KronnToolExecutor::arc_for_worker_room(
        rooms.state.clone(),
        Some("room-a".into()),
        AgentType::Ollama,
        None,
        None,
        None,
    );
    let worker_tools = worker.catalogue();
    let schema = worker_tools
        .iter()
        .find(|t| t["function"]["name"] == "git_commit")
        .unwrap();
    assert!(schema["function"]["parameters"]["properties"]
        .get("path")
        .is_none());
    let commit = |path: Value, file: Value| {
        exec(
            &agent,
            "git_commit",
            json!({"path": path, "files":[file], "message":"docs"}),
        )
    };
    for (root, file) in [
        (json!(rooms.other), json!(rooms.own.join("README.md"))),
        (json!(rooms.other.join("src")), json!("README.md")),
        (json!(rooms.other), json!(" README.md")),
        (json!(""), json!("README.md")),
        (json!(false), json!("README.md")),
    ] {
        let denied = commit(root, file).await;
        assert!(!denied.ok, "{}", denied.content);
        assert_eq!(last_subject(&rooms.own), None);
        assert_eq!(last_subject(&rooms.other), None);
    }
    let accepted = commit(json!(rooms.other), json!("README.md")).await;
    assert!(accepted.ok, "{}", accepted.content);
    assert_eq!(last_subject(&rooms.own), None);
    assert_eq!(last_subject(&rooms.other).as_deref(), Some("docs"));

    set_room(&rooms, TrustLevel::Full, Some(("b", "read"))).await;
    std::fs::write(rooms.other.join("next.md"), "next").unwrap();
    let accepted = commit(json!(rooms.other), json!("next.md")).await;
    assert!(accepted.ok, "{}", accepted.content);
    assert_eq!(tracked(&rooms.other), "README.md\nnext.md");
    assert_eq!(last_subject(&rooms.own), None);

    set_room(&rooms, TrustLevel::Standard, None).await;
    std::fs::write(rooms.other.join("held.md"), "held").unwrap();
    let denied = commit(json!(rooms.other), json!("held.md")).await;
    assert!(!denied.ok, "{}", denied.content);
    assert_eq!(tracked(&rooms.other), "README.md\nnext.md");
    assert_eq!(last_subject(&rooms.own), None);
}

#[tokio::test]
async fn isolated_workspace_owns_relative_writes_and_commits_even_at_full_access() {
    let rooms = rooms().await;
    identify(&rooms.own);
    git_ok(&rooms.own, &["add", "src/lib.rs"]);
    git_ok(&rooms.own, &["commit", "-qm", "base"]);
    git_ok(&rooms.own, &["branch", "-M", "main"]);
    let wt =
        crate::core::worktree::create_discussion_worktree(&rooms.own, "own", "isolated", "main")
            .unwrap();
    let checkout = std::path::PathBuf::from(&wt.path);
    rooms.state.db.with_conn(move |conn| {
        conn.execute("UPDATE discussions SET workspace_mode='Isolated',workspace_path=?1,worktree_branch=?2 WHERE id='room-a'",[wt.path,wt.branch])?;
        Ok(())
    }).await.unwrap();
    set_room(&rooms, TrustLevel::Full, Some(("b", "code"))).await;
    let agent = room_turn(&rooms).await;
    let write = exec(
        &agent,
        "write_file",
        json!({"path":"test.md","content":"isolated"}),
    )
    .await;
    assert!(write.ok, "{}", write.content);
    assert!(!rooms.own.join("test.md").exists());
    assert!(checkout.join("test.md").exists());
    let committed = exec(
        &agent,
        "git_commit",
        json!({"path":".","files":["test.md"],"message":"worktree"}),
    )
    .await;
    assert!(committed.ok, "{}", committed.content);
    assert_eq!(last_subject(&checkout).as_deref(), Some("worktree"));
    assert_eq!(last_subject(&rooms.own).as_deref(), Some("base"));
    let main_file = rooms.own.join("wrong.md");
    assert!(
        !exec(
            &agent,
            "write_file",
            json!({"path":main_file,"content":"no"})
        )
        .await
        .ok
    );
    assert!(!main_file.exists());
    assert!(
        exec(
            &agent,
            "write_file",
            json!({"path":rooms.other.join("other.md"),"content":"ok"})
        )
        .await
        .ok
    );

    // Revalidate at each call, even if the discussion was valid at launch.
    git_ok(&checkout, &["switch", "-qc", "different"]);
    assert!(
        !exec(
            &agent,
            "write_file",
            json!({"path":"wrong.md","content":"no"})
        )
        .await
        .ok
    );
    rooms
        .state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE discussions SET workspace_path=NULL WHERE id='room-a'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        !exec(
            &agent,
            "write_file",
            json!({"path":"wrong.md","content":"no"})
        )
        .await
        .ok
    );
    assert!(!main_file.exists());
    assert!(!checkout.join("wrong.md").exists());
}

#[tokio::test]
async fn http_prompt_identifies_the_primary_project_separately_from_additional_grants() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Full, Some(("b", "code"))).await;
    let own = rooms.own.clone();
    let prompt = rooms
        .state
        .db
        .with_conn(move |conn| {
            conn.execute("UPDATE projects SET name='cynthia-01' WHERE id='a'", [])?;
            conn.execute("UPDATE projects SET name='cynthia-02' WHERE id='b'", [])?;
            crate::agents::room_reach::http_room_access(conn, "room-a", &AgentType::Ollama, &own)
        })
        .await
        .unwrap()
        .expect("room-a has an Ollama access plan")
        .plan
        .prompt();
    let (own, grants) = prompt.split_once("Granted projects:").unwrap();
    assert!(
        own.contains("cynthia-01") && own.contains("`.`"),
        "{prompt}"
    );
    assert!(
        grants.contains("cynthia-02") && !grants.contains("cynthia-01"),
        "{prompt}"
    );
}

#[tokio::test]
async fn sibling_path_refusal_only_points_to_a_file_in_an_opened_repository() {
    let rooms = rooms().await;
    let agent = executor(&rooms);
    let sibling = "../other/src/lib.rs";
    set_room(&rooms, TrustLevel::Full, None).await;
    let outcome = run(&agent, "read_file", json!({"path":sibling})).await;
    assert!(!outcome.ok);
    let expected = rooms.other.join("src/lib.rs");
    assert_eq!(outcome.content["kronn_retry_path"], json!(expected));
    assert!(run(&agent, "read_file", json!({"path":expected})).await.ok);
    for path in [
        "../other/.env",
        "../other/../other/src/lib.rs",
        "../stray/src/lib.rs",
    ] {
        let refused = run(&agent, "read_file", json!({"path":path})).await;
        assert!(!refused.ok && refused.content.get("kronn_retry_path").is_none());
    }
    set_room(&rooms, TrustLevel::Standard, None).await;
    let refused = run(&agent, "read_file", json!({"path":sibling})).await;
    assert!(!refused.ok && refused.content.get("kronn_retry_path").is_none());
}

#[tokio::test]
async fn lowering_full_access_restores_the_saved_grant_even_for_an_existing_http_turn() {
    for level in [TrustLevel::Standard, TrustLevel::Trusted] {
        for grant in ["read", "code"] {
            let rooms = rooms().await;
            identify(&rooms.own);
            identify(&rooms.other);
            let own = rooms.own.join("notes.md");
            let other = rooms.other.join("notes.md");
            std::fs::write(&own, "primary").unwrap();
            set_room(&rooms, level, Some(("b", grant))).await;
            set_room(&rooms, TrustLevel::Full, None).await;
            let full = room_turn(&rooms).await;
            assert!(offers_commit(&full));
            let written = exec(
                &full,
                "write_file",
                json!({"path": other, "content": "second"}),
            )
            .await;
            assert!(written.ok, "{}", written.content);
            let commit = exec(
                &full,
                "git_commit",
                json!({"files":[other], "message":"during full"}),
            )
            .await;
            assert!(commit.ok, "{}", commit.content);
            assert_eq!(last_subject(&rooms.other).as_deref(), Some("during full"));

            // Leave a real change to commit so a clean worktree cannot make
            // the refusal pass for the wrong reason.
            std::fs::write(&other, "pending").unwrap();
            set_room(&rooms, level, None).await;
            let fresh = room_turn(&rooms).await;
            assert!(!offers_commit(&fresh));
            for (index, agent) in [&full, &fresh].into_iter().enumerate() {
                let read = exec(agent, "read_file", json!({"path": other})).await;
                // After lowering, Windows closes the unverified checkout
                // for both the original turn and the fresh one.
                assert_eq!(read.ok, cfg!(unix), "{}", read.content);
                if read.ok {
                    assert_eq!(
                        read.content["content_sha256"],
                        content_sha(&rooms.other, "notes.md")
                    );
                } else {
                    assert!(
                        read.content.to_string().contains("room_scope"),
                        "{}",
                        read.content
                    );
                }
                let path = rooms.other.join(format!("write-{index}.txt"));
                let write = exec(agent, "write_file", json!({"path": path,"content":"ok"})).await;
                let writable = cfg!(unix) && grant == "code";
                assert_eq!(write.ok, writable, "{level:?} / {grant}: {}", write.content);
                assert_eq!(path.exists(), writable);
                if !write.ok {
                    let reason = write.content.to_string();
                    assert!(reason.contains("room_scope"), "{reason}");
                    assert_eq!(reason.contains("access=code"), cfg!(unix), "{reason}");
                }
                let late = exec(
                    agent,
                    "git_commit",
                    json!({"files":[other], "message":"late"}),
                )
                .await;
                assert!(!late.ok, "{level:?} / {grant}: {}", late.content);
                assert_eq!(last_subject(&rooms.other).as_deref(), Some("during full"));
                assert_eq!(last_subject(&rooms.own), None);
                assert_eq!(std::fs::read_to_string(&own).unwrap(), "primary");
            }
        }
    }
}

async fn check_http_room_worktree(review: bool) {
    let rooms = rooms().await;
    identify(&rooms.own);
    git_ok(&rooms.own, &["add", "src/lib.rs"]);
    git_ok(&rooms.own, &["commit", "-qm", "base"]);
    git_ok(&rooms.own, &["branch", "-M", "main"]);
    let (mode, path, branch) = if review {
        let wt = crate::core::worktree::create_review_worktree(
            &rooms.own, "own", "room-a", "HEAD", None,
        )
        .unwrap();
        ("Review", wt.path, None)
    } else {
        let wt =
            crate::core::worktree::create_discussion_worktree(&rooms.own, "own", "room-a", "main")
                .unwrap();
        ("Isolated", wt.path, Some(wt.branch))
    };
    let checkout = std::path::PathBuf::from(&path);
    std::fs::write(
        rooms.own.join("src/lib.rs"),
        "fn only_in_main_checkout() {}\n",
    )
    .unwrap();
    std::fs::write(rooms.own.join("main-only.txt"), "main\n").unwrap();
    git_ok(&rooms.own, &["add", "src/lib.rs", "main-only.txt"]);
    git_ok(&rooms.own, &["commit", "-qm", "later change on main"]);
    std::fs::write(checkout.join("worktree-only.txt"), "needle_in_worktree\n").unwrap();
    rooms.state.db.with_conn(move |conn| {
        conn.execute("UPDATE discussions SET workspace_mode=?1,workspace_path=?2,worktree_branch=?3 WHERE id='room-a'",rusqlite::params![mode,path,branch])?;
        Ok(())
    }).await.unwrap();
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let read = exec(&agent, "read_file", json!({"path":"src/lib.rs"})).await;
    assert!(read.ok, "{}", read.content);
    assert_eq!(
        read.content["content_sha256"],
        content_sha(&checkout, "src/lib.rs"),
        "{}",
        read.content
    );
    for (name, args) in [
        ("list_files", json!({})),
        ("search_text", json!({"query":"needle_in_worktree"})),
        ("git_status", json!({})),
    ] {
        let result = exec(&agent, name, args).await;
        assert!(result.ok, "{name}: {}", result.content);
        let text = result.content.to_string();
        assert!(
            text.contains("worktree-only.txt") && !text.contains("main-only.txt"),
            "{name}: {text}"
        );
    }
    let history = exec(&agent, "git_log", json!({})).await;
    assert!(history.ok, "{}", history.content);
    assert_eq!(history.content["commits"][0]["subject"], "base");
    let scope = exec(&agent, "room_scope", json!({})).await;
    assert!(scope.ok, "{}", scope.content);
    assert_eq!(scope.content["workspace_root"], json!(checkout));
    // Full access to other repositories must not re-open this project's main checkout.
    let outside = exec(
        &agent,
        "read_file",
        json!({"path": rooms.own.join("main-only.txt")}),
    )
    .await;
    assert!(!outside.ok, "{}", outside.content);
    let sibling = exec(
        &agent,
        "read_file",
        json!({"path": rooms.other.join("src/lib.rs")}),
    )
    .await;
    assert!(sibling.ok, "{}", sibling.content);
    if review {
        git_ok(&checkout, &["switch", "-qc", "unexpected"]);
        let switched = exec(&agent, "read_file", json!({"path":"src/lib.rs"})).await;
        assert!(!switched.ok, "{}", switched.content);
        git_ok(&checkout, &["switch", "--detach"]);
    }
    std::fs::remove_dir_all(&checkout).unwrap();
    let lost = exec(&agent, "read_file", json!({"path":"src/lib.rs"})).await;
    assert!(
        !lost.ok && lost.content.to_string().contains("worktree"),
        "{}",
        lost.content
    );
    assert!(
        !exec(
            &agent,
            "write_file",
            json!({"path":"wrong.txt","content":"lost"})
        )
        .await
        .ok
    );
    assert!(!rooms.own.join("wrong.txt").exists());
}

#[tokio::test]
async fn kt2011_http_reads_the_reviewed_commit_without_the_owners_later_edits() {
    check_http_room_worktree(true).await;
}

#[tokio::test]
async fn kt2011_http_reads_the_isolated_branch_without_the_owners_later_edits() {
    check_http_room_worktree(false).await;
}

#[tokio::test]
async fn kt2011_direct_room_scope_does_not_send_the_host_path() {
    let rooms = rooms().await;
    set_room(&rooms, TrustLevel::Full, None).await;
    let agent = room_turn(&rooms).await;
    let scope = exec(&agent, "room_scope", json!({})).await;
    assert!(scope.ok, "{}", scope.content);
    assert!(scope.content.get("workspace_root").is_none());
}

/// KT-2457 — an audit reads a repository linked to its project, by absolute path
/// or by a search in it, and never writes it nor reads its secrets.
#[cfg(unix)] // checkout identity is a Unix device and inode; native Windows is refused
#[tokio::test]
async fn an_audit_reads_a_linked_repository_and_never_writes_it() {
    let rooms = rooms().await;
    let linked = crate::agents::read_only_repos::VerifiedCheckout::verify(
        &AgentType::Ollama,
        &rooms.own,
        &rooms.other.to_string_lossy(),
    )
    .unwrap();
    std::fs::create_dir(rooms.other.join("docs")).unwrap();
    let audit = |linked| {
        KronnToolExecutor::audit_arc_for_step(
            rooms.state.clone(),
            rooms.own.clone(),
            Some("docs/AGENTS.md"),
            linked,
        )
    };
    let call = |name: &str, arguments: Value| ToolCall {
        id: name.into(),
        name: name.into(),
        arguments,
    };
    let at = |path: &str| rooms.other.join(path).to_string_lossy().into_owned();
    let closed = audit(Vec::new());
    let agent = audit(vec![linked]);
    let read = call("read_file", json!({"path": at("src/lib.rs")}));
    assert!(!closed.execute(&read).await.ok);
    assert!(agent.execute(&read).await.ok);
    let found = agent
        .execute(&call(
            "search_text",
            json!({"path": at(""), "query": "TOKEN"}),
        ))
        .await;
    assert!(
        !found.content.to_string().contains("secret"),
        "{}",
        found.content
    );
    assert!(
        !agent
            .execute(&call("read_file", json!({"path": at(".env")})))
            .await
            .ok
    );
    for path in [
        "src/lib.rs",
        "docs/guide.md",
        "docs/AGENTS.md",
        "docs/.kronn.json",
    ] {
        let write = call("write_file", json!({"path": at(path), "content": "x"}));
        assert!(!agent.execute(&write).await.ok, "{path}");
    }
    assert!(!rooms.other.join("docs/guide.md").exists());

    // A project registered inside it since the step started closes it.
    let nested = rooms.other.join("docs").to_string_lossy().into_owned();
    crate::api::other_projects_fixture::register_project(
        &rooms.state,
        "late",
        "late",
        &nested,
        json!({}),
    )
    .await;
    assert!(!agent.execute(&read).await.ok);
    rooms
        .state
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM projects WHERE id='late'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(agent.execute(&read).await.ok);

    // Replaced by another directory since the step started: dropped.
    std::fs::rename(&rooms.other, rooms.own.with_file_name("moved")).unwrap();
    std::fs::create_dir_all(rooms.other.join("src")).unwrap();
    std::fs::write(rooms.other.join("src/lib.rs"), "planted").unwrap();
    assert!(!agent.execute(&read).await.ok);
}
