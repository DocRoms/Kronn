use super::*;
use crate::api::other_projects_fixture::{fresh_state, register_project};
use crate::models::{TrustLevel, TrustScope};
use crate::AppState;
use serde_json::json;

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    state: AppState,
}

fn repo(path: &Path) {
    std::fs::create_dir_all(path.join("docs")).unwrap();
    std::fs::write(path.join("docs/AGENTS.md"), "# Entry\n").unwrap();
    let out = crate::core::cmd::git_cmd()
        .arg("init")
        .arg("-q")
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success());
}

impl Fixture {
    /// The audited project `work`, linked to `links` (names under the fixture, or URLs).
    async fn new(links: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        repo(&root.join("work"));
        repo(&root.join("api"));
        let state = fresh_state();
        let linked: Vec<_> = links
            .iter()
            .map(|name| {
                let location = if name.contains("://") {
                    name.to_string()
                } else {
                    root.join(name).to_string_lossy().into_owned()
                };
                json!({"id": name, "name": name, "kind": "api", "location": location, "description": ""})
            })
            .collect();
        let path = |name: &str| root.join(name).to_string_lossy().into_owned();
        register_project(
            &state,
            "work",
            "work",
            &path("work"),
            json!({"linked_repos": linked}),
        )
        .await;
        register_project(&state, "api", "api", &path("api"), json!({})).await;
        Self {
            _temp: temp,
            root,
            state,
        }
    }

    async fn plan(&self, agent: AgentType, opener: Option<&TrustOrigin>) -> LinkedReach {
        self.plan_at(agent, opener, false).await
    }

    async fn plan_at(
        &self,
        agent: AgentType,
        opener: Option<&TrustOrigin>,
        unconfined: bool,
    ) -> LinkedReach {
        plan(
            &self.state.db,
            Launch {
                project_id: Some("work"),
                agent: &agent,
                work_dir: &self.root.join("work"),
                opener,
                unconfined,
            },
        )
        .await
        .1
    }
}

fn opened(reach: &LinkedReach) -> Vec<&Path> {
    reach.open.iter().map(|checkout| checkout.root()).collect()
}

#[cfg(unix)] // checkout identity is a Unix device and inode; native Windows is refused
#[tokio::test]
async fn a_linked_repository_opens_and_the_others_say_why_not() {
    let fixture = Fixture::new(&["api", "gone", "plain", "https://example.com/org/infra"]).await;
    std::fs::create_dir(fixture.root.join("plain")).unwrap();
    for agent in [AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama] {
        let reach = fixture.plan(agent.clone(), None).await;
        assert_eq!(opened(&reach), [fixture.root.join("api")], "{agent:?}");
        let prompt = reach.prompt.unwrap();
        assert_eq!(prompt.matches("Readable: ").count(), 1, "{prompt}");
        assert_eq!(prompt.matches("Not readable: ").count(), 3, "{prompt}");
        assert!(prompt.contains("remote address"), "{prompt}");
        assert!(
            prompt.contains("must be the root of a Git checkout"),
            "{prompt}"
        );
    }
}

#[cfg(unix)] // checkout identity is a Unix device and inode; native Windows is refused
#[tokio::test]
async fn a_repository_holding_another_project_stays_closed() {
    let fixture = Fixture::new(&["api"]).await;
    let nested = fixture.root.join("api/vendor/private");
    repo(&nested);
    register_project(
        &fixture.state,
        "nested",
        "hidden-name",
        &nested.to_string_lossy(),
        json!({}),
    )
    .await;
    let reach = fixture.plan(AgentType::ClaudeCode, None).await;
    assert!(reach.open.is_empty());
    let prompt = reach.prompt.unwrap();
    assert!(
        prompt.contains("another project registered in Kronn"),
        "{prompt}"
    );
    assert!(!prompt.contains("hidden-name") && !prompt.contains("vendor/private"));
}

#[cfg(unix)] // checkout identity is a Unix device and inode; native Windows is refused
#[tokio::test]
async fn a_project_registered_between_two_steps_closes_the_next_one() {
    let fixture = Fixture::new(&["api"]).await;
    assert_eq!(fixture.plan(AgentType::Codex, None).await.open.len(), 1);
    let nested = fixture.root.join("api/late");
    repo(&nested);
    register_project(
        &fixture.state,
        "late",
        "late",
        &nested.to_string_lossy(),
        json!({}),
    )
    .await;
    let launch = Launch {
        project_id: Some("work"),
        agent: &AgentType::Codex,
        work_dir: &fixture.root.join("work"),
        opener: None,
        unconfined: false,
    };
    let (registered, reach) = plan(&fixture.state.db, launch).await;
    assert!(reach.open.is_empty());
    let RegisteredProjects::Known(paths) = registered else {
        panic!("the list was read");
    };
    assert!(paths.contains(&nested), "the launch closes the same list");
}

#[cfg(unix)] // links made with std::os::unix::fs::symlink
#[tokio::test]
async fn a_link_to_a_repository_stays_closed() {
    let fixture = Fixture::new(&["alias"]).await;
    std::os::unix::fs::symlink(fixture.root.join("api"), fixture.root.join("alias")).unwrap();
    let reach = fixture.plan(AgentType::ClaudeCode, None).await;
    assert!(reach.open.is_empty());
    assert!(reach.prompt.unwrap().contains("symbolic link"));
}

#[tokio::test]
async fn an_unread_project_list_opens_nothing() {
    let fixture = Fixture::new(&["api"]).await;
    let location = fixture.root.join("api").to_string_lossy().into_owned();
    let repo: LinkedRepo = serde_json::from_value(
        json!({"id": "api", "name": "api", "kind": "api", "location": location, "description": ""}),
    )
    .unwrap();
    let launch = Launch {
        project_id: Some("work"),
        agent: &AgentType::ClaudeCode,
        work_dir: &fixture.root.join("work"),
        opener: None,
        unconfined: false,
    };
    let unknown = RegisteredProjects::Unknown("busy".into());
    let reach = open(
        &unknown,
        vec![Link {
            repo,
            checked: None,
        }],
        &launch,
    )
    .await;
    assert!(reach.open.is_empty());
    assert!(reach.prompt.unwrap().contains("Not readable: "));
}

#[tokio::test]
async fn an_unconfined_agent_gets_no_opening_and_an_honest_prompt() {
    let fixture = Fixture::new(&["api", "gone"]).await;
    let reach = fixture.plan_at(AgentType::ClaudeCode, None, true).await;
    assert!(reach.open.is_empty());
    let prompt = reach.prompt.unwrap();
    assert!(prompt.contains("Readable by absolute path."), "{prompt}");
    assert!(
        prompt.contains("not a directory on this machine"),
        "{prompt}"
    );
}

#[cfg(unix)] // checkout identity is a Unix device and inode; native Windows is refused
#[tokio::test]
async fn an_audit_an_agent_opened_reads_only_what_every_room_behind_it_reads() {
    use crate::models::discussion_scope::{ScopeAccess, ScopeGrantSource};
    let fixture = Fixture::new(&["api"]).await;
    let grant = |room: &'static str| {
        fixture.state.db.with_conn(move |conn| {
            crate::db::discussion_scope::grant(
                conn,
                room,
                Some("api"),
                ScopeAccess::Read,
                ScopeGrantSource::Link,
                "human",
                &[],
            )
        })
    };
    fixture
        .state
        .db
        .with_conn(|conn| {
            for room in ["one", "two"] {
                conn.execute(
                    "INSERT INTO discussions (id, project_id, title, agent, created_at, updated_at) \
                     VALUES (?1, 'work', ?1, '\"ClaudeCode\"', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [room],
                )?;
                crate::db::trust::set_level(conn, TrustScope::Room, Some(room), TrustLevel::Standard, "t")?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let both = TrustOrigin {
        discussion_ids: vec!["one".into(), "two".into()],
        ..TrustOrigin::default()
    };
    let closed = |reach: LinkedReach, what: &str| {
        assert!(reach.open.is_empty(), "{what}");
        assert!(reach.prompt.is_none(), "{what}: the prompt names it");
    };
    closed(
        fixture.plan(AgentType::Codex, Some(&both)).await,
        "no grant",
    );
    grant("one").await.unwrap();
    closed(
        fixture.plan(AgentType::Codex, Some(&both)).await,
        "one of two rooms",
    );
    grant("two").await.unwrap();
    let reach = fixture.plan(AgentType::Codex, Some(&both)).await;
    assert_eq!(opened(&reach), [fixture.root.join("api")]);
    // A second project that leads to the same directory, which neither room reads.
    let alias = fixture.root.join("alias");
    std::os::unix::fs::symlink(fixture.root.join("api"), &alias).unwrap();
    let same = alias.to_string_lossy().into_owned();
    register_project(&fixture.state, "twin", "twin", &same, json!({})).await;
    closed(
        fixture.plan(AgentType::Codex, Some(&both)).await,
        "two projects in this directory",
    );
    fixture
        .state
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM projects WHERE id='twin'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let reach = fixture.plan(AgentType::Codex, Some(&both)).await;
    assert_eq!(reach.open.len(), 1);
    fixture
        .state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE discussion_project_grants SET revoked_at='2026-01-02T00:00:00Z' WHERE discussion_id='two'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    closed(
        fixture.plan(AgentType::Codex, Some(&both)).await,
        "revoked between two steps",
    );
    closed(
        fixture
            .plan(AgentType::Codex, Some(&TrustOrigin::default()))
            .await,
        "an origin with no room",
    );
}

#[cfg(unix)] // checkout identity is a Unix device and inode; native Windows is refused
#[tokio::test]
async fn only_the_directory_whose_readers_were_checked_opens() {
    let fixture = Fixture::new(&[]).await;
    let at = fixture.root.join("api");
    let link = |checked: &Path| Link {
        repo: serde_json::from_value(
            json!({"id": "api", "name": "api", "kind": "api", "location": at, "description": ""}),
        )
        .unwrap(),
        checked: Some(checked.to_path_buf()),
    };
    let known = || Ok(vec![at.clone()]);
    let work = fixture.root.join("work");
    let same = decide(&[link(&at)], &AgentType::Codex, &work, known(), false);
    assert_eq!(opened(&same), std::slice::from_ref(&at));
    assert!(
        same.prompt.unwrap().contains("AI doc: "),
        "its docs are named"
    );
    let moved = decide(&[link(&work)], &AgentType::Codex, &work, known(), false);
    assert!(moved.open.is_empty());
    let prompt = moved.prompt.unwrap();
    assert!(
        prompt.contains("its path changed during the check"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("AI doc: "),
        "nothing is said of its docs: {prompt}"
    );
}
