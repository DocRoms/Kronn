use super::*;
use crate::core::connection_import::{needs, ConnectionRemap, Imported};
use crate::db::resource_identities::{project_key, record_import_copy, CopyKind};
use crate::models::Workflow;
use serde_json::json;

const SOURCE: &str = "11111111-1111-4111-8111-111111111111";
const COPY: &str = "22222222-2222-4222-8222-222222222222";

/// One Kronn with two GitHub connections, one Jira without a name and one model connection.
/// `at` starts each id, so no two Kronns share one.
fn kronn(at: &str, first: &str) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    for (id, name) in [("mcp-github", "GitHub"), ("mcp-atlassian", "Atlassian")] {
        conn.execute(
            "INSERT OR IGNORE INTO mcp_servers (id, name, transport, source)
             VALUES (?1, ?2, '\"ApiOnly\"', '\"Manual\"')",
            [id, name],
        )
        .unwrap();
    }
    for (id, plugin, label) in [
        ("gh", "mcp-github", first),
        ("gh2", "mcp-github", "other"),
        ("jira", "mcp-atlassian", ""),
    ] {
        let config: crate::models::McpConfig = serde_json::from_value(json!({
            "id": format!("{at}-{id}"), "server_id": plugin, "label": label, "env_keys": [],
            "env_encrypted": "", "args_override": null, "is_global": true,
            "include_general": true, "project_ids": []}))
        .unwrap();
        crate::db::mcps::insert_config(&conn, &config).unwrap();
    }
    let model: crate::models::ExternalApiConnection = serde_json::from_value(json!({
        "id": format!("{at}-model"), "display_name": "Gateway", "mention_alias": "gateway",
        "endpoint": "https://api.example.test", "credential_slug": "gateway",
        "origin_preset": "other", "economy_model": null, "default_model": "m",
        "reasoning_model": null, "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    crate::db::external_api_connections::insert(&conn, &model).unwrap();
    conn
}

/// A workflow that names a connection everywhere one can be named.
fn everywhere(at: &str) -> Workflow {
    let (gh, gh2, jira) = (
        format!("{at}-gh"),
        format!("{at}-gh2"),
        format!("{at}-jira"),
    );
    let model = format!("{at}-model");
    let agent = json!({"agent": "Custom", "connection_id": model});
    serde_json::from_value(json!({
        "id": SOURCE, "name": "Reviews", "enabled": false, "actions": [],
        "trigger": {"type": "Watch", "api_plugin_slug": "mcp-github", "api_config_id": gh2,
            "interval": "0 * * * *"},
        "safety": {"sandbox": false, "max_files": null, "max_lines": null,
            "require_approval": false},
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        "steps": [
            {"name": "fetch", "step_type": {"type": "ApiCall"}, "agent": "Custom",
             "prompt_template": "", "api_plugin_slug": "mcp-github", "api_config_id": gh},
            {"name": "review", "step_type": {"type": "Agent"}, "agent": "Custom",
             "prompt_template": "x", "mcp_config_ids": [gh, jira],
             "agent_settings": {"connection_id": model},
             "shadows": [{"id": "s", "agent": agent}], "shadow_merge": {"agent": agent}},
            {"name": "decide", "step_type": {"type": "Decide"}, "agent": "Custom",
             "prompt_template": "", "decide": {"state": "x", "questions": [],
                 "connection_id": model}}],
        "on_failure": [
            {"name": "warn", "step_type": {"type": "ApiCall"}, "agent": "Custom",
             "prompt_template": "", "api_plugin_slug": "mcp-atlassian", "api_config_id": jira}]
    }))
    .unwrap()
}

fn export(at: &str) -> Value {
    json!({
        "kind": "kronn.workflow",
        "workflow": everywhere(at),
        "referenced_quick_prompts": [{"id": "qp", "connection_id": format!("{at}-model"),
            "agent_settings": {"connection_id": format!("{at}-model")}}],
        "referenced_quick_apis": [{"id": "qa", "api_plugin_slug": "mcp-github",
            "api_config_id": format!("{at}-gh")}],
        "connection_plugins": {format!("{at}-gh"): "mcp-github",
            format!("{at}-gh2"): "mcp-github", format!("{at}-jira"): "mcp-atlassian"},
    })
}

/// Every place the import binds is a place an export names, and no id of this Kronn is left.
#[test]
fn every_place_that_names_a_connection_is_named_and_bound() {
    let conn = kronn("here", "main");
    let mut bundle = export("here");
    name(&conn, &mut bundle).unwrap();
    let text = bundle.to_string();
    assert!(!text.contains("here-"), "{text}");
    assert_eq!(
        bundle["connection_plugins"],
        json!({"mcp-github/main": "mcp-github", "mcp-github/other": "mcp-github",
            "mcp-atlassian/Atlassian": "mcp-atlassian"})
    );

    let there = kronn("there", "main");
    let mut workflow: Workflow = serde_json::from_value(bundle["workflow"].clone()).unwrap();
    let plugins = serde_json::from_value(bundle["connection_plugins"].clone()).unwrap();
    let needs = needs(
        &there,
        &Imported {
            workflows: vec![&workflow],
            quick_prompts: Vec::new(),
            quick_apis: Vec::new(),
            plugins: &plugins,
            kept: &crate::core::connection_import::NONE_KEPT,
        },
        None,
    )
    .unwrap();
    let chosen: BTreeMap<_, _> = needs
        .iter()
        .map(|need| (need.id.as_str(), need.preselected.as_deref()))
        .collect();
    assert_eq!(
        chosen["mcp-github/main"],
        Some("there-gh"),
        "the one of that name, out of two"
    );
    assert_eq!(chosen["mcp-github/other"], Some("there-gh2"));
    assert_eq!(chosen["mcp-atlassian/Atlassian"], Some("there-jira"));
    ConnectionRemap::same_name(&needs).apply_to_workflow(&mut workflow, &plugins);
    let mut left = Vec::new();
    let mut value = serde_json::to_value(&workflow).unwrap();
    each("workflow", &mut value, &mut |_, place, id| {
        if is_name(id) {
            left.push(place.at.clone());
        }
    });
    // A Decide step takes only an OpenRouter connection, and shares its name with these.
    let models = [
        "steps/1/agent_settings/connection_id",
        "steps/1/shadow_merge/agent/connection_id",
        "steps/1/shadow/s",
        "steps/2/decide/connection_id",
    ];
    assert_eq!(left, models);
}

fn needs_of(conn: &Connection, content: &str) -> Vec<crate::models::ConnectionImportNeed> {
    let bundle: Value = serde_json::from_str(content).unwrap();
    needs(
        conn,
        &Imported {
            workflows: vec![&serde_json::from_value(bundle["workflow"].clone()).unwrap()],
            quick_prompts: Vec::new(),
            quick_apis: Vec::new(),
            plugins: &BTreeMap::new(),
            kept: &kept(conn, content, None).unwrap(),
        },
        None,
    )
    .unwrap()
}

/// Imports the workflow of `content` as [`COPY`], each name on the connection `choose` gives
/// where it may run; what was chosen before stays when the request names nothing.
fn import_into_b(conn: &Connection, content: &str, choose: impl Fn(&str) -> &'static str) {
    let needs = needs_of(conn, content);
    let choices: Vec<_> = needs
        .iter()
        .filter(|need| !need.kept)
        .map(|need| crate::models::ConnectionImportChoice {
            kind: need.kind.clone(),
            source_id: need.id.clone(),
            target_id: Some(choose(&need.id).to_string())
                .filter(|id| need.candidates.iter().any(|one| one.id == *id)),
        })
        .collect();
    let chosen = ConnectionRemap::new(conn, &needs, &choices).unwrap();
    let bundle: Value = serde_json::from_str(content).unwrap();
    let mut copy: Workflow = serde_json::from_value(bundle["workflow"].clone()).unwrap();
    copy.id = COPY.into();
    chosen.apply_to_workflow(&mut copy, &BTreeMap::new());
    crate::db::workflows::insert_workflow(conn, &copy).unwrap();
    let key = project_key(conn, None).unwrap();
    record_import_copy(conn, &key, CopyKind::Workflow, SOURCE, COPY).unwrap();
    let copies = BTreeMap::from([(SOURCE.into(), COPY.into())]);
    keep(conn, content, &copies, &chosen).unwrap();
}

/// What the copy exports, under the identity it came with.
fn exported(conn: &Connection) -> Value {
    let copy = crate::db::workflows::get_workflow(conn, COPY).unwrap();
    let mut bundle = json!({"workflow": copy});
    name(conn, &mut bundle).unwrap();
    bundle["workflow"]["id"] = json!(SOURCE);
    bundle
}

/// A reads with one account and writes with another; B has one for both. B's file still tells
/// them apart, whatever its steps are called since, and A finds its two accounts again.
#[test]
fn two_accounts_bound_to_one_stay_two_names() {
    let (a, b) = (kronn("a", "read"), kronn("b", "only"));
    let mut workflow = everywhere("a");
    workflow.steps[1].mcp_config_ids = vec!["a-gh".into(), "a-gh2".into()];
    crate::db::workflows::insert_workflow(&a, &workflow).unwrap();
    let mut first = json!({"workflow": crate::db::workflows::get_workflow(&a, SOURCE).unwrap()});
    name(&a, &mut first).unwrap();
    let content = first.to_string();
    import_into_b(&b, &content, |name| match name {
        "mcp-github/read" | "mcp-github/other" => "b-gh",
        "mcp-atlassian/Atlassian" => "b-jira",
        _ => "b-model",
    });
    let copy = crate::db::workflows::get_workflow(&b, COPY)
        .unwrap()
        .unwrap();
    assert_eq!(copy.steps[1].mcp_config_ids, ["b-gh"]);

    let shown = needs_of(&b, &content);
    for name in ["mcp-github/read", "mcp-github/other"] {
        let need = shown.iter().find(|need| need.id == name).unwrap();
        assert!(
            need.kept && need.preselected.as_deref() == Some("b-gh"),
            "{name}"
        );
    }
    // One of the two can go elsewhere, alone.
    let choice = crate::models::ConnectionImportChoice {
        kind: crate::core::connection_import::PLUGIN.into(),
        source_id: "mcp-github/other".into(),
        target_id: Some("b-gh2".into()),
    };
    let chosen = ConnectionRemap::new(&b, &shown, &[choice]).unwrap();
    assert_eq!(chosen.target(true, "mcp-github/other"), Some("b-gh2"));
    assert_eq!(chosen.target(true, "mcp-github/read"), Some("b-gh"));

    let back = exported(&b);
    assert_eq!(names_in(&back), names_in(&first));
    let found = kept(&a, &back.to_string(), None).unwrap();
    assert_eq!(found["mcp-github/read"].connection, "a-gh");
    assert_eq!(found["mcp-github/other"].connection, "a-gh2");

    let mut renamed = copy;
    assert!(renamed.steps.iter().all(|step| step.id.is_some()));
    renamed.steps[1].name = "renamed".into();
    renamed.steps.swap(0, 1);
    crate::db::workflows::update_workflow(&b, &renamed).unwrap();
    let list = &exported(&b)["workflow"]["steps"][0]["mcp_config_ids"];
    assert_eq!(*list, json!(["mcp-github/read", "mcp-github/other"]));
}

/// Every name of the workflow of `bundle`, with its place, in the order of the file.
fn names_in(bundle: &Value) -> Vec<(String, String)> {
    let mut names = Vec::new();
    each(
        "workflow",
        &mut bundle["workflow"].clone(),
        &mut |_, place, id| {
            names.push((place.at.clone(), id.clone()));
        },
    );
    names
}

/// A connection changed by hand since the import is shown next to the one chosen then: an
/// update asks which one, and the other steps of that name keep theirs.
#[test]
fn a_connection_changed_since_the_import_is_asked_again() {
    let (a, b) = (kronn("a", "read"), kronn("b", "only"));
    crate::db::workflows::insert_workflow(&a, &everywhere("a")).unwrap();
    let mut file = json!({"workflow": everywhere("a")});
    name(&a, &mut file).unwrap();
    let content = file.to_string();
    import_into_b(&b, &content, |name| match name {
        "mcp-atlassian/Atlassian" => "b-jira",
        "model/Gateway" => "b-model",
        _ => "b-gh",
    });
    let mut copy = crate::db::workflows::get_workflow(&b, COPY)
        .unwrap()
        .unwrap();
    copy.steps[0].api_config_id = Some("b-gh2".into());
    crate::db::workflows::update_workflow(&b, &copy).unwrap();

    let shown = needs_of(&b, &content);
    let need = shown
        .iter()
        .find(|need| need.id == "mcp-github/read")
        .unwrap();
    let changed = need.changed.as_ref().unwrap();
    assert_eq!(
        (changed.label.as_str(), changed.now.as_str()),
        ("only", "other")
    );
    assert!(!need.kept && need.preselected.is_none());
    let silent = ConnectionRemap::new(&b, &shown, &[]).unwrap();
    assert_eq!(silent.undecided(&shown).unwrap().id, "mcp-github/read");

    // Its own export says the other account, for that step alone.
    let back = exported(&b);
    let steps = &back["workflow"]["steps"];
    assert_eq!(steps[0]["api_config_id"], "mcp-github/other (2)");
    assert_eq!(steps[1]["mcp_config_ids"][0], "mcp-github/read");
}

/// Two shadows on one connection here trade places: each keeps the name of its file.
#[test]
fn shadows_keep_their_own_name_when_they_move() {
    let b = kronn("b", "only");
    let mut file = json!({"workflow": everywhere("a")});
    let agent = |name: &str| json!({"agent": "Custom", "connection_id": name});
    file["workflow"]["steps"][1]["shadows"] = json!([
        {"id": "one", "agent": agent("model/First")},
        {"id": "two", "agent": agent("model/Second")}]);
    import_into_b(&b, &file.to_string(), |name| match name {
        "model/First" | "model/Second" => "b-model",
        _ => "b-gh",
    });
    let mut copy = crate::db::workflows::get_workflow(&b, COPY)
        .unwrap()
        .unwrap();
    copy.steps[1].shadows.reverse();
    crate::db::workflows::update_workflow(&b, &copy).unwrap();
    let shadows = &exported(&b)["workflow"]["steps"][1]["shadows"];
    assert_eq!(shadows[0]["id"], "two");
    assert_eq!(shadows[0]["agent"]["connection_id"], "model/Second");
    assert_eq!(shadows[1]["agent"]["connection_id"], "model/First");
}

/// A name left to bind is taken by the connection chosen for it later, and only by one of
/// that plugin: the file it goes back to does not change.
#[test]
fn a_name_still_to_bind_goes_to_the_connection_chosen_later() {
    let conn = kronn("here", "Principal");
    let mut api: QuickApi = serde_json::from_value(json!({
        "id": SOURCE, "name": "Issues", "icon": "x", "description": "", "variables": [],
        "api_plugin_slug": "mcp-github", "api_config_id": "mcp-github/main",
        "api_endpoint_path": "/issues", "api_method": "GET", "project_id": null,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    let content = json!({"quick_api": api}).to_string();
    api.id = COPY.into();
    import_quick_api(&conn, &mut api, &content).unwrap();
    assert_eq!(
        api.api_config_id, "mcp-github/main",
        "« Principal » is another name"
    );
    let names = Names::new(&conn);
    assert!(names.portable("quick_api", &api).unwrap().is_none());
    api.api_config_id = "here-jira".into();
    let other = names.portable("quick_api", &api).unwrap().unwrap();
    assert_eq!(other.api_config_id, "mcp-atlassian/Atlassian");
    api.api_config_id = "here-gh".into();
    let chosen = names.portable("quick_api", &api).unwrap().unwrap();
    assert_eq!(chosen.api_config_id, "mcp-github/main");
    remember(&conn, "quick_api", &api).unwrap();
    assert_eq!(
        recorded(&conn, "quick_api", COPY).unwrap()[0].connection,
        "here-gh"
    );
}

/// A names its connection « main », B calls the same one « Principal »: what B exports is what
/// it received, and receiving it again asks nothing.
#[test]
fn a_connection_keeps_its_name_from_kronn_to_kronn_and_the_one_chosen() {
    let a = kronn("a", "main");
    crate::db::workflows::insert_workflow(&a, &everywhere("a")).unwrap();
    let mut first = json!({"workflow": everywhere("a")});
    name(&a, &mut first).unwrap();
    // Renamed later, it keeps its name in the exports.
    a.execute("UPDATE mcp_configs SET label = 'New' WHERE id = 'a-gh'", [])
        .unwrap();
    let mut again = json!({"workflow": everywhere("a")});
    name(&a, &mut again).unwrap();
    assert_eq!(first, again);

    let b = kronn("b", "Principal");
    let content = first.to_string();
    assert!(kept(&b, &content, None).unwrap().is_empty());
    import_into_b(&b, &content, |name| match name {
        "mcp-github/main" => "b-gh",
        "mcp-github/other" => "b-gh2",
        "mcp-atlassian/Atlassian" => "b-jira",
        _ => "b-model",
    });
    // The screen shows what is kept, and can change it.
    let shown = needs_of(&b, &content);
    let gh = shown.iter().find(|need| need.id == "mcp-github/main");
    let gh = gh.unwrap();
    assert!(gh.kept);
    assert_eq!(gh.preselected.as_deref(), Some("b-gh"));
    assert_eq!(gh.candidates.len(), 2);
    assert_eq!(names_in(&exported(&b)), names_in(&first));

    // A connection deleted since is one to choose again.
    b.execute("DELETE FROM mcp_configs WHERE id = 'b-gh'", [])
        .unwrap();
    let left = kept(&b, &content, None).unwrap();
    assert!(!left.contains_key("mcp-github/main"));
    assert_eq!(left["mcp-github/other"].connection, "b-gh2");
    b.execute("DELETE FROM workflows WHERE id = ?1", [COPY])
        .unwrap();
    let left: i64 = b
        .query_row("SELECT COUNT(*) FROM export_connections", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn two_connections_of_one_name_are_told_apart() {
    let conn = kronn("x", "other");
    let mut bundle = json!({"workflow": everywhere("x")});
    name(&conn, &mut bundle).unwrap();
    let workflow = &bundle["workflow"];
    let names = [
        workflow["steps"][0]["api_config_id"].as_str().unwrap(),
        workflow["trigger"]["api_config_id"].as_str().unwrap(),
    ];
    assert_eq!(
        BTreeSet::from(names),
        BTreeSet::from(["mcp-github/other", "mcp-github/other (2)"])
    );
}

/// A Quick Prompt whose connection is not here used to be refused by the database.
#[test]
fn a_quick_object_imported_alone_takes_the_connection_of_that_name() {
    let conn = kronn("here", "main");
    let mut api: QuickApi = serde_json::from_value(json!({
        "id": "copy", "name": "Issues", "icon": "x", "description": "", "variables": [],
        "api_plugin_slug": "mcp-github", "api_config_id": "mcp-github/other",
        "api_endpoint_path": "/issues", "api_method": "GET", "project_id": null,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    let mut file = api.clone();
    file.id = "file".into();
    import_quick_api(&conn, &mut api, &json!({"quick_api": file}).to_string()).unwrap();
    assert_eq!(api.api_config_id, "here-gh2");
    let mut out = json!({"quick_api": api});
    name(&conn, &mut out).unwrap();
    assert_eq!(out["quick_api"]["api_config_id"], "mcp-github/other");

    // « test » in the file is not the « production » that is alone here.
    conn.execute("DELETE FROM mcp_configs WHERE id = 'here-gh2'", [])
        .unwrap();
    api.id = "third".into();
    api.api_config_id = "mcp-github/test".into();
    let content = json!({"quick_api": api}).to_string();
    let note = import_quick_api(&conn, &mut api, &content).unwrap();
    assert_eq!(api.api_config_id, "mcp-github/test");
    assert_eq!(note.unwrap().reason, "missing");

    let mut prompt: QuickPrompt = serde_json::from_value(json!({
        "id": "copy", "name": "Read", "icon": "x", "description": "", "variables": [],
        "prompt_template": "Read", "agent": "ClaudeCode", "connection_id": "gone",
        "project_id": null, "skill_ids": [], "tier": "default",
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    let content = json!({"quick_prompt": prompt}).to_string();
    let note = import_quick_prompt(&conn, &mut prompt, &content).unwrap();
    assert_eq!(note.unwrap().reason, "prompt_default_endpoint");
    assert_eq!(prompt.connection_id, None);
}

/// A prompt read from A, imported alone, then again once its connection was renamed here.
#[test]
fn a_quick_object_imported_alone_is_known_when_it_comes_back() {
    let conn = kronn("here", "main");
    for project in ["one", "two"] {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES (?1, ?1, ?1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [project],
        )
        .unwrap();
    }
    let mut api: QuickApi = serde_json::from_value(json!({
        "id": SOURCE, "name": "Issues", "icon": "x", "description": "", "variables": [],
        "api_plugin_slug": "mcp-github", "api_config_id": "mcp-github/main",
        "api_endpoint_path": "/issues", "api_method": "GET", "project_id": "one",
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    let content = json!({"quick_api": api}).to_string();
    api.id = COPY.into();
    import_quick_api(&conn, &mut api, &content).unwrap();
    conn.execute(
        "UPDATE mcp_configs SET label = 'New' WHERE id = 'here-gh'",
        [],
    )
    .unwrap();
    let first = crate::db::resource_identities::first_ids(&conn, &BTreeSet::from([COPY.into()]));
    assert_eq!(first.unwrap()[COPY], SOURCE);
    let kept = |project| kept(&conn, &content, Some(project)).unwrap();
    assert_eq!(kept("one")["mcp-github/main"].connection, "here-gh");
    assert!(kept("two").is_empty(), "another project chooses for itself");
}

/// An export never gives the id a removed connection had here.
#[test]
fn a_connection_that_is_gone_keeps_its_name_or_is_said_missing() {
    let conn = kronn("x", "main");
    crate::db::workflows::insert_workflow(&conn, &everywhere("x")).unwrap();
    let mut named = export("x");
    name(&conn, &mut named).unwrap();
    conn.execute("DELETE FROM mcp_configs", []).unwrap();
    let mut after = export("x");
    name(&conn, &mut after).unwrap();
    assert_eq!(after["workflow"], named["workflow"]);

    let other = kronn("y", "main");
    let mut never = export("x");
    name(&other, &mut never).unwrap();
    let text = never.to_string();
    assert!(!text.contains("x-gh") && !text.contains("x-jira"), "{text}");
    let step = &never["workflow"]["steps"][0];
    let missing = step["api_config_id"].as_str().unwrap();
    assert!(missing.starts_with("connection/missing"), "{missing}");
    assert_eq!(never["connection_plugins"][missing], "mcp-github");
}

/// A Quick API here, read from a file that calls its connection `name`.
fn api_named(name: &str) -> (QuickApi, String) {
    let mut api: QuickApi = serde_json::from_value(json!({
        "id": SOURCE, "name": "Issues", "icon": "x", "description": "", "variables": [],
        "api_plugin_slug": "mcp-github", "api_config_id": name,
        "api_endpoint_path": "/issues", "api_method": "GET", "project_id": null,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    let content = json!({"quick_api": api}).to_string();
    api.id = COPY.into();
    (api, content)
}

/// A new version that asks for another connection does not get the one of before.
#[test]
fn another_name_at_one_place_is_another_connection() {
    let conn = kronn("here", "main");
    let (mut api, content) = api_named("mcp-github/main");
    import_quick_api(&conn, &mut api, &content).unwrap();
    assert_eq!(api.api_config_id, "here-gh");
    for asked in ["mcp-github/other", "mcp-github/write"] {
        assert!(kept(&conn, &api_named(asked).1, None).unwrap().is_empty());
    }
    // One still to choose is known too.
    conn.execute("UPDATE export_connections SET connection_id = ''", [])
        .unwrap();
    assert!(kept(&conn, &api_named("mcp-github/other").1, None)
        .unwrap()
        .is_empty());
    conn.execute("DELETE FROM export_connections", []).unwrap();
    let before_names = kept(&conn, &api_named("mcp-github/other").1, None).unwrap();
    assert_eq!(before_names["mcp-github/other"].connection, "here-gh");
}

/// The plugins of a step are the ones of the last file, in its order.
#[test]
fn a_list_read_again_forgets_the_names_the_file_dropped() {
    let conn = kronn("here", "main");
    let with = |ids: &[&str]| {
        let mut workflow = everywhere("here");
        workflow.steps.truncate(1);
        workflow.trigger = crate::models::WorkflowTrigger::Manual;
        workflow.steps[0].mcp_config_ids = ids.iter().map(|id| id.to_string()).collect();
        workflow
    };
    let mut stored = with(&["here-gh"]);
    stored.id = COPY.into();
    crate::db::workflows::insert_workflow(&conn, &stored).unwrap();
    let list = || {
        let mut out = json!({"workflow": crate::db::workflows::get_workflow(&conn, COPY).unwrap()});
        name(&conn, &mut out).unwrap();
        out["workflow"]["steps"][0]["mcp_config_ids"].clone()
    };
    for names in [
        vec!["mcp-github/read", "mcp-github/write"],
        vec!["mcp-github/write", "mcp-github/read"],
        vec!["mcp-github/read"],
    ] {
        let mut file = with(&names);
        file.id = SOURCE.into();
        let content = json!({"workflow": file}).to_string();
        let needs = needs_of(&conn, &content);
        let choices: Vec<_> = names
            .iter()
            .map(|name| {
                serde_json::from_value(json!({
                    "kind": "plugin_connection", "source_id": name, "target_id": "here-gh"}))
                .unwrap()
            })
            .collect();
        let chosen =
            crate::core::connection_import::ConnectionRemap::new(&conn, &needs, &choices).unwrap();
        let copies = BTreeMap::from([(SOURCE.to_string(), COPY.to_string())]);
        keep(&conn, &content, &copies, &chosen).unwrap();
        assert_eq!(list(), json!(names));
    }
}
