//! KT-2729 — a ComfyUI workflow of the user, through the production router: who saves it,
//! who approves it, and what one launch sends, waits for and brings back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::{net::SocketAddr, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, Router};
use http_body_util::BodyExt;
use kronn::core::bridge_token::{mint, BridgeScope, BridgeTokenGuard};
use kronn::{build_router_with_auth, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const OPERATOR: &str = "workflow-operator";

/// A mesh from one picture: two samplers whose seeds keep a gap, two files.
fn graph() -> Value {
    json!({
        "1": {"class_type": "LoadImage", "inputs": {"image": "old.png"}},
        "2": {"class_type": "MeshText", "inputs": {"text": "a stone well"}},
        "3": {"class_type": "MeshSampler", "inputs":
            {"image": ["1", 0], "text": ["2", 0], "seed": 14, "steps": 8, "model": "mesh.safetensors"}},
        "4": {"class_type": "MeshSampler", "inputs":
            {"image": ["1", 0], "text": ["2", 0], "seed": 15, "steps": 8, "model": "mesh.safetensors"}},
        "8": {"class_type": "SaveGLB", "inputs": {"mesh": ["3", 0], "filename_prefix": "light"}},
        "9": {"class_type": "SaveGLB", "inputs": {"mesh": ["4", 0], "filename_prefix": "full"}},
    })
}

fn object_info() -> Value {
    json!({
        "LoadImage": {"input": {"required": {"image": [["old.png"], {"image_upload": true}]}},
            "output": ["IMAGE"], "output_node": false},
        "MeshText": {"input": {"required": {"text": ["STRING", {"multiline": true}]}},
            "output": ["COND"], "output_node": false},
        "MeshSampler": {"input": {"required": {
            "image": ["IMAGE"], "text": ["COND"], "seed": ["INT", {"control_after_generate": true}],
            "steps": ["INT", {"min": 1, "max": 50}], "model": [["mesh.safetensors"]]}},
            "output": ["MESH"], "output_node": false},
        "SaveGLB": {"input": {"required": {"mesh": ["MESH"], "filename_prefix": ["STRING"]}},
            "output": [], "output_node": true},
    })
}

struct Comfy {
    server: MockServer,
    /// While true, the second file cannot be downloaded.
    cut: Arc<AtomicBool>,
    /// While true, it answers nothing about its runs.
    busy: Arc<AtomicBool>,
    /// While true, it takes a graph but its answer is lost, and its state cannot be read.
    lost: Arc<AtomicBool>,
}

const HISTORY: &str = "run-00001";

/// 640 × 480, as far as a header goes.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\x80\0\0\x01\xe0\x08\x06\0\0\0\0\0\0\0";

impl Comfy {
    async fn start(info: Value) -> Self {
        let server = MockServer::start().await;
        let cut = Arc::new(AtomicBool::new(false));
        let answers = [("/object_info", info)];
        for (route, body) in answers {
            Mock::given(path(route))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        Mock::given(path("/upload/image"))
            .respond_with(|request: &wiremock::Request| {
                let body = String::from_utf8_lossy(&request.body).into_owned();
                let name = body.split("filename=\"").nth(1).unwrap();
                let name = name.split('"').next().unwrap();
                let kept = json!({"name": name, "subfolder": "", "type": "input"});
                ResponseTemplate::new(200).set_body_json(kept)
            })
            .mount(&server)
            .await;
        let runs = Arc::new(std::sync::Mutex::new(vec![HISTORY.to_string()]));
        let taken = runs.clone();
        let lost = Arc::new(AtomicBool::new(false));
        let (unread, unsaid, sent) = (lost.clone(), lost.clone(), runs.clone());
        Mock::given(path("/system_stats"))
            .respond_with(move |_: &wiremock::Request| {
                if unread.load(Ordering::SeqCst) && sent.lock().unwrap().len() > 1 {
                    return ResponseTemplate::new(503);
                }
                let version = json!({"system": {"comfyui_version": "0.42.1"}});
                ResponseTemplate::new(200).set_body_json(version)
            })
            .mount(&server)
            .await;
        Mock::given(path("/prompt"))
            .respond_with(move |request: &wiremock::Request| {
                let sent: Value = serde_json::from_slice(&request.body).unwrap();
                let id = sent["prompt_id"].as_str().unwrap().to_string();
                taken.lock().unwrap().push(id.clone());
                if unsaid.load(Ordering::SeqCst) {
                    let answer = json!({"error": {"message": "Bad gateway"}});
                    return ResponseTemplate::new(502).set_body_json(answer);
                }
                ResponseTemplate::new(200).set_body_json(json!({"prompt_id": id, "number": 1}))
            })
            .mount(&server)
            .await;
        let busy = Arc::new(AtomicBool::new(false));
        let stumbles = busy.clone();
        Mock::given(path_regex("^/(history/.*|queue)$"))
            .respond_with(move |request: &wiremock::Request| {
                if stumbles.load(Ordering::SeqCst) {
                    return ResponseTemplate::new(503);
                }
                let route = request.url.path().to_string();
                let Some(id) = route.strip_prefix("/history/") else {
                    let empty = json!({"queue_running": [], "queue_pending": []});
                    return ResponseTemplate::new(200).set_body_json(empty);
                };
                let mut history = json!({});
                if runs.lock().unwrap().iter().any(|run| run == id) {
                    history[id] = json!({
                        "prompt": [1, id, graph(), {}, ["8", "9"]],
                        "outputs": {
                            "8": {"3d": [{"filename": "light_01.glb", "subfolder": "mesh", "type": "output"}]},
                            "9": {"3d": [{"filename": "full_01.glb", "subfolder": "mesh", "type": "output"}]}},
                        "status": {"status_str": "success", "completed": true, "messages": [
                            ["execution_start", {"timestamp": 1000}],
                            ["execution_success", {"timestamp": 9000}]]}
                    });
                }
                ResponseTemplate::new(200).set_body_json(history)
            })
            .mount(&server)
            .await;
        let closed = cut.clone();
        Mock::given(method("GET"))
            .and(path("/view"))
            .respond_with(move |request: &wiremock::Request| {
                let query = request.url.query().unwrap_or_default().to_string();
                if query.contains("full_01") && closed.load(Ordering::SeqCst) {
                    return ResponseTemplate::new(503);
                }
                if query.contains("light_01") {
                    return ResponseTemplate::new(200).set_body_bytes(PNG);
                }
                let mut bytes = b"glTF\x02\0\0\0".to_vec();
                bytes.extend_from_slice(query.as_bytes());
                ResponseTemplate::new(200).set_body_bytes(bytes)
            })
            .mount(&server)
            .await;
        Self {
            server,
            cut,
            busy,
            lost,
        }
    }

    async fn received(&self, route: &str) -> Vec<Value> {
        let requests = self.server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.url.path() == route)
            .map(|request| serde_json::from_slice(&request.body).unwrap_or(Value::Null))
            .collect()
    }
}

struct Kronn {
    app: Router,
    state: AppState,
    comfy: Comfy,
    files: tempfile::TempDir,
}

async fn kronn_with(info: Value) -> Kronn {
    let comfy = Comfy::start(info).await;
    let files = tempfile::tempdir().unwrap();
    let picture = files.path().join("well.png");
    std::fs::write(&picture, b"\x89PNG\r\n\x1a\nwell").unwrap();
    let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
    let picture = picture.to_string_lossy().into_owned();
    db.with_conn(move |conn| {
        conn.execute_batch(
            "INSERT INTO projects(id, name, path, created_at, updated_at)
                 VALUES ('p1','p1','/x/p1','',''), ('p2','p2','/x/p2','','');
             INSERT INTO discussions(id, title, project_id, created_at, updated_at)
                 VALUES ('room-1','r1','p1','',''), ('room-2','r2','p2','','');",
        )?;
        kronn::db::discussions::insert_context_file(
            conn,
            "well",
            "room-1",
            "well.png",
            "image/png",
            12,
            "",
            Some(&picture),
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = kronn::core::config::default_config();
    config.server.auth_enabled = true;
    config.server.auth_strict_localhost = false;
    config.server.auth_token = Some(OPERATOR.into());
    config.comfyui.endpoint = Some(comfy.server.uri());
    let state = AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db,
        DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    Kronn {
        app: build_router_with_auth(state.clone(), true),
        state,
        comfy,
        files,
    }
}

async fn kronn() -> Kronn {
    kronn_with(object_info()).await
}

fn agent_of(room: &str) -> BridgeTokenGuard {
    mint(BridgeScope {
        discussion_ids: vec![room.into()],
        ..Default::default()
    })
    .unwrap()
}

impl Kronn {
    async fn ask(&self, verb: &str, route: &str, bearer: &str, body: Value) -> (u16, Value) {
        let mut request = Request::builder()
            .method(verb)
            .uri(route)
            .header("authorization", format!("Bearer {bearer}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
        let response = self.app.clone().oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn done(&self, verb: &str, route: &str, bearer: &str, body: Value) -> Value {
        let (status, answer) = self.ask(verb, route, bearer, body).await;
        assert_eq!(answer["success"], true, "{verb} {route}: {status} {answer}");
        answer["data"].clone()
    }

    async fn refused(&self, verb: &str, route: &str, bearer: &str, body: Value) -> String {
        let (_, answer) = self.ask(verb, route, bearer, body).await;
        assert_ne!(
            answer["success"], true,
            "{verb} {route} went through: {answer}"
        );
        answer["error"].as_str().unwrap_or_default().to_string()
    }

    /// Saved by an agent of `room-1`, waiting.
    async fn drafted(&self, agent: &str) -> Value {
        let mut asked = json!({"name": "Stone mesh", "description": "A 3D model from a picture",
            "graph": graph(), "outputs": [
                {"name": "light", "node": "8", "kind": "image", "default": true},
                {"name": "full", "node": "9", "kind": "file", "default": true}]});
        asked["inputs"] = json!([
            {"name": "picture", "kind": "image", "targets": [{"node": "1", "field": "image"}]},
            {"name": "text", "kind": "text", "default": "a stone well",
                "targets": [{"node": "2", "field": "text"}]},
            {"name": "seed", "kind": "seed", "targets": [
                {"node": "3", "field": "seed"}, {"node": "4", "field": "seed", "offset": 1}]}]);
        self.done("POST", "/api/media/workflows", agent, asked)
            .await
    }

    async fn approve(&self, detail: &Value) -> Value {
        let id = detail["summary"]["id"].as_str().unwrap();
        let route = format!("/api/media/workflows/{id}/approve");
        self.done(
            "POST",
            &route,
            OPERATOR,
            json!({"digest": detail["digest"]}),
        )
        .await
    }

    async fn turn(&self) {
        self.state
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE media_jobs SET scheduled_at = '2026-01-01T00:00:00+00:00'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        kronn::agents::media_runner::tick(&self.state, &reqwest::Client::new())
            .await
            .unwrap();
    }
}

fn launch(more: Value) -> Value {
    let mut body = json!({"model": "workflow:stone-mesh", "discussion_id": "room-1",
        "inputs": {"picture": "well"}});
    for (key, value) in more.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}

#[tokio::test]
async fn a_workflow_an_agent_saved_runs_only_once_a_person_approved_it_and_again_after_a_change() {
    let kronn = kronn().await;
    let (agent, other) = (agent_of("room-1"), agent_of("room-2"));
    let draft = kronn.drafted(agent.value()).await;
    assert_eq!(draft["summary"]["state"], "draft");
    assert_eq!(draft["summary"]["model"], "workflow:stone-mesh");

    // Its space knows the draft, another project does not.
    let seen = kronn
        .done("GET", "/api/media/workflows", agent.value(), json!({}))
        .await;
    assert_eq!(seen.as_array().unwrap().len(), 1);
    let seen = kronn
        .done("GET", "/api/media/workflows", other.value(), json!({}))
        .await;
    assert_eq!(seen, json!([]));
    kronn
        .refused(
            "GET",
            "/api/media/workflows/stone-mesh",
            other.value(),
            json!({}),
        )
        .await;

    let why = kronn
        .refused(
            "POST",
            "/api/media/generate",
            agent.value(),
            launch(json!({})),
        )
        .await;
    assert!(why.contains("still a draft"), "{why}");
    assert!(why.contains("Settings › Agents and models"), "{why}");
    // Elsewhere, a draft is not even said to exist.
    let mut outside = launch(json!({}));
    outside["discussion_id"] = json!("room-2");
    let why = kronn
        .refused("POST", "/api/media/generate", other.value(), outside)
        .await;
    assert!(why.contains("no approved workflow"), "{why}");
    let mut unknown = launch(json!({}));
    unknown["model"] = json!("workflow:stone-mush");
    let why = kronn
        .refused("POST", "/api/media/generate", agent.value(), unknown)
        .await;
    assert!(why.contains("no approved workflow"), "{why}");
    let route = "/api/media/workflows/stone-mesh/approve";
    kronn
        .refused(
            "POST",
            route,
            agent.value(),
            json!({"digest": draft["digest"]}),
        )
        .await;
    kronn
        .refused(
            "DELETE",
            "/api/media/workflows/stone-mesh",
            agent.value(),
            json!({}),
        )
        .await;
    assert!(kronn.comfy.received("/prompt").await.is_empty());

    // What was read is what gets approved.
    let why = kronn
        .refused("POST", route, OPERATOR, json!({"digest": "0".repeat(64)}))
        .await;
    assert!(why.contains("read it again"), "{why}");
    let approved = kronn.approve(&draft).await;
    assert_eq!(approved["summary"]["state"], "ready");
    // Approved, it serves every project.
    let seen = kronn
        .done("GET", "/api/media/workflows", other.value(), json!({}))
        .await;
    assert_eq!(seen[0]["state"], "ready");

    // A change waits beside the version that runs.
    let mut changed = graph();
    changed["3"]["inputs"]["steps"] = json!(20);
    let detail = kronn
        .done(
            "POST",
            "/api/media/workflows",
            agent.value(),
            json!({"id": "stone-mesh", "graph": changed}),
        )
        .await;
    assert_eq!(detail["summary"]["state"], "ready");
    assert_eq!(detail["summary"]["has_draft"], true);
    assert_eq!(
        detail["draft"]["name"], "Stone mesh",
        "what is left out is kept"
    );
    assert_eq!(
        detail["draft"]["definition"]["inputs"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    kronn
        .done(
            "POST",
            "/api/media/generate",
            agent.value(),
            launch(json!({})),
        )
        .await;
    kronn.turn().await;
    let sent = kronn.comfy.received("/prompt").await;
    assert_eq!(sent[0]["prompt"]["3"]["inputs"]["steps"], 8);

    // Another address is another approval: nothing leaves for it.
    let elsewhere = MockServer::start().await;
    kronn.state.config.write().await.comfyui.endpoint = Some(elsewhere.uri());
    let why = kronn
        .refused(
            "POST",
            "/api/media/generate",
            agent.value(),
            launch(json!({"seed": 9})),
        )
        .await;
    assert!(why.contains("address"), "{why}");
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn one_picture_gives_two_models_with_their_recipe_and_a_cut_download_is_taken_up() {
    let kronn = kronn().await;
    let agent = agent_of("room-1");
    let draft = kronn.drafted(agent.value()).await;
    kronn.approve(&draft).await;
    kronn.comfy.cut.store(true, Ordering::SeqCst);
    let asked = launch(json!({"seed": 40}));
    let queued = kronn
        .done("POST", "/api/media/generate", agent.value(), asked)
        .await;
    let job = format!("/api/media/jobs/{}", queued["job_id"].as_str().unwrap());
    for _ in 0..3 {
        kronn.turn().await;
    }
    kronn.comfy.busy.store(true, Ordering::SeqCst);
    kronn.turn().await;
    kronn.comfy.busy.store(false, Ordering::SeqCst);
    let half = kronn.done("GET", &job, agent.value(), json!({})).await;
    assert_ne!(half["status"], "completed", "{half}");
    kronn.comfy.cut.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        kronn.turn().await;
    }
    let made = kronn.done("GET", &job, agent.value(), json!({})).await;
    assert_eq!(made["status"], "completed", "{made}");
    assert_eq!(
        (&made["width"], &made["height"]),
        (&json!(640), &json!(480)),
        "measured on the file already here: {made}"
    );
    let names: Vec<_> = made["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["name"].clone())
        .collect();
    assert_eq!(names, ["light", "full"]);
    assert_eq!(
        made["context_file_id"],
        made["outputs"][0]["context_file_id"]
    );
    assert_eq!(
        made["recipe"]["graph"]["inputs"]["seed"], 40,
        "{}",
        made["recipe"]
    );

    let sent = kronn.comfy.received("/prompt").await;
    assert_eq!(sent.len(), 1, "computed once");
    let nodes = &sent[0]["prompt"];
    assert_eq!(nodes["3"]["inputs"]["seed"], 40);
    assert_eq!(nodes["4"]["inputs"]["seed"], 41);
    assert_eq!(nodes["2"]["inputs"]["text"], "a stone well");
    let picture = nodes["1"]["inputs"]["image"].as_str().unwrap();
    assert!(picture.starts_with("kronn-"), "{picture}");

    let kept: Vec<(String, i64)> = kronn
        .state
        .db
        .with_read_conn(|conn| {
            let mut rows = conn.prepare(
                "SELECT filename, original_size FROM context_files WHERE id <> 'well' ORDER BY filename",
            )?;
            let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
        .unwrap();
    assert_eq!(kept.len(), 2, "one file each: {kept:?}");
    assert!(
        kept.iter().all(|(name, _)| name.ends_with(".glb")),
        "{kept:?}"
    );

    // Tried and good: this version, not the one approved after it.
    let listed = |route: &'static str| kronn.done("GET", route, OPERATOR, json!({}));
    let seen = listed("/api/media/workflows").await;
    assert!(seen[0]["last_success"]["at"].is_string(), "{seen}");
    let state = |seen: &Value| {
        let rows = seen["models"].as_array().unwrap();
        let row = rows
            .iter()
            .find(|row| row["model"] == "workflow:stone-mesh");
        row.unwrap()["state"].clone()
    };
    assert_eq!(state(&listed("/api/models").await), "answered");
    let mut changed = graph();
    changed["3"]["inputs"]["steps"] = json!(20);
    let changed = json!({"id": "stone-mesh", "graph": changed});
    let detail = kronn
        .done("POST", "/api/media/workflows", agent.value(), changed)
        .await;
    assert!(detail["summary"]["last_success"].is_object(), "{detail}");
    kronn.approve(&detail).await;
    let seen = listed("/api/media/workflows").await;
    assert!(seen[0]["last_success"].is_null(), "{seen}");
    assert_eq!(state(&listed("/api/models").await), "untried");
    drop(kronn.files);
}

#[tokio::test]
async fn only_the_outputs_asked_are_computed() {
    let kronn = kronn().await;
    let agent = agent_of("room-1");
    let draft = kronn.drafted(agent.value()).await;
    kronn.approve(&draft).await;
    let asked = launch(json!({"outputs": ["light"], "seed": 1}));
    kronn
        .done("POST", "/api/media/generate", agent.value(), asked)
        .await;
    kronn.turn().await;
    let sent = kronn.comfy.received("/prompt").await;
    assert!(sent[0]["prompt"].get("8").is_some());
    assert!(sent[0]["prompt"].get("9").is_none());
    assert!(
        sent[0]["prompt"].get("4").is_none(),
        "nor what only it needed"
    );
}

#[tokio::test]
async fn a_run_taken_while_kronn_stopped_is_found_and_not_computed_twice() {
    let kronn = kronn().await;
    let agent = agent_of("room-1");
    let draft = kronn.drafted(agent.value()).await;
    kronn.approve(&draft).await;
    let queued = kronn
        .done(
            "POST",
            "/api/media/generate",
            agent.value(),
            launch(json!({})),
        )
        .await;
    kronn.turn().await;
    kronn
        .state
        .db
        .with_conn(|conn| {
            let changed = conn.execute(
                "UPDATE media_jobs SET provider_job_id = NULL WHERE submit_attempted_at IS NOT NULL",
                [],
            )?;
            assert_eq!(changed, 1);
            Ok(())
        })
        .await
        .unwrap();
    for _ in 0..3 {
        kronn.turn().await;
    }
    let job = format!("/api/media/jobs/{}", queued["job_id"].as_str().unwrap());
    let made = kronn.done("GET", &job, agent.value(), json!({})).await;
    assert_eq!(made["status"], "completed", "{made}");
    assert_eq!(kronn.comfy.received("/prompt").await.len(), 1);
}

#[tokio::test]
async fn what_the_server_lacks_and_what_the_launch_gets_wrong_are_named_before_anything_runs() {
    let mut info = object_info();
    info["MeshSampler"]["input"]["required"]["model"] = json!([["other.safetensors"]]);
    let kronn = kronn_with(info).await;
    let agent = agent_of("room-1");
    let draft = kronn.drafted(agent.value()).await;
    kronn.approve(&draft).await;
    let why = kronn
        .refused(
            "POST",
            "/api/media/generate",
            agent.value(),
            launch(json!({})),
        )
        .await;
    assert!(
        why.contains("mesh.safetensors") && why.contains("MeshSampler"),
        "{why}"
    );
    for (wrong, expected) in [
        (json!({"inputs": {}}), "picture"),
        (
            json!({"inputs": {"picture": "well", "colour": 1}}),
            "colour",
        ),
        (json!({"outputs": ["huge"]}), "light, full"),
        (json!({"aspect_ratio": "1:1"}), "aspect_ratio"),
        (json!({"prompts": ["a", "b"]}), "prompts"),
        (json!({"inputs": {"picture": "of-another-room"}}), "picture"),
    ] {
        let why = kronn
            .refused(
                "POST",
                "/api/media/generate",
                agent.value(),
                launch(wrong.clone()),
            )
            .await;
        assert!(why.contains(expected), "{wrong}: {why}");
    }
    assert!(kronn.comfy.received("/prompt").await.is_empty());
    assert!(kronn.comfy.received("/upload/image").await.is_empty());
}

#[tokio::test]
async fn an_agent_reads_a_graph_or_a_past_run_but_never_an_address_nobody_accepted() {
    let kronn = kronn().await;
    let agent = agent_of("room-1");
    let route = "/api/media/workflows/inspect";
    let read = kronn
        .done("POST", route, agent.value(), json!({"graph": graph()}))
        .await;
    let kinds: Vec<_> = read["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].clone())
        .collect();
    assert_eq!(kinds, ["image", "text", "seed"], "{read}");
    assert_eq!(read["outputs"].as_array().unwrap().len(), 2);
    assert_eq!(read["missing"], json!([]));

    let elsewhere = MockServer::start().await;
    let mut asked = json!({"graph": graph(), "endpoint": elsewhere.uri()});
    let why = kronn
        .refused("POST", route, agent.value(), asked.clone())
        .await;
    assert!(why.contains("nobody approved"), "{why}");
    asked["name"] = json!("Elsewhere");
    let why = kronn
        .refused("POST", "/api/media/workflows", agent.value(), asked)
        .await;
    assert!(why.contains("the `graph` itself"), "{why}");
    let asked = json!({"name": "Modèle 3D", "graph": graph(), "endpoint": elsewhere.uri(),
        "inputs": [], "outputs": [{"name": "light", "node": "8", "kind": "image", "default": true}]});
    let saved = kronn
        .done("POST", "/api/media/workflows", agent.value(), asked)
        .await;
    assert_eq!(saved["summary"]["id"], "modele-3d");
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
    // The user's own history is theirs.
    let (status, _) = kronn
        .ask(
            "GET",
            "/api/media/workflows/history",
            agent.value(),
            json!({}),
        )
        .await;
    assert_eq!(status, 403);

    // From a past run, one call is enough: the graph, its inputs and its outputs.
    let saved = kronn
        .done(
            "POST",
            "/api/media/workflows",
            agent.value(),
            json!({"name": "From a run", "prompt_id": "run-00001"}),
        )
        .await;
    assert_eq!(saved["draft"]["definition"]["graph"], graph());
    assert_eq!(saved["summary"]["inputs"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn a_run_taken_behind_a_failing_proxy_is_found_and_not_computed_twice() {
    let kronn = kronn().await;
    let agent = agent_of("room-1");
    let draft = kronn.drafted(agent.value()).await;
    kronn.approve(&draft).await;
    let queued = kronn
        .done(
            "POST",
            "/api/media/generate",
            agent.value(),
            launch(json!({})),
        )
        .await;
    kronn.comfy.lost.store(true, Ordering::SeqCst);
    for _ in 0..4 {
        kronn.turn().await;
    }
    let job = format!("/api/media/jobs/{}", queued["job_id"].as_str().unwrap());
    let made = kronn.done("GET", &job, agent.value(), json!({})).await;
    assert_eq!(made["status"], "completed", "{made}");
    assert_eq!(kronn.comfy.received("/prompt").await.len(), 1);
}
