use super::*;
use serde_json::json;

/// Routes that return or move secrets, or run commands (design note §3 rows
/// 3 and 4): a bridge token is never accepted there.
pub const SECRET_CLASS: &[(&str, &str)] = &[
    ("POST", "/api/mcps/configs/{id}/reveal"),
    ("POST", "/api/external-api/connections/{id}/reveal"),
    ("POST", "/api/execution-context/{run_kind}/{run_id}/reveal"),
    ("POST", "/api/mcps/bundles/export"),
    ("GET", "/api/config/export"),
    ("POST", "/api/config/import"),
    ("POST", "/api/config/recovery/set"),
    ("POST", "/api/config/sync-agent-tokens"),
    ("POST", "/api/config/discover-keys"),
    ("POST", "/api/config/auth-token/regenerate"),
    ("POST", "/api/projects/{id}/exec"),
    ("POST", "/api/discussions/{id}/exec"),
    ("POST", "/api/human-credentials/enrol"),
    ("POST", "/api/human-credentials/admin/rotate"),
];

fn scope(discussions: &[&str]) -> BridgeScope {
    BridgeScope {
        discussion_ids: discussions.iter().map(|id| id.to_string()).collect(),
        ..Default::default()
    }
}

fn grant(discussions: &[&str]) -> BridgeGrant {
    BridgeGrant {
        id: "test".into(),
        scope: scope(discussions),
        adopted: Mutex::new(Vec::new()),
        sessions: Mutex::new(Vec::new()),
        bound: Mutex::new(None),
        expires_at: Instant::now() + MAX_LIFETIME,
    }
}

fn in_project(project: &str) -> Residence {
    Residence::Projects(HashSet::from([project.to_string()]))
}

/// Fixture world: `a*` live in `p1`, `b*` in `p2`, `m*` in both, `g*` are
/// project-less, `all*` serve every project, `gen*` are General-only.
fn world(_: Kind, id: &str) -> Result<Option<Residence>, Refusal> {
    Ok(if id.starts_with("all") {
        Some(Residence::AllProjects)
    } else if id.starts_with("gen") {
        Some(Residence::General)
    } else {
        match id.chars().next() {
            Some('a') => Some(in_project("p1")),
            Some('b') => Some(in_project("p2")),
            Some('m') => Some(Residence::Projects(HashSet::from([
                "p1".to_string(),
                "p2".to_string(),
            ]))),
            Some('g') => Some(Residence::Global),
            _ => None,
        }
    })
}

fn target(kind: Kind, id: &str) -> NamedId {
    NamedId::new(kind, id, Role::Target)
}

fn reference(kind: Kind, id: &str) -> NamedId {
    NamedId::new(kind, id, Role::Ref)
}

fn route(method: &str, pattern: &str) -> &'static BridgeRoute {
    route_for(method, pattern).unwrap_or_else(|| panic!("{method} {pattern} is not listed"))
}

fn has(ids: &[NamedId], kind: Kind, id: &str) -> bool {
    ids.iter().any(|named| named.kind == kind && named.id == id)
}

// ─── Token lifecycle ────────────────────────────────────────────────────────

#[test]
fn a_minted_token_is_random_prefixed_and_dies_with_its_guard() {
    let first = mint(scope(&["d1"])).unwrap();
    let second = mint(scope(&["d1"])).unwrap();
    assert_ne!(first.value(), second.value());
    assert!(first.value().starts_with(TOKEN_PREFIX));
    assert_eq!(
        first.value().len(),
        TOKEN_PREFIX.len() + 64,
        "256 bits in hex"
    );
    assert!(
        !format!("{first:?}").contains(first.value()),
        "Debug never shows it"
    );
    let value = first.value().to_owned();
    let grant = lookup(&value).expect("live while the guard is held");
    assert_eq!(grant.scope.discussion_ids, vec!["d1".to_string()]);
    drop(first);
    assert!(lookup(&value).is_none(), "revoked when the launch ends");
    assert!(
        lookup(second.value()).is_some(),
        "another launch is unaffected"
    );
    assert!(lookup("not-a-bridge-token").is_none());
}

/// E-01 — a launch that owns nothing still gets a token.
#[test]
fn a_launch_that_owns_nothing_still_gets_a_token() {
    let guard = mint(BridgeScope::default()).expect("always minted");
    let grant = lookup(guard.value()).unwrap();
    assert!(grant.scope.owns_nothing());
}

/// E-02 — a grant past its deadline is refused.
#[test]
fn a_token_past_its_lifetime_is_dead() {
    let guard = mint_with_lifetime(scope(&["d1"]), Duration::ZERO).unwrap();
    assert!(lookup(guard.value()).is_none());
    let live = mint_with_lifetime(scope(&["d1"]), Duration::from_secs(60)).unwrap();
    assert!(lookup(live.value()).is_some());
}

/// B-17 / E-04 — the bound project is frozen on first use.
#[test]
fn the_bound_project_is_frozen_on_first_use() {
    let grant = grant(&["a-room"]);
    assert_eq!(grant.freeze(Some("p1".into())), Ok(Some("p1".into())));
    assert_eq!(grant.freeze(Some("p1".into())), Ok(Some("p1".into())));
    assert!(grant.freeze(None).is_err(), "moving to no project kills it");
    assert!(grant.freeze(Some("p2".into())).is_err());
}

/// E-03 — the operator token comparison.
#[test]
fn the_operator_token_comparison_is_exact() {
    assert!(operator_token_matches(Some("secret-token"), "secret-token"));
    assert!(!operator_token_matches(
        Some("secret-token"),
        "secret-tokeN"
    ));
    assert!(!operator_token_matches(Some("secret-token"), "secret"));
    assert!(!operator_token_matches(Some("secret-token"), ""));
    assert!(!operator_token_matches(None, "anything"));
}

/// B3-16 — the helper compares digests, never the strings themselves.
#[test]
fn the_operator_token_helper_compares_digests_only() {
    let source = include_str!("bridge_token.rs");
    let start = source
        .find("pub fn operator_token_matches(")
        .expect("helper present");
    let body = &source[start..start + source[start..].find("\n}\n").unwrap()];
    assert!(
        body.contains("(digest(expected), digest(presented))"),
        "{body}"
    );
    assert!(
        body.contains(".fold(0u8"),
        "accumulated, not short-circuited: {body}"
    );
    for raw in [
        "expected == presented",
        "presented == expected",
        "expected.as_bytes() ==",
        "== presented",
        "left == right",
        "starts_with",
    ] {
        assert!(!body.contains(raw), "raw comparison `{raw}` in {body}");
    }
}

/// E-03 — both the HTTP and the WebSocket paths go through the helper.
#[test]
fn both_auth_paths_compare_the_operator_token_in_constant_time() {
    for (name, source) in [
        (
            "lib.rs",
            crate::core::test_mode::repository_source("src/lib.rs"),
        ),
        (
            "api/ws.rs",
            crate::core::test_mode::repository_source("src/api/ws.rs"),
        ),
    ] {
        assert!(
            source.contains("operator_token_matches("),
            "{name} must compare with operator_token_matches"
        );
        for raw in [
            "bearer == expected",
            "== Some(expected)",
            "Some(credential.as_str())",
        ] {
            assert!(!source.contains(raw), "{name} still compares with `{raw}`");
        }
    }
}

// ─── Route list ─────────────────────────────────────────────────────────────

#[test]
fn the_positive_list_has_no_secret_class_route_and_no_duplicate() {
    for (method, pattern) in SECRET_CLASS {
        assert!(
            route_for(method, pattern).is_none(),
            "{method} {pattern} must never accept a bridge token"
        );
    }
    let mut seen = HashSet::new();
    for route in BRIDGE_ROUTES {
        assert!(
            seen.insert((route.method, route.pattern)),
            "duplicate {} {}",
            route.method,
            route.pattern
        );
        for (param, _) in route.params {
            assert!(
                route.pattern.contains(&format!("{{{param}}}")),
                "{} names a parameter it does not have: {param}",
                route.pattern
            );
        }
    }
}

/// Each listed pattern is a real route: a typo would silently refuse a call.
#[test]
fn every_listed_pattern_is_registered_in_the_router() {
    // (method, pattern) pairs of every `.route("…", get(..).post(..))` call.
    fn registered(source: &str) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for chunk in source.split(".route(").skip(1) {
            let mut depth = 1usize;
            let mut end = chunk.len();
            for (index, c) in chunk.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = index;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let call = &chunk[..end];
            let Some(pattern) = call.split('"').nth(1) else {
                continue;
            };
            let bytes = call.as_bytes();
            for method in ["get", "post", "put", "patch", "delete"] {
                let needle = format!("{method}(");
                let used = call.match_indices(&needle).any(|(at, _)| {
                    at == 0
                        || !(bytes[at - 1].is_ascii_alphanumeric()
                            || bytes[at - 1] == b'_'
                            || bytes[at - 1] == b':')
                });
                if used {
                    pairs.push((method.to_ascii_uppercase(), pattern.to_owned()));
                }
            }
        }
        pairs
    }
    let routes = registered(crate::core::test_mode::repository_source("src/lib.rs"));
    assert!(
        routes.len() > 300,
        "the parser reads the router: {}",
        routes.len()
    );
    for route in BRIDGE_ROUTES {
        assert!(
            routes
                .iter()
                .any(|(method, pattern)| method == route.method && pattern == route.pattern),
            "{} {} is not a route in lib.rs",
            route.method,
            route.pattern
        );
    }
}

/// B-09 — profiles and directives are read, never written, by a token; a
/// skill is created and updated like a Quick Prompt, deleted by a human only.
#[test]
fn the_agent_library_is_read_only_for_a_token() {
    for library in ["/api/profiles", "/api/directives"] {
        assert_eq!(route("GET", library).rule, Rule::Read);
        assert_eq!(route("POST", library).rule, Rule::Denied);
        let item = format!("{library}/{{id}}");
        assert_eq!(route("PUT", &item).rule, Rule::Denied);
        assert_eq!(route("DELETE", &item).rule, Rule::Denied);
    }
    assert_eq!(route("GET", "/api/skills").rule, Rule::Read);
    assert_eq!(route("POST", "/api/skills").rule, Rule::Write);
    assert_eq!(route("PUT", "/api/skills/{id}").rule, Rule::Write);
    assert_eq!(route("DELETE", "/api/skills/{id}").rule, Rule::Denied);
    assert!(route_for("POST", "/api/skills/{id}/versions/{version}/restore").is_none());
    let grant = grant(&["a-room"]);
    assert!(authorize(
        &grant,
        route("DELETE", "/api/skills/{id}"),
        Some("p1"),
        &[],
        world
    )
    .is_err());
}

/// A builtin skill or a pinned version is never a write target, whatever its
/// residence; a project's custom skill is, from that project only.
#[test]
fn only_a_project_s_custom_skill_is_written() {
    let grant = grant(&["a-room"]);
    let put = route("PUT", "/api/skills/{id}");
    let p1 = |_: Kind, _: &str| Ok(Some(Residence::Projects(HashSet::from(["p1".to_owned()]))));
    for (id, allowed) in [
        ("custom-own", true),
        ("custom-own@1", false),
        ("rust", false),
    ] {
        let ids = [target(Kind::Skill, id)];
        assert_eq!(
            authorize(&grant, put, Some("p1"), &ids, p1).is_ok(),
            allowed,
            "{id}"
        );
    }
    let ids = [target(Kind::Skill, "custom-own")];
    assert!(authorize(&grant, put, Some("p2"), &ids, p1).is_err());
    let global = |_: Kind, _: &str| Ok(Some(Residence::Global));
    assert!(authorize(&grant, put, Some("p1"), &ids, global).is_err());
}

// ─── Id collection ──────────────────────────────────────────────────────────

#[test]
fn ids_are_read_from_path_query_and_body_at_any_depth() {
    let route = route("GET", "/api/workflows/{id}/runs/{run_id}");
    let ids = collect_ids(
        route,
        &[
            ("id".into(), "wf-1".into()),
            ("run_id".into(), "run-1".into()),
        ],
        Some("project_id=p%2D1&unrelated=x&disc_id=d+2"),
        Some(&json!({
            "discussion_id": "d-body",
            "project_ids": ["p-a", "p-b", 7],
            "session_id": "ignored",
            "nested": {"project_id": "p-nested", "deeper": [{"qp_id": "qp-deep"}]}
        })),
    )
    .unwrap();
    for (kind, id) in [
        (Kind::Workflow, "wf-1"),
        (Kind::Run, "run-1"),
        (Kind::Project, "p-1"),
        (Kind::Discussion, "d 2"),
        (Kind::Discussion, "d-body"),
        (Kind::Project, "p-a"),
        (Kind::Project, "p-b"),
        (Kind::Project, "p-nested"),
        (Kind::QuickPrompt, "qp-deep"),
        (Kind::Project, "7"),
    ] {
        assert!(has(&ids, kind, id), "{kind:?} {id} missing from {ids:?}");
    }
    assert_eq!(ids.len(), 10, "{ids:?}");
}

/// B-01 / B-02 / F-01 — nested step refs and a workflow scope are collected.
#[test]
fn nested_step_references_and_scopes_are_collected() {
    let route = route("PUT", "/api/workflows/{id}");
    let ids = collect_ids(
        route,
        &[("id".into(), "a-wf".into())],
        None,
        Some(&json!({
            "steps": [
                {"sub_workflow_id": "X", "room_id": "room-x",
                 "batch_quick_prompt_id": "qp-x", "batch_chain_prompt_ids": ["qp-y"],
                 "quick_api_id": "qa-x", "api_config_id": "cfg-x", "page_id": "page-x",
                 "connection_id": "conn-x", "mcp_config_ids": ["mcp-x"],
                 "on_failure": [{"quick_prompt_id": "qp-z"}]}
            ],
            "project_scope": {"type": "Projects", "project_ids": ["other"]}
        })),
    )
    .unwrap();
    for (kind, id) in [
        (Kind::Workflow, "X"),
        (Kind::Discussion, "room-x"),
        (Kind::QuickPrompt, "qp-x"),
        (Kind::QuickPrompt, "qp-y"),
        (Kind::QuickApi, "qa-x"),
        (Kind::McpConfig, "cfg-x"),
        (Kind::Page, "page-x"),
        (Kind::Connection, "conn-x"),
        (Kind::McpConfig, "mcp-x"),
        (Kind::QuickPrompt, "qp-z"),
        (Kind::Project, "other"),
    ] {
        assert!(has(&ids, kind, id), "{kind:?} {id} missing from {ids:?}");
    }
}

/// B-16 — an import's workflow is parsed and walked; its own project fields
/// (replaced at import) and the resources it bundles are not looked up.
#[test]
fn an_import_s_content_is_walked() {
    let route = route("POST", "/api/workflows/import");
    let envelope = json!({
        "kind": "kronn.workflow",
        "workflow": {"id": "w-old", "project_id": "exporter-project",
            "steps": [{"sub_workflow_id": "b-child"}, {"quick_prompt_id": "qp-bundled"}]},
        "referenced_quick_prompts": [{"id": "qp-bundled", "project_id": "exporter-project"}]
    });
    let body = json!({"content": envelope.to_string(), "project_id": "p1"});
    let ids = collect_ids(route, &[], None, Some(&body)).unwrap();
    assert!(has(&ids, Kind::Workflow, "b-child"));
    assert!(
        !has(&ids, Kind::QuickPrompt, "qp-bundled"),
        "bundled: {ids:?}"
    );
    assert!(!has(&ids, Kind::Project, "exporter-project"), "{ids:?}");
    assert!(has(&ids, Kind::Project, "p1"));
    let not_json = json!({"content": "not json"});
    assert!(collect_ids(route, &[], None, Some(&not_json)).is_err());
}

/// B3-01 — only what the bundle lists is internal, per kind: a step's own
/// `id` or a room id never hides a reference.
#[test]
fn an_import_skips_only_the_resources_it_bundles() {
    let route = route("POST", "/api/workflows/import");
    let envelope = json!({
        "kind": "kronn.workflow",
        "version": 2,
        "workflow": {"id": "w-root", "steps": [
            {"id": "wf-p2", "sub_workflow_id": "wf-p2"},
            {"id": "s2", "options": [{"id": "room-p2"}], "room_id": "room-p2"},
            {"sub_workflow_id": "w-child", "quick_prompt_id": "w-child"}
        ]},
        "referenced_workflows": [{"id": "w-child", "steps": []}],
        "referenced_pages": [{"id": "page-old", "slug": "page-slug"}]
    });
    let body = json!({"content": envelope.to_string()});
    let ids = collect_ids(route, &[], None, Some(&body)).unwrap();
    assert!(has(&ids, Kind::Workflow, "wf-p2"), "{ids:?}");
    assert!(has(&ids, Kind::Discussion, "room-p2"), "{ids:?}");
    assert!(!has(&ids, Kind::Workflow, "w-child"), "bundled: {ids:?}");
    assert!(
        has(&ids, Kind::QuickPrompt, "w-child"),
        "a workflow id is not a bundled prompt: {ids:?}"
    );
}

/// B3-02 — a saved Quick Exec is a resource, at any depth.
#[test]
fn a_nested_quick_exec_reference_is_collected() {
    let route = route("PUT", "/api/workflows/{id}");
    let body = json!({"steps": [{"id": "s", "collect_api_data": {"sources": [
        {"alias": "a", "quick_exec_id": "qe-p2"}
    ]}}]});
    let ids = collect_ids(route, &[("id".into(), "a-wf".into())], None, Some(&body)).unwrap();
    assert!(has(&ids, Kind::QuickExec, "qe-p2"), "{ids:?}");
}

/// Default deny — an id-shaped key the gate cannot resolve is refused, in the
/// body at any depth, in an import's content and in the query.
#[test]
fn an_unknown_id_field_is_refused() {
    let put = route("PUT", "/api/workflows/{id}");
    let path = [("id".to_string(), "a-wf".to_string())];
    for body in [
        json!({"foo_id": "b-thing"}),
        json!({"steps": [{"widget_ids": ["b-thing"]}]}),
        json!({"steps": [{"thing_ref": "b-thing"}]}),
        json!({"steps": [{"task_references": ["KT-1"]}]}),
        json!({"nested": {"id": "b-thing"}}),
        json!({"parent_id": "msg-1"}),
    ] {
        assert!(
            collect_ids(put, &path, None, Some(&body)).is_err(),
            "{body} accepted"
        );
    }
    let refusal =
        collect_ids(put, &path, None, Some(&json!({"foo_id": "b-secret-id"}))).unwrap_err();
    assert!(!refusal.0.contains("b-secret-id"), "{}", refusal.0);
    // Reviewed plain keys, own ids and user data pass.
    let fine = json!({
        "id": "a-wf",
        "session_id": "s",
        "steps": [{"id": "s1", "skill_ids": ["x"], "api_body": {"user_id": 3},
                   "definition_of_done": [{"id": "d1"}]}]
    });
    assert!(collect_ids(put, &path, None, Some(&fine)).is_ok());
    let import = route("POST", "/api/workflows/import");
    let content = json!({"kind": "kronn.workflow",
        "workflow": {"id": "w", "steps": [{"foo_id": "b-thing"}]}});
    let body = json!({"content": content.to_string()});
    assert!(collect_ids(import, &[], None, Some(&body)).is_err());
    let list = route("GET", "/api/discussions");
    assert!(collect_ids(list, &[], Some("foo_id=b-thing"), None).is_err());
    assert!(collect_ids(list, &[], Some("limit=5&session_id=s"), None).is_ok());
    assert!(looks_like_id("ref") && looks_like_id("a_refs") && !looks_like_id("identity"));
}

/// B3-13 — only the count of the filtered list follows it.
#[test]
fn only_the_count_of_the_filtered_list_is_recomputed() {
    let grant = grant(&["a-room"]);
    let get = route("GET", "/api/workflows/{id}/runs/{run_id}");
    let mut data = json!({
        "batch_total": 12,
        "step_results_count": 2,
        "step_results": [{"discussion_id": "a-1"}, {"discussion_id": "b-1"}],
    });
    let known = residences(&[(Kind::Discussion, "a-1"), (Kind::Discussion, "b-1")]);
    scope_response(get, &mut data, &grant, Some("p1"), &known).unwrap();
    assert_eq!(data["step_results"].as_array().unwrap().len(), 1);
    assert_eq!(data["step_results_count"], 1);
    assert_eq!(data["batch_total"], 12, "{data}");
}

/// B-08 / B-18 / B-11 — task parents, task references and offers.
#[test]
fn task_parents_references_and_offers_are_collected() {
    let create = route("POST", "/api/planning/tasks");
    let ids = collect_ids(
        create,
        &[],
        None,
        Some(&json!({"title": "t", "parent_id": "b-task"})),
    )
    .unwrap();
    assert!(ids.contains(&target(Kind::Task, "b-task")), "{ids:?}");
    let disc = route("POST", "/api/disc/create");
    assert!(
        collect_ids(disc, &[], None, Some(&json!({"parent_id": "msg-1"}))).is_err(),
        "parent_id is a task only on planning routes, unknown elsewhere"
    );
    let prepare = route("POST", "/api/orchestration/tool/prepare");
    let ids = collect_ids(
        prepare,
        &[],
        None,
        Some(&json!({"task_reference": "KT-12"})),
    )
    .unwrap();
    assert!(has(&ids, Kind::Task, "KT-12"));
    let offer = route("POST", "/api/orchestration/accept-offer");
    let ids = collect_ids(offer, &[], None, Some(&json!({"offer_id": "o-1"}))).unwrap();
    assert!(ids.contains(&target(Kind::Offer, "o-1")));
}

// ─── Body preparation ───────────────────────────────────────────────────────

/// B-07 — a created resource lands in the token's project.
#[test]
fn creations_are_forced_into_the_bound_project() {
    for (pattern, field) in CREATE_ROUTES {
        let route = route("POST", pattern);
        let body = |extra: serde_json::Value| {
            let mut body = json!({"name": "x", "content": "{}"});
            body.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            body
        };
        let prepared = prepare_body(route, Some("p1"), Some(&body(json!({}))))
            .unwrap()
            .expect("project added");
        if *field == "project_ids" {
            assert_eq!(prepared[field], json!(["p1"]), "{pattern}");
        } else {
            assert_eq!(prepared[field], "p1", "{pattern}");
        }
        let null = prepare_body(route, Some("p1"), Some(&body(json!({*field: null}))))
            .unwrap()
            .expect("null replaced");
        assert_ne!(null[field], serde_json::Value::Null, "{pattern}");
    }
    // From a room without a project, a template, a saved call, a Page or a
    // workflow is general, as when a human creates it there (KT-1346); nothing else is.
    for pattern in [
        "/api/quick-prompts",
        "/api/quick-apis",
        "/api/pages",
        "/api/workflows",
    ] {
        // Only once a human granted the room « General · write ».
        let refused = prepare_body(route("POST", pattern), None, Some(&json!({"name": "x"})));
        assert!(refused.is_err(), "{pattern} needs the general grant");
        let mut reach = Reach::bound_only(None);
        reach.granted.general = true;
        let prepared = prepare_body_in(route("POST", pattern), &reach, Some(&json!({"name": "x"})));
        assert_eq!(prepared.unwrap(), None, "{pattern} stays general");
    }
    for pattern in ["/api/quick-execs", "/api/planning/tasks"] {
        let prepared = prepare_body(route("POST", pattern), None, Some(&json!({"name": "x"})));
        assert!(prepared.is_err(), "{pattern}");
    }
    let disc = route("POST", "/api/disc/create");
    assert!(prepare_body(disc, None, Some(&json!({"title": "x"}))).is_ok());
}

/// B-07 / B-17 — an update cannot move a resource out of the project.
#[test]
fn updates_cannot_move_a_resource_out_of_the_project() {
    for (method, pattern) in [
        ("PUT", "/api/workflows/{id}"),
        ("PATCH", "/api/discussions/{id}"),
        ("PUT", "/api/quick-apis/{id}"),
    ] {
        let route = route(method, pattern);
        assert!(prepare_body(route, Some("p1"), Some(&json!({"project_id": null}))).is_err());
        assert!(prepare_body(route, Some("p1"), Some(&json!({"project_id": "p2"}))).is_err());
    }
    let task = route("PATCH", "/api/planning/tasks/{id}");
    assert!(prepare_body(task, Some("p1"), Some(&json!({"project_ids": []}))).is_err());
    // A Quick API update keeps the project the handler would otherwise reset.
    let qa = route("PUT", "/api/quick-apis/{id}");
    let kept = prepare_body(qa, Some("p1"), Some(&json!({"name": "x"})))
        .unwrap()
        .unwrap();
    assert_eq!(kept["project_id"], "p1");
}

/// KT-1954 — the session a token's planning actor names is a claim: the gate
/// marks it so on every planning write, whatever the body said about it.
#[test]
fn a_token_planning_actor_session_is_marked_as_a_claim() {
    for (method, pattern) in [
        ("POST", "/api/planning/tasks"),
        ("PATCH", "/api/planning/tasks/{id}"),
        ("PATCH", "/api/planning/tasks/{id}/dod/{dod_id}"),
    ] {
        for body in [
            json!({"actor": {"kind": "human", "id": "Codex", "session_id": "s", "token_declared": false}}),
            json!({"actor": {"id": "Codex", "session_id": "s"}}),
            json!({}),
        ] {
            let prepared = prepare_body(route(method, pattern), Some("p1"), Some(&body))
                .unwrap()
                .unwrap();
            assert_eq!(prepared["actor"]["kind"], "agent", "{pattern}");
            assert_eq!(prepared["actor"]["token_declared"], true, "{pattern}");
        }
    }
    // A struct reads from an array too, field by position: the gate would
    // rewrite nothing in it, so it is refused on every route, whatever it holds.
    for (method, pattern) in [
        ("POST", "/api/planning/tasks"),
        ("PATCH", "/api/planning/tasks/{id}"),
        ("PATCH", "/api/planning/tasks/{id}/dod/{dod_id}"),
        ("POST", "/api/quick-execs"),
    ] {
        for body in [
            json!([null, {"kind": "human", "id": "romu"}]),
            json!("x"),
            json!(3),
            json!(null),
        ] {
            assert!(
                prepare_body(route(method, pattern), Some("p1"), Some(&body)).is_err(),
                "{pattern} {body}"
            );
        }
    }
    // A human's body is never marked: the field is not read back from the wire
    // as true unless the gate wrote it, and it is never sent out.
    let human: crate::models::PlanningActor =
        serde_json::from_value(json!({"kind": "human", "id": "romu"})).unwrap();
    assert!(!human.token_declared);
    assert!(serde_json::to_value(&human)
        .unwrap()
        .get("token_declared")
        .is_none());
}

/// B-03 / B-16 — a workflow may be scoped to the token's project only.
#[test]
fn workflow_scopes_stay_within_the_bound_project() {
    let put = route("PUT", "/api/workflows/{id}");
    let all = json!({"project_scope": {"type": "All"}});
    let other = json!({"project_scope": {"type": "Projects", "project_ids": ["p2"]}});
    let wider = json!({"project_scope": {"type": "Projects", "project_ids": ["p1", "p2"]}});
    let own = json!({"project_scope": {"type": "Projects", "project_ids": ["p1"]}});
    let none = json!({"project_scope": null});
    assert!(prepare_body(put, Some("p1"), Some(&all)).is_err());
    assert!(prepare_body(put, Some("p1"), Some(&other)).is_err());
    assert!(prepare_body(put, Some("p1"), Some(&wider)).is_err());
    assert!(prepare_body(put, Some("p1"), Some(&own)).is_ok());
    assert!(prepare_body(put, Some("p1"), Some(&none)).is_ok());
    let import = route("POST", "/api/workflows/import");
    let content = json!({"workflow": {"project_scope": {"type": "All"}}}).to_string();
    assert!(prepare_body(import, Some("p1"), Some(&json!({"content": content}))).is_err());
}

#[test]
fn a_trigger_naming_no_project_gets_the_bound_one() {
    for pattern in RUNS_FOR_A_PROJECT {
        let route = route("POST", pattern);
        let body = prepare_body(route, Some("p1"), Some(&json!({"workflow_id": "w"})))
            .unwrap()
            .unwrap();
        assert_eq!(body["project_id"], "p1", "{pattern}");
    }
    let trigger = route("POST", "/api/mcp/workflow-trigger");
    assert!(prepare_body(trigger, Some("p1"), Some(&json!({"project_id": "p2"}))).is_err());
    let append = route("POST", "/api/disc/append");
    assert!(prepare_body(append, Some("p1"), Some(&json!({})))
        .unwrap()
        .is_none());
}

/// KT-2209 — the body an older bridge sends to `qp_run` / `qp_batch_run`
/// under a token (`{qp_id, fallback_project_id}`) is admitted when the
/// fallback is the token's project, and refused when it names another.
#[test]
fn a_qp_launch_fallback_project_is_bounded_to_the_token_project() {
    let grant = grant(&["a-room"]);
    for pattern in ["/api/mcp/qp-run", "/api/mcp/qp-batch-run"] {
        let route = route("POST", pattern);
        let admit = |fallback: &str| {
            let raw = json!({"qp_id": "a-qp", "fallback_project_id": fallback});
            let body = prepare_body(route, Some("p1"), Some(&raw))
                .map_err(|refusal| refusal.0)?
                .unwrap_or(raw);
            let ids = collect_ids(route, &[], None, Some(&body)).map_err(|refusal| refusal.0)?;
            assert!(
                has(&ids, Kind::Project, fallback),
                "{pattern}: the fallback is a project id"
            );
            authorize(&grant, route, Some("p1"), &ids, world).map_err(|refusal| refusal.0)
        };
        assert_eq!(admit("p1"), Ok(()), "{pattern}: own project");
        assert!(admit("p2").is_err(), "{pattern}: another project");
    }
}

// ─── Authorization ──────────────────────────────────────────────────────────

#[test]
fn a_discussion_token_writes_only_its_own_room() {
    let grant = grant(&["a-room"]);
    let append = route("POST", "/api/disc/append");
    let own = [reference(Kind::Discussion, "a-room")];
    assert!(authorize(&grant, append, Some("p1"), &own, world).is_ok());
    for other in ["a-other-room", "b-room", "g-room"] {
        let ids = [reference(Kind::Discussion, other)];
        assert!(
            authorize(&grant, append, Some("p1"), &ids, world).is_err(),
            "append to {other} must be refused"
        );
    }
}

#[test]
fn a_discussion_the_launch_created_is_its_own() {
    let grant = grant(&["a-room"]);
    let append = route("POST", "/api/disc/append");
    let child = [reference(Kind::Discussion, "a-child")];
    assert!(authorize(&grant, append, Some("p1"), &child, world).is_err());
    grant.adopt_discussion("a-child");
    assert!(authorize(&grant, append, Some("p1"), &child, world).is_ok());
}

#[test]
fn reads_stay_inside_the_token_s_project() {
    let grant = grant(&["a-room"]);
    let meta = route("GET", "/api/discussions/{id}/meta");
    assert!(authorize(
        &grant,
        meta,
        Some("p1"),
        &[target(Kind::Discussion, "a-other")],
        world
    )
    .is_ok());
    assert!(authorize(
        &grant,
        meta,
        Some("p1"),
        &[target(Kind::Discussion, "b-room")],
        world
    )
    .is_err());
    let list = route("GET", "/api/discussions");
    assert!(authorize(
        &grant,
        list,
        Some("p1"),
        &[reference(Kind::Project, "p2")],
        world
    )
    .is_err());
    assert!(authorize(
        &grant,
        list,
        Some("p1"),
        &[reference(Kind::Project, "p1")],
        world
    )
    .is_ok());
    assert!(authorize(&grant, list, None, &[reference(Kind::Project, "p1")], world).is_err());
    // An id that resolves to nothing is refused, never let through.
    assert!(authorize(
        &grant,
        list,
        Some("p1"),
        &[reference(Kind::Task, "zzz")],
        world
    )
    .is_err());
}

/// C-01 — a project-less discussion is private to its own launches.
#[test]
fn a_general_discussion_is_private_to_its_launches() {
    let grant = grant(&["g-own"]);
    let meta = route("GET", "/api/discussions/{id}/meta");
    assert!(authorize(
        &grant,
        meta,
        Some("p1"),
        &[target(Kind::Discussion, "g-other")],
        world
    )
    .is_err());
    assert!(authorize(
        &grant,
        meta,
        None,
        &[target(Kind::Discussion, "g-other")],
        world
    )
    .is_err());
    assert!(authorize(
        &grant,
        meta,
        None,
        &[target(Kind::Discussion, "g-own")],
        world
    )
    .is_ok());
}

/// B-04 / F-02 — shared resources are read, never written.
#[test]
fn shared_resources_are_read_never_written() {
    let grant = grant(&["a-room"]);
    for (method, pattern, kind) in [
        ("PUT", "/api/workflows/{id}", Kind::Workflow),
        ("PUT", "/api/quick-prompts/{id}", Kind::QuickPrompt),
        ("DELETE", "/api/quick-prompts/{id}", Kind::QuickPrompt),
        ("PUT", "/api/quick-apis/{id}", Kind::QuickApi),
        ("PUT", "/api/quick-execs/{id}", Kind::QuickExec),
        ("PATCH", "/api/planning/tasks/{id}", Kind::Task),
    ] {
        let write = route(method, pattern);
        for shared in ["g-res", "all-res", "m-res"] {
            assert!(
                authorize(&grant, write, Some("p1"), &[target(kind, shared)], world).is_err(),
                "{method} {pattern} on {shared}"
            );
        }
        assert!(authorize(&grant, write, Some("p1"), &[target(kind, "a-res")], world).is_ok());
    }
    let read = route("GET", "/api/workflows/{id}");
    for shared in ["g-res", "all-res", "m-res"] {
        assert!(authorize(
            &grant,
            read,
            Some("p1"),
            &[target(Kind::Workflow, shared)],
            world
        )
        .is_ok());
    }
    // Referencing a shared resource from an own one is a read.
    let put = route("PUT", "/api/workflows/{id}");
    let ids = [
        target(Kind::Workflow, "a-wf"),
        reference(Kind::QuickPrompt, "g-qp"),
    ];
    assert!(authorize(&grant, put, Some("p1"), &ids, world).is_ok());
    let foreign = [
        target(Kind::Workflow, "a-wf"),
        reference(Kind::Workflow, "b-child"),
    ];
    assert!(authorize(&grant, put, Some("p1"), &foreign, world).is_err());
}

/// B-05 / B-06 / F-03 — effects on shared resources only where the handler
/// runs them for the bound project, and never for a project-less token on a
/// resource serving every project.
#[test]
fn effects_on_shared_resources_follow_the_handler() {
    let grant = grant(&["a-room"]);
    let trigger = route("POST", "/api/mcp/workflow-trigger");
    assert!(authorize(
        &grant,
        trigger,
        Some("p1"),
        &[target(Kind::Workflow, "a-wf")],
        world
    )
    .is_ok());
    assert!(authorize(
        &grant,
        trigger,
        Some("p1"),
        &[target(Kind::Workflow, "b-wf")],
        world
    )
    .is_err());
    assert!(authorize(
        &grant,
        trigger,
        Some("p1"),
        &[target(Kind::Workflow, "g-wf")],
        world
    )
    .is_ok());
    assert!(authorize(
        &grant,
        trigger,
        None,
        &[target(Kind::Workflow, "all-wf")],
        world
    )
    .is_err());
    let resume = route("POST", "/api/workflow-runs/{run_id}/resume");
    assert!(authorize(
        &grant,
        resume,
        Some("p1"),
        &[target(Kind::Run, "g-run")],
        world
    )
    .is_err());
    let qa = route("POST", "/api/quick-apis/{id}/run");
    assert!(authorize(&grant, qa, None, &[target(Kind::QuickApi, "g-qa")], world).is_ok());
    let call = route("POST", "/api/agent-api/call");
    assert!(authorize(
        &grant,
        call,
        Some("p1"),
        &[reference(Kind::McpConfig, "gen-cfg")],
        world
    )
    .is_err());
    assert!(authorize(
        &grant,
        call,
        None,
        &[reference(Kind::McpConfig, "gen-cfg")],
        world
    )
    .is_ok());
    assert!(authorize(
        &grant,
        call,
        Some("p1"),
        &[reference(Kind::McpConfig, "b-cfg")],
        world
    )
    .is_err());
}

#[test]
fn a_failed_lookup_refuses() {
    let grant = grant(&["a-room"]);
    let meta = route("GET", "/api/discussions/{id}/meta");
    let broken = |_: Kind, _: &str| Err(Refusal("db down".into()));
    assert!(authorize(
        &grant,
        meta,
        Some("p1"),
        &[target(Kind::Discussion, "a-other")],
        broken
    )
    .is_err());
}

// ─── Response scoping ───────────────────────────────────────────────────────

fn residences(entries: &[(Kind, &str)]) -> Residences {
    entries
        .iter()
        .map(|(kind, id)| {
            let place = world(*kind, id).unwrap();
            (
                (*kind, id.to_string()),
                place.map(|place| (*kind, id.to_string(), place)),
            )
        })
        .collect()
}

/// B-13 — default deny, any depth, typed ids, counts follow.
#[test]
fn responses_are_scoped_at_any_depth() {
    let grant = grant(&["a-room"]);
    let route = route("GET", "/api/mcp/workflow-run-discussions/{run_id}");
    let mut data = json!({
        "disc_count": 3,
        "discussions": [
            {"disc_id": "a-1"},
            {"disc_id": "b-1"},
            {"run": {"project_id": "p2"}},
            {"wrap": {"deeper": [{"discussion_id": "b-2"}, {"discussion_id": "a-3"}]}},
        ]
    });
    let known = residences(&[
        (Kind::Discussion, "a-1"),
        (Kind::Discussion, "b-1"),
        (Kind::Discussion, "b-2"),
        (Kind::Discussion, "a-3"),
    ]);
    scope_response(route, &mut data, &grant, Some("p1"), &known).unwrap();
    let kept = data["discussions"].as_array().unwrap();
    assert_eq!(kept.len(), 2, "{data}");
    assert_eq!(data["disc_count"], 2, "count recomputed");
    assert_eq!(
        kept[1]["wrap"]["deeper"].as_array().unwrap().len(),
        1,
        "a depth-3 list is filtered too"
    );
    // A discussion named under another key, at the root: refused.
    let status = route_for("GET", "/api/disc/session-status").unwrap();
    let mut session = json!({"bound_disc_id": "b-disc"});
    let known = residences(&[(Kind::Discussion, "b-disc")]);
    assert!(scope_response(status, &mut session, &grant, Some("p1"), &known).is_err());
    // An id that resolves to nothing hides its object.
    let mut unknown = json!([{"workflow_id": "ghost"}, {"workflow_id": "a-wf"}]);
    let known = residences(&[(Kind::Workflow, "a-wf")]);
    let runs = route_for("GET", "/api/workflows/{id}/runs").unwrap();
    scope_response(runs, &mut unknown, &grant, Some("p1"), &known).unwrap();
    assert_eq!(unknown.as_array().unwrap().len(), 1);
}

/// KT-2102 — a room's own agent keeps every row of its room's scope journal,
/// without the project a row names when the token does not reach it. Any
/// other token loses the row, as before.
#[test]
fn a_rooms_own_agent_keeps_its_scope_journal_without_the_projects_it_does_not_reach() {
    let get = route("GET", "/api/discussions/{id}/scope");
    let known = residences(&[(Kind::Discussion, "a-room")]);
    let journal = || {
        json!({
            "discussion_id": "a-room",
            "primary_project_id": "p1",
            "grants": [],
            "revoked": [
                {
                    "id": "grant-1", "discussion_id": "a-room", "project_id": "p2",
                    "project_name": "infra", "access": "code", "source": "request",
                    "revoked_at": "2026-11-26T10:00:00Z", "revoked_reason": "trust level lowered"
                },
                {
                    "id": "grant-2", "discussion_id": "a-room", "project_id": "p1",
                    "project_name": "own", "access": "read", "source": "link"
                },
            ],
            "requests": [
                {
                    "id": "request-1", "discussion_id": "a-room", "project_id": "p2",
                    "project_name": "infra", "requested_name": "the infra repo",
                    "status": "pending"
                },
                {
                    "id": "request-2", "discussion_id": "a-room", "project_id": null,
                    "project_name": null, "requested_name": "ghost", "status": "pending"
                },
            ],
            "fingerprint": "f",
        })
    };
    let rows = |data: &serde_json::Value, list: &str| data[list].as_array().unwrap().len();
    let only_p1 = Reach::bound_only(Some("p1"));

    let mut own = grant(&["a-room"]);
    own.scope.room_grant_discussions = vec!["a-room".into()];
    let mut data = journal();
    scope_response_in(get, &mut data, &own, &only_p1, &known).unwrap();
    assert_eq!(
        (rows(&data, "revoked"), rows(&data, "requests")),
        (2, 2),
        "{data}"
    );
    let revoked = &data["revoked"][0];
    assert!(revoked["project_id"].is_null() && revoked["project_name"].is_null());
    // What the agent needs to say « the grant was revoked at T » is all there.
    assert_eq!(revoked["access"], "code");
    assert_eq!(revoked["revoked_at"], "2026-11-26T10:00:00Z");
    assert_eq!(revoked["revoked_reason"], "trust level lowered");
    // Its own project is named as before; the request keeps the words it was filed with.
    assert_eq!(data["revoked"][1]["project_id"], "p1");
    assert!(data["requests"][0]["project_id"].is_null());
    assert_eq!(data["requests"][0]["requested_name"], "the infra repo");
    let text = data.to_string();
    assert!(
        !text.contains("p2") && !text.contains("\"infra\""),
        "{text}"
    );

    // A project the room reaches is named, as it always was.
    let mut reaches_p2 = Reach::bound_only(Some("p1"));
    reaches_p2.granted.read.insert("p2".into());
    let mut data = journal();
    scope_response_in(get, &mut data, &own, &reaches_p2, &known).unwrap();
    assert_eq!(data["revoked"][0]["project_id"], "p2");
    assert_eq!(data["revoked"][0]["project_name"], "infra");

    // An active grant the token does not reach is dropped, never blanked: in
    // `grants` a blank project means every project.
    for reach in [Reach::bound_only(Some("p1")), Reach::bound_only(None)] {
        let mut data = journal();
        data["grants"] = json!([{
            "id": "grant-3", "discussion_id": "a-room", "project_id": "p2",
            "project_name": "infra", "access": "code", "source": "link"
        }]);
        scope_response_in(get, &mut data, &own, &reach, &known).unwrap();
        assert_eq!(rows(&data, "grants"), 0, "{data}");
    }
    // A row stored without a project (every project, or the general scope) is
    // left as stored, active or revoked: its source says what it was.
    let mut data = journal();
    data["grants"] = json!([{
        "id": "grant-4", "discussion_id": "a-room", "project_id": null,
        "project_name": null, "access": "plan", "source": "all"
    }]);
    data["revoked"] = json!([{
        "id": "grant-5", "discussion_id": "a-room", "project_id": null,
        "project_name": null, "access": "plan", "source": "general",
        "revoked_at": "2026-11-01T00:00:00Z"
    }]);
    let stored = (data["grants"].clone(), data["revoked"].clone());
    scope_response_in(get, &mut data, &own, &only_p1, &known).unwrap();
    assert_eq!((data["grants"].clone(), data["revoked"].clone()), stored);

    // A launch that holds no room grant (a step, a worker), and the agent of
    // another room, still lose the rows whole.
    let worker = grant(&["a-room"]);
    let mut sibling = grant(&["a-other"]);
    sibling.scope.room_grant_discussions = vec!["a-other".into()];
    for other in [&worker, &sibling] {
        let mut data = journal();
        scope_response_in(get, &mut data, other, &only_p1, &known).unwrap();
        assert_eq!(
            (rows(&data, "revoked"), rows(&data, "requests")),
            (1, 1),
            "{data}"
        );
        assert!(!data.to_string().contains("p2"), "{data}");
    }
}

/// C-01 — a project-less discussion not owned is absent from lists.
#[test]
fn a_general_discussion_is_dropped_from_lists() {
    let grant = grant(&["a-room"]);
    let list = route("GET", "/api/discussions");
    let mut data = json!([
        {"id": "a-room", "project_id": "p1"},
        {"id": "g-other", "project_id": null},
    ]);
    let known = residences(&[(Kind::Discussion, "a-room"), (Kind::Discussion, "g-other")]);
    scope_response(list, &mut data, &grant, Some("p1"), &known).unwrap();
    assert_eq!(data.as_array().unwrap().len(), 1, "{data}");
}

/// A resource's own child lists are not typed as the resource's kind.
#[test]
fn a_resource_s_own_lists_are_not_mistaken_for_the_resource() {
    let grant = grant(&["a-room"]);
    let get = route("GET", "/api/workflows/{id}");
    let mut data =
        json!({"id": "a-wf", "project_id": "p1", "steps": [{"id": "step-1", "name": "s"}]});
    let known = residences(&[(Kind::Workflow, "a-wf")]);
    scope_response(get, &mut data, &grant, Some("p1"), &known).unwrap();
    assert_eq!(data["steps"].as_array().unwrap().len(), 1);
}

/// B-14 — an id resolver answer naming another project's config is refused.
#[test]
fn a_resolved_config_outside_the_project_is_refused() {
    let grant = grant(&["a-room"]);
    let resolve = route("GET", "/api/resolve/{id}");
    let mut data = json!({"kind": "mcp_config", "id": "b-cfg", "title": "x"});
    let known = residences(&[(Kind::McpConfig, "b-cfg")]);
    assert!(scope_response(resolve, &mut data, &grant, Some("p1"), &known).is_err());
}

#[test]
fn query_values_are_percent_decoded() {
    assert_eq!(percent_decode("a%20b+c"), "a b c");
    assert_eq!(percent_decode("%E2%9C%93"), "✓");
    assert_eq!(percent_decode("100%"), "100%");
    assert_eq!(percent_decode("%zz"), "%zz");
}

#[test]
fn workflow_scopes_are_read_from_their_json() {
    assert_eq!(
        workflow_residence(Some("p1".into()), Some(r#"{"type":"All"}"#.into())),
        Residence::AllProjects
    );
    assert_eq!(
        workflow_residence(
            Some("p1".into()),
            Some(r#"{"type":"Projects","project_ids":["p2"]}"#.into())
        ),
        Residence::Projects(HashSet::from(["p1".to_string(), "p2".to_string()]))
    );
    assert_eq!(workflow_residence(None, None), Residence::Global);
    assert_eq!(
        workflow_residence(Some("p1".into()), None),
        in_project("p1")
    );
}

/// B-10 / B3-04 / B3-05 — every request type carrying a caller-supplied
/// session, invite or resume credential is reviewed here, with how the gate
/// resolves the discussion it reaches. A new one fails until it is listed.
#[test]
fn every_session_keyed_request_is_reviewed() {
    const REVIEWED: &[(&str, &str)] = &[
        (
            "ReportTelemetryRequest",
            "Own route: the discussion in the path",
        ),
        ("PeerJoinRequest", "/api/discussions/peer-join"),
        ("PeerResumeRequest", "/api/discussions/peer-resume"),
        ("CliToolsRequest", "/api/discussions/{id}/cli-tools"),
        ("FollowRequest", "/api/discussions/{id}/follows"),
        (
            "OrchestratorReturnResumeRequest",
            "/api/discussions/orchestrator-return-resume",
        ),
        (
            "WorkflowStepJoinRequest",
            "discussion_id and run_id checked",
        ),
        ("PeerLeaveRequest", "/api/discussions/peer-leave"),
        ("WaitForPeerQuery", "Own route: the discussion in the path"),
        (
            "DiscMetaQuery",
            "the discussion in the path; the session must be live in it",
        ),
        (
            "SettleTurnsRequest",
            "Own route: the discussion in the path; the session must be live in it",
        ),
        (
            "ClaimByTokenRequest",
            "remote peers only: refused for a token",
        ),
        ("DiscCreateRequest", "/api/disc/create"),
        ("DiscAppendRequest", "Own route: disc_id"),
        ("McpQpRunRequest", "launch attribution only, no rights or target from the credential"),
        ("McpQpBatchRunRequest", "launch attribution only, no rights or target from the credential"),
        ("McpTriggerWorkflowRequest", "launch attribution only, no rights or target from the credential"),
        ("AssetFromFile", "origin of the file only, no rights or target from the credential"),
        ("AssetWritten", "origin of the export only, no rights or target from the credential"),
        ("GenerateMediaRequest", "launch attribution only, no rights or target from the credential"),
        ("DiscLinkRequest", "/api/disc/link"),
        ("DiscTransferSessionRequest", "/api/disc/transfer-session"),
        ("DiscSessionStatusQuery", "/api/disc/session-status"),
        ("DiscUnlinkRequest", "/api/disc/unlink"),
        ("DiscFindBySessionQuery", "/api/disc/find_by_session"),
        ("DiscWorkspaceQuery", "/api/disc/workspace"),
        ("DiscWorkspaceSetRequest", "/api/disc/workspace"),
        (
            "DiscWorkspaceHistoryLeaseRequest",
            "/api/disc/workspace/history-lease",
        ),
        (
            "AgentRunRequest",
            "own discussion by path; `code` goes through task_exec_launch",
        ),
        ("TaskExecPrepareRequest", "joined session's room + ids"),
        ("TaskExecLaunchRequest", "joined session's room + ids"),
        ("TaskExecCallerRequest", "joined session's room + ids"),
        ("TaskExecCancelRequest", "joined session's room + ids"),
        ("TaskExecReassignRequest", "joined session's room + ids"),
        ("AcceptOfferRequest", "/api/orchestration/accept-offer"),
        ("DeliverRequest", "joined session's room + ids"),
        ("ReviewRequest", "joined session's room + ids"),
        ("PlanningActor", "planning writes: forced to an agent actor"),
        (
            "PlanningWrite",
            "task and DoD writes: live_check_principal verifies the execution and grant in the write transaction",
        ),
        ("WsAuthQuery", "the WebSocket refuses a bridge token"),
        (
            "SendMessageRequest",
            "human message routes: not on BRIDGE_ROUTES",
        ),
        ("TokenOverride", "secret-class: not on BRIDGE_ROUTES"),
        (
            "SetProjectGithubConnectionRequest",
            "secret-class: not on BRIDGE_ROUTES",
        ),
        ("DiscSourceHistoryEntry", "a stored row, never a request"),
        ("DiscSourceBinding", "a stored row, never a request"),
        ("DiscSearchHit", "a stored row, never a request"),
        ("WorkspaceHistoryLease", "a stored row, never a request"),
        ("DiscussionSession", "a stored row, never a request"),
        ("InviteTokenIssued", "a server answer, never a request"),
        ("StrongCodeWindow", "a server answer, never a request"),
        ("JoinViaTokenResult", "a server answer, never a request"),
        ("WorkflowAgentAttempt", "a stored row, never a request"),
        ("PlanningTaskEvent", "a stored row, never a request"),
        ("TaskExecutionEvent", "a stored row, never a request"),
        ("TaskExecutionAuditEvent", "a stored row, never a request"),
        (
            "TaskExecutionWorkerSession",
            "a stored row, never a request",
        ),
    ];
    let found =
        deserialized_session_keyed_types(&std::path::Path::new(crate::BACKEND_DIR).join("src"));
    let unreviewed: Vec<&String> = found
        .iter()
        .filter(|name| !REVIEWED.iter().any(|(reviewed, _)| reviewed == name))
        .collect();
    assert!(
        unreviewed.is_empty(),
        "these carry a caller-supplied session or credential: review them here: {unreviewed:?}"
    );
    for (_, how) in REVIEWED {
        if how.starts_with("/api/") {
            assert!(
                SESSION_KEYED_ROUTES
                    .iter()
                    .any(|(_, pattern)| pattern == how),
                "{how} must resolve its session's discussion"
            );
        }
    }
    for (method, pattern) in SESSION_KEYED_ROUTES {
        assert!(route_for(method, pattern).is_some(), "{method} {pattern}");
    }
}

/// B3-14 — a token's learning proposal is its project's; a preference, which
/// applies to every project, is refused.
#[test]
fn a_learning_proposal_is_forced_into_the_bound_project() {
    let propose = route("POST", "/api/learnings/propose");
    let body = json!({"claim": "c", "kind": "fact", "evidence": []});
    let forced = prepare_body(propose, Some("p1"), Some(&body))
        .unwrap()
        .unwrap();
    assert_eq!(forced["project_id"], "p1");
    let preference = json!({"claim": "c", "kind": "preference", "evidence": []});
    assert!(prepare_body(propose, Some("p1"), Some(&preference)).is_err());
    assert!(prepare_body(propose, None, Some(&body)).is_err());
}

/// B3-05 — a token never takes a session over from another discussion.
#[test]
fn a_token_cannot_force_a_session_reassignment() {
    let link = route("POST", "/api/disc/link");
    let body = json!({"disc_id": "a-room", "source_agent": "Codex",
        "source_session_id": "s", "force_reassign": true});
    assert!(prepare_body(link, Some("p1"), Some(&body)).is_err());
}

/// Wire names that carry a caller-supplied session or credential.
const KEYED_FIELDS: &[&str] = &[
    "session_id",
    "source_session_id",
    "source_binding_session_id",
    "actor_session_id",
    "token",
    "resume_token",
    "next_resume_token",
    "session_credential",
    "publication_grant",
];

/// Every `Deserialize` struct or enum under `root` with a field whose wire
/// name (its serde `rename`, `alias`, else its name, any case) is keyed.
/// A server answer (`…Response`) is skipped.
fn deserialized_session_keyed_types(root: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                found.extend(
                    session_keyed_types_in(&source)
                        .unwrap_or_else(|error| panic!("{}: {error}", path.display())),
                );
            }
        }
    }
    found
}

fn session_keyed_types_in(source: &str) -> syn::Result<Vec<String>> {
    use syn::visit::Visit;

    fn normalized(name: &str) -> String {
        name.chars()
            .filter(|c| *c != '_' && *c != '-')
            .flat_map(char::to_lowercase)
            .collect()
    }
    fn serde_names(attrs: &[syn::Attribute]) -> Vec<String> {
        let mut names = Vec::new();
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("serde")) {
            let _ = attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("rename") || meta.path.is_ident("alias") {
                    if let Ok(value) = meta.value() {
                        if let Ok(literal) = value.parse::<syn::LitStr>() {
                            names.push(literal.value());
                        }
                    }
                } else if let Ok(value) = meta.value() {
                    let _ = value.parse::<syn::Expr>();
                }
                Ok(())
            });
        }
        names
    }
    fn derives_deserialize(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|attr| match &attr.meta {
            syn::Meta::List(list) if attr.path().is_ident("derive") => {
                list.tokens.to_string().contains("Deserialize")
            }
            _ => false,
        })
    }
    fn keyed(fields: &syn::Fields) -> bool {
        let keyed: Vec<String> = KEYED_FIELDS.iter().map(|name| normalized(name)).collect();
        fields.iter().any(|field| {
            let mut names = serde_names(&field.attrs);
            if let Some(ident) = &field.ident {
                names.push(ident.to_string());
            }
            names.iter().any(|name| keyed.contains(&normalized(name)))
        })
    }
    struct Scan(Vec<String>);
    impl<'ast> Visit<'ast> for Scan {
        fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
            if derives_deserialize(&item.attrs) && keyed(&item.fields) {
                self.0.push(item.ident.to_string());
            }
            syn::visit::visit_item_struct(self, item);
        }
        fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
            if derives_deserialize(&item.attrs)
                && item.variants.iter().any(|variant| keyed(&variant.fields))
            {
                self.0.push(item.ident.to_string());
            }
            syn::visit::visit_item_enum(self, item);
        }
    }
    let mut scan = Scan(Vec::new());
    scan.visit_file(&syn::parse_file(source)?);
    scan.0.retain(|name| !name.ends_with("Response"));
    Ok(scan.0)
}

/// B5-07 — the scan sees a renamed field, an enum variant and a derive
/// followed by a doc comment holding `;`.
#[test]
fn the_session_scan_reads_serde_names_and_enums() {
    let mut found = session_keyed_types_in(
        "#[derive(Deserialize)]\n/// a; b\nstruct Renamed { #[serde(rename = \"session_id\")] s: String }\n\
         #[derive(Debug, serde::Deserialize)]\nenum Req { Join { resume_token: String } }\n\
         #[derive(Deserialize)]\nstruct Camel { #[serde(rename = \"sessionCredential\")] c: String }\n\
         #[derive(Deserialize)]\nstruct Plain { name: String }\n\
         #[derive(Serialize)]\nstruct Out { session_id: String }\n",
    )
    .unwrap();
    found.sort();
    assert_eq!(found, ["Camel", "Renamed", "Req"]);
}

/// KT-1381 — the local ComfyUI is a media connection no table row holds; the
/// guard must let an agent name it, and still refuse a connection that exists
/// nowhere.
#[tokio::test]
async fn the_local_comfyui_connection_resides_globally_without_a_row() {
    let db = crate::db::Database::open_in_memory().unwrap();
    let found = db
        .with_read_conn(|conn| {
            Ok((
                residence(conn, Kind::Connection, "local:comfyui")?,
                residence(conn, Kind::Connection, "@comfyui")?,
                residence(conn, Kind::Connection, "nowhere")?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(found.0, Some(Residence::Global));
    assert_eq!(found.1, Some(Residence::Global));
    assert_eq!(found.2, None);
}

/// KT-1381 — an agent cannot repoint ComfyUI, pick its models or start a
/// multi-gigabyte download: none of its routes accepts a bridge token.
#[test]
fn no_comfyui_route_accepts_a_bridge_token() {
    for (method, pattern) in [
        ("GET", "/api/comfyui/status"),
        ("PUT", "/api/comfyui/slots"),
        ("GET", "/api/comfyui/source"),
        ("POST", "/api/comfyui/pull"),
        ("PUT", "/api/comfyui/settings"),
        ("PUT", "/api/comfyui/model-family"),
    ] {
        assert!(
            route_for(method, pattern).is_none(),
            "{method} {pattern} must never accept a bridge token"
        );
    }
    assert!(BRIDGE_ROUTES
        .iter()
        .all(|route| !route.pattern.starts_with("/api/comfyui")));
}

/// KT-1492: no trust level, not even Full access, returns a credential to an
/// agent. The strip takes no trust input, so nothing can switch it off.
#[test]
fn credential_fields_are_stripped_at_any_depth_whatever_the_trust_level() {
    let mut inner = serde_json::Map::new();
    inner.insert("token_override".into(), json!("x"));
    let mut project = serde_json::Map::new();
    project.insert("name".into(), json!("p"));
    project.insert("token_override".into(), json!("ghp-other"));
    project.insert("nested".into(), serde_json::Value::Object(inner));
    let mut top = serde_json::Map::new();
    top.insert("token_override".into(), json!("ghp-raw"));
    top.insert(
        "projects".into(),
        json!([serde_json::Value::Object(project)]),
    );
    let mut value = serde_json::Value::Object(top);
    strip_credentials(&mut value);
    let text = value.to_string();
    assert!(!text.contains("token_override"), "{text}");
    assert!(!text.contains("ghp-"), "{text}");
}

/// KT-1492: no route of the bridge list reads or changes a trust level, so the
/// MCP bridge script gains no surface.
#[test]
fn no_bridge_route_reaches_a_trust_level() {
    assert!(BRIDGE_ROUTES
        .iter()
        .all(|route| !route.pattern.starts_with("/api/trust")));
}

/// KT-1492: a bridge token reaches a trust write only through the routes that
/// answer with no secret, and the gate admits them on a confirmation code.
#[test]
fn a_bridge_token_reaches_only_the_trust_writes_that_hand_back_no_secret() {
    for (method, pattern) in [
        ("PUT", "/api/trust/instance"),
        ("PUT", "/api/trust/rooms/{id}"),
        ("DELETE", "/api/trust/rooms/{id}"),
        ("PUT", "/api/trust/workflows/{id}"),
        ("DELETE", "/api/trust/workflows/{id}"),
        ("PUT", "/api/trust/instance/agents/{agent}"),
        ("DELETE", "/api/trust/rooms/{id}/agents/{agent}"),
        ("POST", "/api/trust/proof/disable"),
    ] {
        assert!(trust_confirm_route(method, pattern), "{method} {pattern}");
        assert!(route_for(method, pattern).is_none());
    }
    for (method, pattern) in [
        // They hand back the seed or the recovery codes: the reply would reach a model.
        ("POST", "/api/trust/proof/enroll"),
        ("POST", "/api/trust/proof/confirm"),
        ("POST", "/api/trust/proof/recovery-codes"),
        // Reads stay human.
        ("GET", "/api/trust"),
        ("GET", "/api/trust/audit"),
        ("GET", "/api/trust/instance"),
        ("GET", "/api/trust/proof"),
    ] {
        assert!(!trust_confirm_route(method, pattern), "{method} {pattern}");
    }
}

/// KT-1069: `Rule::Own` restricts only discussion ids to the launch's own; any
/// other target falls back to project scope. An `Own` route must therefore
/// target nothing but a discussion (or a context file under one).
#[test]
fn own_routes_name_only_discussion_targets() {
    const ALLOWED: &[Kind] = &[Kind::Discussion, Kind::ContextFile];
    // Keys the walker always reads as a target; no Own handler reads them.
    // A new target key must be reviewed against the Own routes before it joins.
    const INERT_TARGET_KEYS: &[&str] =
        &["task_execution_id", "execution_id", "offer_id", "parent_id"];
    let own: Vec<&BridgeRoute> = BRIDGE_ROUTES
        .iter()
        .filter(|route| route.rule == Rule::Own)
        .collect();
    assert!(!own.is_empty(), "the walk found no Own route");
    for route in own {
        let at = format!("{} {}", route.method, route.pattern);
        for (name, kind) in route.params {
            assert!(
                ALLOWED.contains(kind),
                "{at}: Own path parameter `{name}` is a {kind:?}, not an owned kind"
            );
        }
        let path_params: Vec<(String, String)> = route
            .params
            .iter()
            .map(|(name, _)| ((*name).to_owned(), "x".to_owned()))
            .collect();
        // One id-shaped key per body: a refusal is fine, a foreign target is not.
        // The key set is the walker's own, so a new target key is caught below.
        for key in TARGET_KEYS {
            assert!(
                INERT_TARGET_KEYS.contains(key),
                "{at}: new target key `{key}`"
            );
        }
        let keys = TARGET_KEYS
            .iter()
            .copied()
            .chain(ID_KEYS.iter().map(|(name, _)| *name));
        for key in keys {
            let body = json!({ key: "x" });
            let Ok(ids) = collect_ids(route, &path_params, None, Some(&body)) else {
                continue;
            };
            if INERT_TARGET_KEYS.contains(&key) {
                continue;
            }
            for named in ids.iter().filter(|named| named.role == Role::Target) {
                assert!(
                    ALLOWED.contains(&named.kind),
                    "{at}: body key `{key}` collects a {:?} target on an Own route",
                    named.kind
                );
            }
        }
    }
}

/// KT-2354 — a room's agent cannot move its room off its project: that would
/// end the human's campaigns there and stop their workers.
#[test]
fn a_bridge_token_cannot_change_its_rooms_project() {
    let patch = route("PATCH", "/api/discussions/{id}");
    for bound in [Some("p1"), None] {
        for value in [json!(""), json!(null), json!("p2")] {
            let refused = prepare_body(patch, bound, Some(&json!({ "project_id": value })));
            assert!(refused.is_err(), "{bound:?} {value}");
            let mut reach = Reach::bound_only(bound);
            reach.granted.full = true;
            let refused = prepare_body_in(patch, &reach, Some(&json!({ "project_id": value })));
            assert!(refused.is_err(), "Accès complet {bound:?} {value}");
        }
    }
}
