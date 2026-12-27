//! KT-2695 — the same calls for every tracker, checked against scripted answers.
use super::*;
use std::sync::{Arc, Mutex};

type Script = Vec<(&'static str, &'static str, Result<Value, Failure>)>;

/// Answers each `METHOD path-part` in order and records what was sent.
struct Fake {
    script: Mutex<Script>,
    sent: Mutex<Vec<(String, String, Option<Value>)>>,
}

impl Fake {
    fn new(script: Script) -> Self {
        Self {
            script: Mutex::new(script),
            sent: Mutex::default(),
        }
    }

    fn writes(&self) -> usize {
        let sent = self.sent.lock().unwrap();
        sent.iter().filter(|(method, ..)| method != "GET").count()
    }
}

#[async_trait::async_trait]
impl Transport for Fake {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Failure> {
        self.sent
            .lock()
            .unwrap()
            .push((method.into(), path.into(), body));
        let mut script = self.script.lock().unwrap();
        assert!(!script.is_empty(), "unexpected {method} {path}");
        let (expected, part, answer) = script.remove(0);
        assert!(
            method == expected && path.contains(part),
            "{method} {path}, expected {expected} {part}"
        );
        answer
    }
}

fn tracker(kind: TrackerKind) -> Tracker {
    Tracker {
        kind,
        project_key: Some(
            if kind == TrackerKind::Jira {
                "OPS"
            } else {
                "o/r"
            }
            .into(),
        ),
        ticket_template: None,
        statuses: Default::default(),
        transitions: Default::default(),
    }
}

/// Per tracker: the account, then ticket 7 free, held by another person and
/// held by the account.
fn shapes(kind: TrackerKind) -> (Value, Value, Value, Value) {
    let me = match kind {
        TrackerKind::Github => json!({"login": "me"}),
        TrackerKind::Gitlab => json!({"id": 1, "username": "me"}),
        _ => json!({"accountId": "1", "displayName": "me"}),
    };
    let ticket = |owner: Option<(u8, &str)>| match kind {
        TrackerKind::Github => json!({
            "number": 7, "html_url": URL,
            "assignees": owner.map(|(_, name)| json!({"login": name})).into_iter().collect::<Vec<_>>()
        }),
        TrackerKind::Gitlab => json!({
            "iid": 7, "web_url": URL,
            "assignees": owner.map(|(id, name)| json!({"id": id, "username": name})).into_iter().collect::<Vec<_>>()
        }),
        _ => json!({
            "key": "OPS-7", "self": "https://forge.example/rest/api/3/issue/9",
            "fields": {"assignee": owner.map(|(id, name)| json!({"accountId": id.to_string(), "displayName": name}))}
        }),
    };
    (
        me,
        ticket(None),
        ticket(Some((2, "ana"))),
        ticket(Some((1, "me"))),
    )
}

const URL: &str = "https://forge.example/o/r/-/issues/7";

fn link(kind: TrackerKind) -> PlanningTicket {
    if kind == TrackerKind::Jira {
        return linked(
            "jira",
            "OPS-7".into(),
            "https://forge.example/browse/OPS-7".into(),
        );
    }
    linked(kind_name(kind), "#7".into(), URL.into())
}

/// Jira's answer: who has the ticket (`id`, name) and each change of assignee
/// (number, from, to).
fn jira(now: Option<(&str, &str)>, changes: &[(u64, Option<&str>, Option<&str>)]) -> Value {
    let histories: Vec<_> = changes
        .iter()
        .map(|(id, from, to)| {
            json!({"id": id.to_string(), "items": [
                {"field": "status", "from": "1", "to": "2"},
                {"field": "assignee", "from": from, "fromString": from.map(|_| "ana"), "to": to}
            ]})
        })
        .collect();
    json!({
        "fields": {"assignee": now.map(|(id, name)| json!({"accountId": id, "displayName": name}))},
        "changelog": {"histories": histories}
    })
}

const KINDS: [TrackerKind; 3] = [TrackerKind::Github, TrackerKind::Gitlab, TrackerKind::Jira];

async fn state_with_task() -> (AppState, PlanningTaskDetail) {
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let task = db
        .with_conn(|conn| {
            let request = serde_json::from_value(json!({
                "title": "One", "description": "Why.", "status": "todo",
                "definition_of_done": [{"sentence": "It works"}]
            }))?;
            crate::db::planning::create_task(conn, &request)
        })
        .await
        .unwrap();
    let config = Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    (state, task)
}

#[tokio::test]
async fn a_ticket_is_created_and_linked_in_every_tracker() {
    for kind in KINDS {
        let (state, task) = state_with_task().await;
        let (me, made, ..) = shapes(kind);
        let fake = Fake::new(vec![("GET", "", Ok(me)), ("POST", "issue", Ok(made))]);
        let tracker = tracker(kind);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let actor = PlanningActor::default();
        let ticket = open_ticket(&state, &task, &desk, &actor).await.unwrap();
        assert_eq!(ticket.state, "linked", "{ticket:?}");
        let sent = fake.sent.lock().unwrap()[1].2.clone().unwrap().to_string();
        for part in ["It works", &task.summary.reference, "kronn-"] {
            assert!(sent.contains(part), "{part} in {sent}");
        }
        let stored = read(&state, task.summary.id.clone()).await.unwrap();
        assert_eq!(stored.ticket.as_ref(), Some(&ticket));
        assert_eq!(Some(&stored.links[0].url), ticket.url.as_ref());
    }
}

#[tokio::test]
async fn a_lost_answer_never_makes_a_second_ticket() {
    for kind in KINDS {
        let (state, task) = state_with_task().await;
        let (me, made, ..) = shapes(kind);
        let tracker = tracker(kind);
        let actor = PlanningActor::default();
        let lost = || Err(Failure::Lost("timeout".into()));
        let fake = Fake::new(vec![("GET", "", Ok(me.clone())), ("POST", "", lost())]);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let first = open_ticket(&state, &task, &desk, &actor).await.unwrap();
        assert_eq!(first.state, "uncertain");
        let body = fake.sent.lock().unwrap()[1].2.clone().unwrap();

        // Not listed yet, then listed: found, never created again.
        let none = match kind {
            TrackerKind::Jira => json!({"issues": []}),
            _ => json!([]),
        };
        let mut found = made.clone();
        found["body"] = body["body"].clone();
        found["description"] = body["description"].clone();
        let list = match kind {
            TrackerKind::Jira => json!({"issues": [found]}),
            _ => json!([found]),
        };
        for (answer, state_after) in [(none, "uncertain"), (list, "linked")] {
            let fake = Fake::new(vec![("GET", "", Ok(me.clone())), ("GET", "", Ok(answer))]);
            let desk = Desk {
                tracker: &tracker,
                api: &fake,
            };
            let retried = open_ticket(&state, &task, &desk, &actor).await.unwrap();
            assert_eq!(retried.state, state_after, "{retried:?}");
            assert_eq!(fake.writes(), 0);
        }
    }
}

#[tokio::test]
async fn without_access_nothing_is_sent_and_a_refusal_can_be_retried() {
    let (state, task) = state_with_task().await;
    let tracker = tracker(TrackerKind::Github);
    let actor = PlanningActor::default();
    let (me, made, ..) = shapes(TrackerKind::Github);
    let no = || Err(Failure::Refused("HTTP 401".into()));
    for (script, writes, expected) in [
        (vec![("GET", "user", no())], 0, "failed"),
        (
            vec![("GET", "user", Ok(me.clone())), ("POST", "", no())],
            1,
            "failed",
        ),
        (
            vec![("GET", "user", Ok(me)), ("POST", "", Ok(made))],
            1,
            "linked",
        ),
    ] {
        let fake = Fake::new(script);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let ticket = open_ticket(&state, &task, &desk, &actor).await.unwrap();
        assert_eq!((ticket.state.as_str(), fake.writes()), (expected, writes));
    }
}

#[tokio::test]
async fn taking_names_another_person_and_overwrites_nobody() {
    for kind in KINDS {
        let (me, free, other, mine) = shapes(kind);
        let tracker = tracker(kind);
        let get = |answer: &Value| ("GET", "", Ok(answer.clone()));
        // Each tracker's own way to add this account without replacing anybody.
        let write = || -> Script {
            match kind {
                TrackerKind::Github => vec![("POST", "assignees", Ok(Value::Null))],
                TrackerKind::Gitlab => {
                    let done = json!({"data": {"issueSetAssignees": {"errors": []}}});
                    vec![("POST", "graphql", Ok(done))]
                }
                _ => vec![
                    ("GET", "changelog", Ok(jira(None, &[]))),
                    ("PUT", "assignee", Ok(Value::Null)),
                    (
                        "GET",
                        "changelog",
                        Ok(jira(Some(("1", "me")), &[(12, None, Some("1"))])),
                    ),
                ],
            }
        };
        let then = |last: &Value| {
            let mut script = vec![get(&me), get(&free)];
            script.extend(write());
            script.push(get(last));
            script
        };
        let lost = ("GET", "", Err(Failure::Lost("offline".into())));
        let by_ana = Outside::TakenBy("ana".into());
        for (script, writes, expected) in [
            (vec![get(&me), get(&other)], 0, by_ana),
            (vec![get(&me), get(&mine)], 0, Outside::Assigned),
            (then(&mine), 1, Outside::Assigned),
            // Somebody took it between the reading and the writing.
            (then(&other), 1, Outside::TakenBy("ana".into())),
            (vec![lost], 0, Outside::Unconfirmed("offline".into())),
            (
                then(&free),
                1,
                Outside::Unconfirmed(
                    "the tracker accepted the assignment but shows nobody on the ticket".into(),
                ),
            ),
        ] {
            let fake = Fake::new(script);
            let desk = Desk {
                tracker: &tracker,
                api: &fake,
            };
            assert_eq!(take_outside(&desk, &link(kind)).await, expected);
            assert_eq!(fake.writes(), writes);
        }
    }
}

#[tokio::test]
async fn a_project_without_a_tracker_says_so_and_a_task_is_still_taken() {
    let (state, task) = state_with_task().await;
    let writer = Writer { launch: None };
    let answer = ticket_for(
        &state,
        task.summary.id.clone(),
        Default::default(),
        writer.clone(),
    )
    .await;
    assert!(!answer.success);
    assert!(answer.error.unwrap().contains("declares no tracker"));
    let request = TicketRequest {
        assignee: Some(
            serde_json::from_value(json!({"kind": "agent", "agent_type": "Codex"})).unwrap(),
        ),
        actor: PlanningActor::default(),
    };
    let taken = take(&state, task.summary.id, request, writer).await;
    assert!(taken.success, "{:?}", taken.error);
}

/// Another project's connections stay out of an agent's reach, and the user's
/// own CLI sign-in needs Full access.
#[tokio::test]
async fn an_agent_writes_only_where_its_launch_lets_it() {
    let folder = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let done = crate::core::cmd::git_cmd()
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(folder.path())
            .status()
            .unwrap();
        assert!(done.success(), "{args:?}");
    };
    std::fs::create_dir(folder.path().join("kronn")).unwrap();
    std::fs::write(
        folder.path().join("kronn/project.toml"),
        "schema_version = 1\n[tracker]\nkind = \"github\"\n",
    )
    .unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "profile"]);
    let (state, task) = state_with_task().await;
    let path = folder.path().to_string_lossy().into_owned();
    let id = task.summary.id.clone();
    let task = state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO projects (id,name,path,created_at,updated_at) VALUES ('p','p',?1,'2026-10-17T00:00:00Z','2026-10-17T00:00:00Z')",
                [path],
            )?;
            let edit = serde_json::from_value(json!({"project_ids": ["p"]}))?;
            crate::db::planning::update_task(conn, &id, &edit)
        })
        .await
        .unwrap();
    assert_eq!(task.summary.project_ids, ["p"]);
    let declared = crate::core::project_profile::declared_tracker(folder.path());
    assert!(matches!(declared, Ok(Some(_))), "{declared:?}");
    let launch = |project: &str, full: bool| Writer {
        launch: Some(Launch {
            caller: ApiCaller::unidentified_agent(),
            project: Some(project.into()),
            full,
        }),
    };
    for (writer, reason) in [
        (launch("other", false), "only its own project"),
        (launch("p", false), "needs Full access"),
    ] {
        let refused = reach(&state, &task, writer).await.err().expect(reason);
        assert!(refused.contains(reason), "{refused}");
    }
    assert!(reach(&state, &task, launch("p", true))
        .await
        .unwrap()
        .is_some());
}

/// The profile names another project since: the same number there is another
/// ticket, and is never written.
#[tokio::test]
async fn a_ticket_of_the_previous_tracker_is_never_written() {
    for kind in KINDS {
        let (me, free, ..) = shapes(kind);
        let tracker = tracker(kind);
        let elsewhere = PlanningTicket {
            url: Some("https://forge.example/other/7".into()),
            ..link(kind)
        };
        let fake = Fake::new(vec![("GET", "", Ok(me)), ("GET", "", Ok(free))]);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let outside = take_outside(&desk, &elsewhere).await;
        assert!(matches!(outside, Outside::Unconfirmed(_)), "{outside:?}");
        assert_eq!(fake.writes(), 0);
    }
}

#[tokio::test]
async fn a_project_name_that_leads_elsewhere_reaches_nothing() {
    for key in ["o/r/../../user", "o/r?x=1", "", "o//r"] {
        let tracker = Tracker {
            project_key: Some(key.into()),
            ..tracker(TrackerKind::Github)
        };
        let fake = Fake::new(vec![]);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let refused = desk.create("One", "", "kronn-x").await;
        assert!(matches!(refused, Err(Failure::Refused(_))), "{key}");
    }
}

/// The profile dropped its tracker while the task keeps its ticket: the take is
/// said unconfirmed, never silently done.
#[tokio::test]
async fn a_linked_ticket_without_a_declared_tracker_is_said_unconfirmed() {
    let (state, task) = state_with_task().await;
    let id = task.summary.id.clone();
    let actor = PlanningActor::default();
    state
        .db
        .with_conn(move |conn| {
            crate::db::planning::claim_ticket(conn, &id, "github")?;
            crate::db::planning::settle_ticket(conn, &id, &link(TrackerKind::Github), &actor)
        })
        .await
        .unwrap();
    let request = TicketRequest {
        assignee: Some(
            serde_json::from_value(json!({"kind": "agent", "agent_type": "Codex"})).unwrap(),
        ),
        actor: PlanningActor::default(),
    };
    let taken = take(&state, task.summary.id, request, Writer { launch: None }).await;
    let error = taken.data.unwrap().ticket.unwrap().error.unwrap();
    assert!(error.contains("no longer declares"), "{error}");
}

/// Jira only replaces: a person who took the ticket just before the writing
/// gets it back, and only while Kronn's own writing is the newest change.
#[tokio::test]
async fn jira_gives_the_ticket_back_only_on_full_proof() {
    let (me, free, ..) = shapes(TrackerKind::Jira);
    let tracker = tracker(TrackerKind::Jira);
    let (mine, ana) = (Some(("1", "me")), Some(("2", "ana")));
    let old = (5, Some("2"), Some("1"));
    let freed = (9, Some("1"), None);
    let replaced = (12, Some("2"), Some("1"));
    let taken = |name: &str| Outside::TakenBy(name.into());
    let unproven = || Outside::Unconfirmed("Jira's history does not show this assignment".into());
    let unreadable =
        || Outside::Unconfirmed("Jira did not show the ticket's assignee and its history".into());
    let before = jira(None, &[old, freed]);
    for (before, after, back, writes, expected) in [
        (
            &before,
            jira(mine, &[freed, replaced, old]),
            jira(ana, &[]),
            2,
            taken("ana"),
        ),
        // The ticket is not shown given back.
        (
            &before,
            jira(mine, &[old, freed, replaced]),
            jira(mine, &[]),
            2,
            Outside::Unconfirmed(
                "ana took the ticket first and Jira does not show it given back".into(),
            ),
        ),
        // A third person took it since, or somebody freed it: nothing is written over.
        (
            &before,
            jira(Some(("3", "lou")), &[old, freed, replaced]),
            Value::Null,
            1,
            taken("lou"),
        ),
        (
            &before,
            jira(None, &[old, freed, replaced]),
            Value::Null,
            1,
            unproven(),
        ),
        (
            &before,
            jira(mine, &[replaced, (13, Some("1"), Some("3"))]),
            Value::Null,
            1,
            unproven(),
        ),
        // The history is late, cut short or absent.
        (
            &before,
            jira(mine, &[old, freed]),
            Value::Null,
            1,
            unproven(),
        ),
        (&before, jira(mine, &[old]), Value::Null, 1, unproven()),
        (&before, json!({}), Value::Null, 1, unreadable()),
        // Unreadable before the writing: nothing is written.
        (&json!({}), Value::Null, Value::Null, 0, unreadable()),
        (
            &json!({"fields": {"assignee": null}}),
            Value::Null,
            Value::Null,
            0,
            unreadable(),
        ),
        (
            &json!({"changelog": {"histories": []}}),
            Value::Null,
            Value::Null,
            0,
            unreadable(),
        ),
        // Taken since the first reading: nothing is written at all.
        (&jira(ana, &[]), Value::Null, Value::Null, 0, taken("ana")),
    ] {
        let mut script = vec![
            ("GET", "myself", Ok(me.clone())),
            ("GET", "issue", Ok(free.clone())),
            ("GET", "changelog", Ok(before.clone())),
        ];
        if writes > 0 {
            script.push(("PUT", "assignee", Ok(Value::Null)));
            script.push(("GET", "changelog", Ok(after)));
        }
        if writes > 1 {
            script.push(("PUT", "assignee", Ok(Value::Null)));
            script.push(("GET", "changelog", Ok(back)));
        }
        let fake = Fake::new(script);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let outside = take_outside(&desk, &link(TrackerKind::Jira)).await;
        assert_eq!(outside, expected);
        assert_eq!(fake.writes(), writes);
        if writes > 1 {
            let sent = fake.sent.lock().unwrap()[5].2.clone();
            assert_eq!(sent, Some(json!({"accountId": "2"})));
        }
    }
}

/// GitLab adds, by the project's full path, and its refusal is never followed
/// by the call that replaces.
#[tokio::test]
async fn gitlab_adds_an_assignee_and_never_replaces_the_list() {
    let (me, free, ..) = shapes(TrackerKind::Gitlab);
    let tracker = tracker(TrackerKind::Gitlab);
    let refused = json!({"data": {"issueSetAssignees": {"errors": ["not allowed"]}}});
    for answer in [
        refused,
        json!({"errors": [{"message": "no"}], "data": null}),
    ] {
        let fake = Fake::new(vec![
            ("GET", "user", Ok(me.clone())),
            ("GET", "issues", Ok(free.clone())),
            ("POST", "graphql", Ok(answer)),
        ]);
        let desk = Desk {
            tracker: &tracker,
            api: &fake,
        };
        let outside = take_outside(&desk, &link(TrackerKind::Gitlab)).await;
        assert!(matches!(outside, Outside::Unconfirmed(_)), "{outside:?}");
        let sent = fake.sent.lock().unwrap()[2].2.clone().unwrap();
        assert!(sent["query"]
            .as_str()
            .unwrap()
            .contains("operationMode: APPEND"));
        assert_eq!(
            sent["variables"],
            json!({"project": "o/r", "issue": "7", "users": ["me"]})
        );
    }
}
