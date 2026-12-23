//! KT-1244 — an HTTP Agent step with a `room_id` is a member of that room and
//! of no other, for as long as the step runs.
use super::*;
use crate::workflows::step_room::activate;
use crate::workflows::template::TemplateContext;

#[path = "agent_room_fixture.rs"]
mod fixture;
use fixture::{activation, call, executor, messages, names, state, step};

/// DoD 3 — nothing of another discussion is read, listed or written, and the
/// refusal says so rather than quietly acting on the step's room.
#[tokio::test]
async fn the_room_tools_refuse_every_other_discussion() {
    let state = state().await;
    let active = activation(&state, AgentType::LiteLlm).await;
    let tools = executor(&state, &active);
    for field in ["discussion_id", "disc_id"] {
        for (tool, arguments) in [
            ("disc_read", json!({field: "room-b"})),
            ("disc_append", json!({field: "room-b", "content": "hello"})),
            ("disc_question_list", json!({field: "room-b"})),
            ("disc_append", json!({field: 7, "content": "hello"})),
        ] {
            let outcome = call(tools.as_ref(), tool, arguments).await;
            assert!(!outcome.ok, "{tool} {field}: {}", outcome.content);
            assert!(
                outcome.content["error"]
                    .as_str()
                    .unwrap()
                    .contains("not this step's room"),
                "{}",
                outcome.content
            );
        }
    }
    assert!(messages(&state, "room-b").await.is_empty());
    assert!(messages(&state, "room-a").await.is_empty());
    // The schemas declare no room field, so naming even its own room is an
    // undeclared field: refused like any other, not quietly honoured.
    for named in [json!("room-a"), json!(""), Value::Null] {
        let outcome = call(
            tools.as_ref(),
            "disc_append",
            json!({"discussion_id": named, "content": "hello"}),
        )
        .await;
        assert!(!outcome.ok, "{}", outcome.content);
        assert!(outcome.content["error"]
            .as_str()
            .unwrap()
            .contains("unknown field"));
    }
    assert!(messages(&state, "room-a").await.is_empty());
    assert!(messages(&state, "room-b").await.is_empty());
    active.finish().await;
}

/// KT-2085 — a refused card names its cause (a key still pending, a card Kronn
/// owns): the tool says to fix that cause, not to repost it as it was.
#[test]
fn the_append_tool_says_to_fix_a_refused_card_before_reposting_it() {
    let append = declarations()
        .into_iter()
        .find(|tool| tool["function"]["name"] == "disc_append")
        .unwrap();
    let description = append["function"]["description"].as_str().unwrap();
    assert!(
        description.contains("fix what the reason says, then repost"),
        "{description}"
    );
}

/// KT-2085 — the read tool says which cards are refused in the bridge
/// manual's words: a pending key, Kronn's cards posted again under any key,
/// and the elevation key prefix.
#[test]
fn the_read_tool_names_the_cards_an_agent_never_asks_again() {
    let read = declarations()
        .into_iter()
        .find(|tool| tool["function"]["name"] == "disc_question_list")
        .unwrap();
    let description = read["function"]["description"].as_str().unwrap();
    assert!(
        description.contains("a key still pending is refused")
            && description.contains(
                "Kronn's ceiling, dispute, briefing and elevation cards are never posted again by \
                 an agent, under any key, and `kronn-elevation-docker` keys are Kronn's only."
            )
            && !description.contains("a card Kronn posted"),
        "{description}"
    );
}

/// The three schemas are closed, and an extra field is refused rather than
/// ignored: nothing runs, nothing is posted.
#[tokio::test]
async fn the_room_tool_schemas_are_closed_and_extra_fields_are_refused() {
    for tool in declarations() {
        let name = tool["function"]["name"].as_str().unwrap();
        assert_eq!(
            tool["function"]["parameters"]["additionalProperties"],
            json!(false),
            "{name}"
        );
    }
    let state = state().await;
    let active = activation(&state, AgentType::LiteLlm).await;
    let tools = executor(&state, &active);
    for (tool, arguments) in [
        ("disc_read", json!({"limit": 5, "offset": 1})),
        (
            "disc_append",
            json!({"content": "hello", "channel": "side"}),
        ),
        ("disc_append", json!({"content": "hello", "role": "User"})),
        ("disc_question_list", json!({"state": "answered"})),
    ] {
        let outcome = call(tools.as_ref(), tool, arguments).await;
        assert!(!outcome.ok, "{tool}: {}", outcome.content);
        assert!(outcome.content["error"]
            .as_str()
            .unwrap()
            .contains("unknown field"));
    }
    assert!(messages(&state, "room-a").await.is_empty());
    // The declared fields still work.
    assert!(
        call(tools.as_ref(), "disc_read", json!({"limit": 5}))
            .await
            .ok
    );
    active.finish().await;
}

/// KT-1346 — the room tools are decided by the gate, not exempt from it. A
/// caller with no step membership is refused both tools: an in-process
/// executor (no rule without a room), and bridge tokens that do not own the
/// room (the route's `Own` rule, or no scope at all).
#[tokio::test]
async fn a_caller_without_a_membership_is_refused_both_tools_by_the_gate() {
    let state = state().await;
    let plain =
        KronnToolExecutor::workflow_arc(state.clone(), None, "run-1".into(), "analyse".into());
    for (tool, arguments) in [
        ("disc_append", json!({"content": "hello"})),
        ("disc_question_list", json!({})),
    ] {
        let outcome = call(plain.as_ref(), tool, arguments).await;
        assert!(!outcome.ok, "{tool}: {}", outcome.content);
        assert!(
            outcome.content["error"]
                .as_str()
                .unwrap()
                .contains("Kronn refused"),
            "{}",
            outcome.content
        );
    }
    assert!(messages(&state, "room-a").await.is_empty());

    // The bridge: the same two routes, for tokens that are not that room's.
    let append = crate::core::bridge_token::route_for("POST", "/api/disc/append").unwrap();
    let questions =
        crate::core::bridge_token::route_for("GET", "/api/discussions/{id}/questions").unwrap();
    for scope in [
        crate::core::bridge_token::BridgeScope::default(),
        crate::core::bridge_token::BridgeScope {
            workflow_run_id: Some("run-1".into()),
            ..Default::default()
        },
        crate::core::bridge_token::BridgeScope {
            discussion_ids: vec!["room-b".into()],
            ..Default::default()
        },
    ] {
        let guard = crate::core::bridge_token::mint(scope.clone()).unwrap();
        let grant = crate::core::bridge_token::lookup(guard.value()).unwrap();
        let denied = crate::core::bridge_admit::admit(
            &state.db,
            grant.clone(),
            append,
            Vec::new(),
            None,
            Some(json!({"disc_id": "room-a"})),
        )
        .await;
        assert!(denied.is_err(), "append admitted for {scope:?}");
        if scope.owns_nothing() {
            let denied = crate::core::bridge_admit::admit(
                &state.db,
                grant,
                questions,
                vec![("id".into(), "room-a".into())],
                None,
                None,
            )
            .await;
            assert!(denied.is_err(), "questions admitted for {scope:?}");
        }
    }
}

/// DoD 4 — without a `room_id` the catalogue is the one a workflow step always
/// had, and the room tool names are not even callable.
#[tokio::test]
async fn a_step_without_a_room_keeps_its_catalogue() {
    let state = state().await;
    assert!(activate(
        &state.workflow_step_rooms,
        &state.db,
        "run-1",
        None,
        &step(AgentType::LiteLlm, None),
        &TemplateContext::new(),
    )
    .await
    .unwrap()
    .is_none());
    for project in [None, Some("project".to_string())] {
        let plain = KronnToolExecutor::workflow_arc(
            state.clone(),
            project.clone(),
            "run-1".into(),
            "analyse".into(),
        );
        let expected: Vec<String> = workflow_tool_catalogue(project.is_some())
            .into_iter()
            .chain(
                project
                    .is_some()
                    .then(workflow_workspace_tool_catalogue)
                    .unwrap_or_default(),
            )
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect();
        assert_eq!(names(plain.as_ref()), expected);
        assert!(!expected.iter().any(|name| NAMES.contains(&name.as_str())));
        let refused = call(plain.as_ref(), "disc_append", json!({"content": "hi"})).await;
        assert!(!refused.ok);
        // The gate has no rule for it without a room; the catalogue check
        // would refuse it next.
        assert!(refused.content["error"]
            .as_str()
            .unwrap()
            .contains("Kronn refused"));
    }
    assert!(messages(&state, "room-a").await.is_empty());

    // With a room, the catalogue is that one plus exactly the room tools.
    let active = activation(&state, AgentType::LiteLlm).await;
    let with_room = names(executor(&state, &active).as_ref());
    let plain = names(
        KronnToolExecutor::workflow_arc(state.clone(), None, "run-1".into(), "analyse".into())
            .as_ref(),
    );
    let extra: Vec<&String> = with_room.iter().filter(|n| !plain.contains(n)).collect();
    assert_eq!(extra.len(), NAMES.len(), "{extra:?}");
    active.finish().await;
}
