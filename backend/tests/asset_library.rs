//! KT-2074 — the library through the production router: who reads what, how a file is
//! served, and what the limits refuse.

use std::{net::SocketAddr, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, response::Response, Router};
use http_body_util::BodyExt;
use kronn::core::bridge_token::{mint, BridgeScope, BridgeTokenGuard, AGENT_MARKER_HEADER};
use kronn::{build_router_with_auth, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;

const OPERATOR: &str = "library-operator";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

struct Kronn {
    app: Router,
    state: AppState,
}

/// Two projects, a room in each, and one outside any project.
/// The limits are saved in the config: never in the one of whoever runs the tests.
fn own_config() {
    static HOME: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let home = tempfile::tempdir().unwrap();
        kronn::core::child_env::set_var("KRONN_DATA_DIR", home.path());
        home
    });
}

async fn kronn() -> Kronn {
    own_config();
    let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
    db.with_conn(|conn| {
        conn.execute_batch(
            "INSERT INTO projects(id, name, path, created_at, updated_at)
                 VALUES ('p1','p1','/x/p1','',''), ('p2','p2','/x/p2','','');
             INSERT INTO discussions(id, title, project_id, created_at, updated_at)
                 VALUES ('room-1','r1','p1','',''), ('room-1b','r1b','p1','',''),
                        ('room-2','r2','p2','',''), ('room-g','rg',NULL,'','');",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = kronn::core::config::default_config();
    config.server.auth_enabled = true;
    config.server.auth_strict_localhost = false;
    config.server.auth_token = Some(OPERATOR.into());
    let state = AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db,
        DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    Kronn {
        app: build_router_with_auth(state.clone(), true),
        state,
    }
}

fn agent_of(room: &str) -> BridgeTokenGuard {
    mint(BridgeScope {
        discussion_ids: vec![room.into()],
        ..Default::default()
    })
    .unwrap()
}

fn multipart(project: Option<&str>, name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    let mut body = Vec::new();
    if let Some(project) = project {
        body.extend_from_slice(
            format!(
                "--XX\r\nContent-Disposition: form-data; name=\"project_id\"\r\n\r\n{project}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(b"\r\n--XX--\r\n");
    ("multipart/form-data; boundary=XX".into(), body)
}

impl Kronn {
    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Response {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut request = request.body(Body::from(body)).unwrap();
        request
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
        self.app.clone().oneshot(request).await.unwrap()
    }

    async fn json(&self, method: &str, path: &str, bearer: &str, body: Option<Value>) -> Value {
        let auth = format!("Bearer {bearer}");
        let headers = [
            ("authorization", auth.as_str()),
            ("content-type", "application/json"),
        ];
        let body = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        let response = self.send(method, path, &headers, body).await;
        read(response).await.1
    }

    async fn upload(&self, bearer: &str, project: Option<&str>, name: &str, bytes: &[u8]) -> Value {
        let (kind, body) = multipart(project, name, bytes);
        let auth = format!("Bearer {bearer}");
        let headers = [
            ("authorization", auth.as_str()),
            ("content-type", kind.as_str()),
        ];
        read(self.send("POST", "/api/assets", &headers, body).await)
            .await
            .1
    }

    async fn names(&self, bearer: &str, query: &str) -> Vec<String> {
        let page = self
            .json("GET", &format!("/api/assets{query}"), bearer, None)
            .await;
        let mut names: Vec<String> = page["data"]["assets"]
            .as_array()
            .unwrap_or_else(|| panic!("no list: {page}"))
            .iter()
            .map(|asset| asset["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        names
    }
}

async fn read(response: Response) -> (u16, Value) {
    let status = response.status().as_u16();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes).into_owned()));
    (status, value)
}

fn id(added: &Value) -> String {
    added["data"]["asset"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("not added: {added}"))
        .to_string()
}

#[tokio::test]
async fn an_agent_reads_its_project_and_general_and_writes_only_its_own_space() {
    let kronn = kronn().await;
    for (project, name) in [(Some("p1"), "one"), (Some("p2"), "two"), (None, "general")] {
        let bytes = format!("reads-{name}");
        id(&kronn
            .upload(OPERATOR, project, name, bytes.as_bytes())
            .await);
    }
    let agent = agent_of("room-1");
    let token = agent.value();
    assert_eq!(kronn.names(token, "").await, ["general", "one"]);
    assert_eq!(kronn.names(token, "?space=general").await, ["general"]);
    assert_eq!(kronn.names(OPERATOR, "").await, ["general", "one", "two"]);

    // One a person started from their terminal may name any space, and searches its own.
    for (room, query, expected) in [
        ("room-1", "", vec!["general", "one"]),
        ("room-g", "", vec!["general"]),
        ("room-1", "?space=p2", vec!["two"]),
    ] {
        let auth = format!("Bearer {OPERATOR}");
        let headers = [
            ("authorization", auth.as_str()),
            ("x-kronn-agent", "1"),
            ("x-kronn-discussion", room),
        ];
        let path = format!("/api/assets{query}");
        let page = read(kronn.send("GET", &path, &headers, vec![]).await)
            .await
            .1;
        let mut names: Vec<_> = page["data"]["assets"]
            .as_array()
            .unwrap_or_else(|| panic!("no list: {page}"))
            .iter()
            .map(|asset| asset["name"].as_str().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, expected, "{room} {query}");
    }

    // Another project's file answers like one that does not exist.
    let theirs = kronn
        .json("GET", "/api/assets?space=p2", OPERATOR, None)
        .await;
    let theirs = theirs["data"]["assets"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    for (method, path, body) in [
        ("GET", format!("/api/assets/{theirs}"), None),
        (
            "PATCH",
            format!("/api/assets/{theirs}"),
            Some(json!({"name": "x"})),
        ),
        ("GET", "/api/assets?space=p2".into(), None),
    ] {
        let answer = kronn.json(method, &path, token, body).await;
        assert_eq!(answer["success"], false, "{method} {path}: {answer}");
        assert!(!answer.to_string().contains("two"), "{answer}");
    }

    // Its files go to its project, whatever it names.
    let mine = kronn.upload(token, None, "mine", b"writes-mine").await;
    assert_eq!(mine["data"]["asset"]["project_id"], "p1", "{mine}");
    assert_eq!(mine["data"]["asset"]["sources"][0]["kind"], "agent");
    let elsewhere = kronn
        .upload(token, Some("p2"), "x", b"writes-elsewhere")
        .await;
    assert_eq!(elsewhere["success"], false, "{elsewhere}");
    let loose = agent_of("room-g");
    let kept = kronn
        .upload(loose.value(), None, "g", b"writes-general")
        .await;
    assert_eq!(kept["data"]["asset"]["project_id"], Value::Null, "{kept}");

    // It adds, and renames, removes, copies or resizes nothing.
    let own = id(&mine);
    for (method, path, body) in [
        (
            "PATCH",
            format!("/api/assets/{own}"),
            Some(json!({"name": "x"})),
        ),
        ("DELETE", format!("/api/assets/{own}"), None),
        (
            "POST",
            format!("/api/assets/{own}/copy"),
            Some(json!({"project_id": null})),
        ),
        (
            "PUT",
            "/api/assets/limits".into(),
            Some(json!({"file_mb": 1, "scope_mb": 1, "min_free_mb": 0})),
        ),
        (
            "POST",
            "/api/assets/delete".into(),
            Some(json!({"ids": [own]})),
        ),
        (
            "POST",
            "/api/assets/selection".into(),
            Some(json!({"ids": [own]})),
        ),
        ("GET", "/api/assets/tags".into(), None),
        ("GET", "/api/assets?used=none".into(), None),
    ] {
        let answer = kronn.json(method, &path, token, body).await;
        assert_ne!(answer["success"], true, "{method} {path}: {answer}");
    }
    assert!(kronn.names(token, "").await.contains(&"mine".to_string()));
}

#[tokio::test]
async fn an_agent_without_a_token_does_not_set_the_limits_nor_delete() {
    let kronn = kronn().await;
    let kept = id(&kronn.upload(OPERATOR, None, "kept", b"marker-kept").await);
    let auth = format!("Bearer {OPERATOR}");
    let headers = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
        (AGENT_MARKER_HEADER, "1"),
    ];
    let limits = json!({"file_mb": 1, "scope_mb": 1, "min_free_mb": 0}).to_string();
    let several = json!({"ids": [kept]}).to_string();
    for (method, path, body) in [
        ("PUT", "/api/assets/limits".to_string(), limits.into_bytes()),
        ("DELETE", format!("/api/assets/{kept}"), Vec::new()),
        (
            "POST",
            "/api/assets/delete".into(),
            several.clone().into_bytes(),
        ),
        ("POST", "/api/assets/selection".into(), several.into_bytes()),
        ("GET", "/api/assets/tags".into(), Vec::new()),
        ("GET", "/api/assets?used=none".into(), Vec::new()),
    ] {
        let (_, answer) = read(kronn.send(method, &path, &headers, body).await).await;
        assert_eq!(
            answer["error_code"], "asset_person_only",
            "{method}: {answer}"
        );
    }
    assert!(kronn.state.config.read().await.asset_limits.is_none());
}

#[tokio::test]
async fn a_general_file_does_not_tell_an_agent_which_room_made_it() {
    let kronn = kronn().await;
    let disk = tempfile::tempdir().unwrap();
    for (file, room, project) in [("f-g", "room-g", "general"), ("f-1", "room-1b", "p1")] {
        let path = disk.path().join(file);
        std::fs::write(&path, format!("made in {file}")).unwrap();
        let (file, room) = (file.to_string(), room.to_string());
        let path = path.to_string_lossy().into_owned();
        kronn
            .state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO context_files(id, discussion_id, filename, mime_type,
                         original_size, disk_path) VALUES (?1, ?2, ?1, 'image/png', 3, ?3)",
                    [&file, &room, &path],
                )?;
                conn.execute(
                    "INSERT INTO media_jobs(id, modality, status, connection_id, model, prompt,
                         discussion_id, context_file_id, scheduled_at, deadline_at, created_at,
                         updated_at)
                     VALUES ('job-' || ?1, 'image', 'completed', 'c', 'm', 'a hidden castle',
                         ?2, ?1, '', '', '', '')",
                    [&file, &room],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let file = if room_of(project).is_some() {
            "f-1"
        } else {
            "f-g"
        };
        let added = kronn
            .json(
                "POST",
                "/api/assets/from-file",
                OPERATOR,
                Some(json!({"context_file_id": file})),
            )
            .await;
        let source = &added["data"]["asset"]["sources"][0];
        assert_eq!(source["kind"], "media_job", "{added}");
        assert_eq!(source["prompt"], "a hidden castle");
        // The space of its discussion when none is named.
        assert_eq!(
            added["data"]["asset"]["project_id"].as_str(),
            room_of(project)
        );
    }
    let agent = agent_of("room-1");
    let page = kronn.json("GET", "/api/assets", agent.value(), None).await;
    let assets = page["data"]["assets"].as_array().expect("list");
    assert_eq!(assets.len(), 2, "{page}");
    for asset in assets {
        let source = &asset["sources"][0];
        let own = asset["project_id"] == "p1";
        assert_eq!(source["prompt"].is_string(), own, "{asset}");
        assert_eq!(source["discussion_id"].is_string(), own, "{asset}");
    }
    assert_eq!(kronn.names(agent.value(), "?q=castle").await, ["f-1"]);
    // From a terminal joined to another project's room, a file stays with its own room.
    let auth = format!("Bearer {OPERATOR}");
    let headers = [
        ("authorization", auth.as_str()),
        ("content-type", "application/json"),
        ("x-kronn-agent", "1"),
        ("x-kronn-discussion", "room-2"),
    ];
    let body = json!({"context_file_id": "f-1"}).to_string().into_bytes();
    let route = "/api/assets/from-file";
    let kept = read(kronn.send("POST", route, &headers, body).await)
        .await
        .1;
    assert_eq!(kept["data"]["asset"]["project_id"], "p1", "{kept}");
    assert_eq!(kept["data"]["already_there"], true, "{kept}");
    // A chosen name replaces the one of the file, and stays.
    for (asked, kept) in [
        ("Hidden castle", "Hidden castle"),
        ("Else", "Hidden castle"),
    ] {
        let body = json!({"context_file_id": "f-1", "name": asked});
        let route = "/api/assets/from-file";
        let named = kronn.json("POST", route, agent.value(), Some(body)).await;
        assert_eq!(named["data"]["already_there"], true, "{named}");
        assert_eq!(named["data"]["asset"]["name"], kept, "{named}");
    }
    // The same content as another file, whose name is by chance the chosen one.
    let twin = disk.path().join("twin").to_string_lossy().into_owned();
    std::fs::write(&twin, "made in f-1").unwrap();
    kronn
        .state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO context_files(id, discussion_id, filename, mime_type,
                     original_size, disk_path)
                 VALUES ('twin', 'room-1', 'Hidden castle', 'image/png', 3, ?1)",
                [&twin],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let body = json!({"context_file_id": "twin", "name": "Else"});
    let route = "/api/assets/from-file";
    let same = kronn.json("POST", route, agent.value(), Some(body)).await;
    assert_eq!(same["data"]["already_there"], true, "{same}");
    assert_eq!(same["data"]["asset"]["name"], "Hidden castle", "{same}");

    // The room is deleted: the library keeps its file, for the agents of the project too.
    kronn
        .state
        .db
        .with_conn(|conn| {
            conn.execute("DELETE FROM discussions WHERE id = 'room-1b'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(
        kronn.names(agent.value(), "?q=castle").await,
        ["Hidden castle"]
    );

    // An agent does not take a file out of a room it cannot read.
    let stranger = agent_of("room-2");
    let taken = kronn
        .json(
            "POST",
            "/api/assets/from-file",
            stranger.value(),
            Some(json!({"context_file_id": "f-g"})),
        )
        .await;
    assert_ne!(taken["success"], true, "{taken}");
}

fn room_of(space: &str) -> Option<&str> {
    (space != "general").then_some(space)
}

#[tokio::test]
async fn what_could_run_in_a_browser_is_downloaded_and_a_range_is_served() {
    let kronn = kronn().await;
    let auth = format!("Bearer {OPERATOR}");
    let content = |id: String, extra: Vec<(&'static str, String)>| {
        let kronn = &kronn;
        let auth = auth.clone();
        async move {
            let mut headers = vec![("authorization", auth.as_str())];
            headers.extend(extra.iter().map(|(name, value)| (*name, value.as_str())));
            kronn
                .send(
                    "GET",
                    &format!("/api/assets/{id}/content"),
                    &headers,
                    Vec::new(),
                )
                .await
        }
    };
    for (name, bytes, kind, place) in [
        (
            "a.svg",
            &b"<svg onload='x'/>"[..],
            "image/svg+xml",
            "attachment",
        ),
        ("a.html", b"<script>1</script>", "text/html", "attachment"),
        (
            "fake.png",
            b"<script>2</script>",
            "application/octet-stream",
            "attachment",
        ),
        ("real.html", PNG, "image/png", "inline"),
    ] {
        let kept = id(&kronn.upload(OPERATOR, None, name, bytes).await);
        let response = content(kept, vec![]).await;
        let header = |name: &str| response.headers()[name].to_str().unwrap().to_string();
        assert_eq!(header("content-type"), kind, "{name}");
        assert!(header("content-disposition").starts_with(place), "{name}");
        assert_eq!(header("x-content-type-options"), "nosniff");
        assert!(header("content-security-policy").contains("sandbox"));
        assert!(header("cache-control").starts_with("private"));
        let served = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&served[..], bytes, "{name}");
    }

    let kept = id(&kronn.upload(OPERATOR, None, "ten", b"0123456789").await);
    for (asked, status, answer, range) in [
        ("bytes=2-4", 206, "234", "bytes 2-4/10"),
        ("bytes=7-", 206, "789", "bytes 7-9/10"),
        ("bytes=-2", 206, "89", "bytes 8-9/10"),
        ("bytes=5-99", 206, "56789", "bytes 5-9/10"),
        ("bytes=10-", 416, "", "bytes */10"),
        ("bytes=-0", 416, "", "bytes */10"),
        ("bytes=4-2", 200, "0123456789", ""),
        ("bytes=0-1,3-4", 200, "0123456789", ""),
        ("pages=1", 200, "0123456789", ""),
    ] {
        let response = content(kept.clone(), vec![("range", asked.to_string())]).await;
        assert_eq!(response.status().as_u16(), status, "{asked}");
        let given = response
            .headers()
            .get("content-range")
            .map_or("", |value| value.to_str().unwrap())
            .to_string();
        assert_eq!(given, range, "{asked}");
        let served = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&served[..], answer.as_bytes(), "{asked}");
    }
    let etag = content(kept.clone(), vec![]).await.headers()["etag"]
        .to_str()
        .unwrap()
        .to_string();
    let known = content(kept, vec![("if-none-match", etag)]).await;
    assert_eq!(known.status().as_u16(), 304);
}

#[tokio::test]
async fn the_limits_are_a_person_s_and_apply_at_once() {
    let kronn = kronn().await;
    let big = vec![7u8; 1_200_000];
    id(&kronn.upload(OPERATOR, Some("p1"), "before", &big).await);
    let set = |limits: Value| kronn.json("PUT", "/api/assets/limits", OPERATOR, Some(limits));
    let wrong = set(json!({"file_mb": 5, "scope_mb": 1, "min_free_mb": 0})).await;
    assert_eq!(wrong["error_code"], "asset_invalid", "{wrong}");
    let small = set(json!({"file_mb": 1, "scope_mb": 1, "min_free_mb": 0})).await;
    assert_eq!(small["success"], true, "{small}");
    let refused = kronn
        .upload(OPERATOR, Some("p2"), "after", &[8u8; 1_200_000])
        .await;
    assert_eq!(refused["error_code"], "asset_too_large", "{refused}");
    assert_eq!(refused["error_params"]["limit"], "1");
    // Already over its new limit: it keeps what it has, and takes nothing more.
    let full = kronn
        .upload(OPERATOR, Some("p1"), "after", b"limits-one-more")
        .await;
    assert_eq!(full["error_code"], "asset_space_full", "{full}");
    assert_eq!(kronn.names(OPERATOR, "?space=p1").await, ["before"]);
    let used = kronn
        .json("GET", "/api/assets/usage?project_id=p1", OPERATOR, None)
        .await;
    assert_eq!(used["data"]["bytes"], 1_200_000, "{used}");
    assert_eq!(used["data"]["limits"]["scope_mb"], 1);
}

#[tokio::test]
async fn a_full_export_holds_the_library_and_an_import_never_empties_it() {
    let kronn = kronn().await;
    let png = [PNG, b"exported"].concat();
    let in_project = kronn.upload(OPERATOR, Some("p1"), "wall.png", &png).await;
    let general = kronn.upload(OPERATOR, None, "wall.png", &png).await;
    let auth = format!("Bearer {OPERATOR}");
    let headers = [("authorization", auth.as_str())];
    let export = kronn
        .send("GET", "/api/config/export", &headers, vec![])
        .await;
    assert_eq!(export.status(), 200);
    let announced: usize = export.headers()["content-length"]
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let archive = export.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(announced, archive.len());
    assert!(archive.windows(png.len()).any(|bytes| bytes == png));

    let restore = async |archive: &[u8]| {
        let (kind, body) = multipart(None, "kronn-export.zip", archive);
        let headers = [
            ("authorization", auth.as_str()),
            ("content-type", kind.as_str()),
        ];
        let answer = kronn
            .send("POST", "/api/config/import", &headers, body)
            .await;
        read(answer).await.1
    };
    // Added after the backup, deleted after it, and still the same rows.
    let later = kronn
        .upload(OPERATOR, Some("p1"), "later.png", &[PNG, b"later"].concat())
        .await;
    let path = format!("/api/assets/{}", id(&general));
    kronn.json("DELETE", &path, OPERATOR, None).await;
    let restored = restore(&archive).await;
    assert_eq!(restored["success"], true, "{restored}");
    for (added, project) in [
        (&in_project, json!("p1")),
        (&later, json!("p1")),
        (&general, Value::Null),
    ] {
        let path = format!("/api/assets/{}", id(added));
        let found = kronn.json("GET", &path, OPERATOR, None).await;
        assert_eq!(found["data"]["project_id"], project, "{found}");
        assert_eq!(found["data"]["name"], added["data"]["asset"]["name"]);
    }

    // The picture is damaged in the archive: nothing changes, projects included.
    let mut damaged = archive.to_vec();
    let at = damaged
        .windows(png.len())
        .position(|bytes| bytes == png)
        .unwrap();
    damaged[at + PNG.len()] ^= 1;
    let path = "/api/projects/p1";
    let before = kronn.json("GET", path, OPERATOR, None).await;
    let refused = restore(&damaged).await;
    assert_eq!(refused["error_code"], "setup_archive", "{refused}");
    assert_eq!(kronn.json("GET", path, OPERATOR, None).await, before);
}

#[tokio::test]
async fn a_file_leaves_for_a_project_only_through_a_launch_that_writes_there() {
    let kronn = kronn().await;
    let mut picture = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(64, 32, image::Rgb([90, 120, 30]))
        .write_to(&mut picture, image::ImageFormat::Png)
        .unwrap();
    let picture = picture.into_inner();
    let wall = id(&kronn
        .upload(OPERATOR, Some("p1"), "wall.png", &picture)
        .await);
    let page = b"<script>export</script>";
    let page = id(&kronn.upload(OPERATOR, Some("p1"), "a.html", page).await);
    let theirs = id(&kronn
        .upload(OPERATOR, Some("p2"), "two.png", &picture)
        .await);
    let writer = |room: &str| {
        mint(BridgeScope {
            discussion_ids: vec![room.into()],
            writes_files: true,
            ..Default::default()
        })
        .unwrap()
    };
    let export = async |bearer: &str, asset: &str, asked: Value| {
        let auth = format!("Bearer {bearer}");
        let headers = [
            ("authorization", auth.as_str()),
            ("content-type", "application/json"),
        ];
        let path = format!("/api/assets/{asset}/export");
        kronn
            .send("POST", &path, &headers, asked.to_string().into_bytes())
            .await
    };
    let agent = writer("room-1");
    let whole = export(agent.value(), &wall, json!({})).await;
    assert_eq!(whole.status(), 200);
    assert_eq!(whole.headers()["content-type"], "image/png");
    let bytes = whole.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..], &picture[..]);

    let asked = json!({"format": "webp", "width": 16});
    let small = export(agent.value(), &wall, asked).await;
    assert_eq!(small.headers()["content-type"], "image/webp");
    assert_eq!(small.headers()["x-kronn-width"], "16");
    assert_eq!(small.headers()["x-kronn-height"], "8");
    assert_eq!(small.headers()["x-kronn-quality"], "85");
    let announced = small.headers()["content-length"].clone();
    let bytes = small.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(announced.to_str().unwrap(), bytes.len().to_string());
    assert_eq!(&bytes[8..12], b"WEBP");

    let reader = agent_of("room-1");
    let (status, answer) = read(export(reader.value(), &wall, json!({})).await).await;
    assert_eq!(
        (status, &answer["error_code"]),
        (403, &json!("asset_read_only"))
    );
    for (asset, asked) in [
        (&page, json!({})),
        (&wall, json!({"format": "exe"})),
        (&wall, json!({"width": 0})),
        (&wall, json!({"quality": 101})),
        (&theirs, json!({})),
    ] {
        let (status, answer) = read(export(agent.value(), asset, asked.clone()).await).await;
        assert!(status >= 400, "{asked}: {answer}");
        assert_eq!(answer["success"], false, "{asked}: {answer}");
    }
    let gone = asset_path(&kronn, &wall).await;
    std::fs::remove_file(gone).unwrap();
    let (status, _) = read(export(agent.value(), &wall, json!({})).await).await;
    assert_eq!(status, 500);
}

async fn asset_path(kronn: &Kronn, asset: &str) -> std::path::PathBuf {
    let path = format!("/api/assets/{asset}");
    let found = kronn.json("GET", &path, OPERATOR, None).await;
    let hash = found["data"]["sha256"].as_str().unwrap();
    let root = kronn::core::asset_store::root().unwrap();
    kronn::core::asset_store::path_of(&root, hash).unwrap()
}

/// The last space that held a content lets it go while another one takes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_content_deleted_here_while_it_arrives_there_is_never_lost() {
    let kronn = kronn().await;
    for round in 0..20 {
        let bytes = [PNG, format!("round {round}").as_bytes()].concat();
        let first = id(&kronn.upload(OPERATOR, Some("p1"), "a.png", &bytes).await);
        let path = format!("/api/assets/{first}");
        let (gone, second) = tokio::join!(
            kronn.json("DELETE", &path, OPERATOR, None),
            kronn.upload(OPERATOR, Some("p2"), "b.png", &bytes)
        );
        assert_eq!(gone["success"], true, "{gone}");
        let kept = asset_path(&kronn, &id(&second)).await;
        assert_eq!(std::fs::read(kept).unwrap(), bytes, "round {round}");
    }
}

#[tokio::test]
async fn a_page_attached_to_a_discussion_runs_nothing_when_opened_alone() {
    let kronn = kronn().await;
    let disk = tempfile::tempdir().unwrap();
    let auth = format!("Bearer {OPERATOR}");
    for (file, kind, contained) in [
        ("c-html", "text/html", true),
        ("c-svg", "image/svg+xml", true),
        ("c-png", "image/png", false),
    ] {
        let path = disk.path().join(file);
        std::fs::write(&path, b"<svg/>").unwrap();
        let path = path.to_string_lossy().into_owned();
        kronn
            .state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO context_files(id, discussion_id, filename, mime_type,
                         original_size, disk_path) VALUES (?1, 'room-1', ?1, ?2, 6, ?3)",
                    [file, kind, &path],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let path = format!("/api/discussions/room-1/context-files/{file}/content");
        let headers = [("authorization", auth.as_str())];
        let served = kronn.send("GET", &path, &headers, vec![]).await;
        assert_eq!(served.status(), 200, "{file}");
        assert_eq!(served.headers()["x-content-type-options"], "nosniff");
        let policy = served.headers().get("content-security-policy");
        assert_eq!(policy.is_some(), contained, "{file}: {policy:?}");
    }
}

#[tokio::test]
async fn adding_a_content_general_holds_tells_nothing_of_who_made_it() {
    let kronn = kronn().await;
    let disk = tempfile::tempdir().unwrap();
    kronn
        .state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions(id, title, project_id, created_at, updated_at)
                 VALUES ('room-g2', 'rg2', NULL, '', '')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for (file, room) in [("g-one", "room-g"), ("g-two", "room-g2")] {
        let path = disk.path().join(file);
        std::fs::write(&path, b"one content for two rooms").unwrap();
        let path = path.to_string_lossy().into_owned();
        kronn
            .state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO context_files(id, discussion_id, filename, mime_type,
                         original_size, disk_path) VALUES (?1, ?2, ?1, 'image/png', 25, ?3)",
                    [file, room, &path],
                )?;
                conn.execute(
                    "INSERT INTO media_jobs(id, modality, status, connection_id, model, prompt,
                         discussion_id, context_file_id, recipe_json, scheduled_at, deadline_at,
                         created_at, updated_at)
                     VALUES ('job-' || ?1, 'image', 'completed', 'c', 'm', 'words of ' || ?1,
                         ?2, ?1, '{\"seed\":\"of ' || ?1 || '\"}', '', '', '', '')",
                    [file, room],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }
    let add = async |room: &str, file: &str| {
        let agent = agent_of(room);
        let asked = json!({"context_file_id": file});
        let path = "/api/assets/from-file";
        kronn.json("POST", path, agent.value(), Some(asked)).await
    };
    let first = add("room-g", "g-one").await.to_string();
    assert!(first.contains("words of g-one"), "{first}");
    let second = add("room-g2", "g-two").await;
    assert_eq!(second["data"]["already_there"], true, "{second}");
    let sent = kronn
        .upload(
            agent_of("room-g2").value(),
            None,
            "x",
            b"one content for two rooms",
        )
        .await;
    for answer in [second.to_string(), sent.to_string()] {
        assert!(answer.contains("words of g-two"), "{answer}");
        // The name is everyone's in General; the words, the recipe and the job are not.
        assert!(!answer.contains("of g-one"), "{answer}");
        assert!(!answer.contains("job-g-one"), "{answer}");
        assert!(!answer.contains("\"room-g\""), "{answer}");
    }
}

#[tokio::test]
async fn a_file_a_joined_command_line_adds_says_which_session_brought_it() {
    let kronn = kronn().await;
    let room: String = kronn
        .state
        .db
        .with_conn(|conn| {
            let room: String =
                conn.query_row("SELECT id FROM discussions LIMIT 1", [], |row| row.get(0))?;
            conn.execute(
                "INSERT INTO discussion_sessions
                     (id, disc_id, agent_type, session_id, role, status, joined_at, resume_token_hash)
                 VALUES (77, ?1, 'ClaudeCode', 's', 'peer', 'active', '2026-01-01', ?2)",
                rusqlite::params![room, ""],
            )?;
            let real = {
                use sha2::Digest;
                let digest = sha2::Sha256::digest(b"proof");
                digest.iter().map(|b| format!("{b:02x}")).collect::<String>()
            };
            conn.execute(
                "UPDATE discussion_sessions SET resume_token_hash = ?1 WHERE id = 77",
                [real],
            )?;
            Ok(room)
        })
        .await
        .unwrap();
    let auth = format!("Bearer {OPERATOR}");
    for (proof, session, creator) in [
        ("proof", json!(77), "ClaudeCode"),
        ("forged", Value::Null, "agent"),
    ] {
        let mut body = format!(
            "--XX\r\nContent-Disposition: form-data; name=\"session_credential\"\r\n\r\n{proof}\r\n"
        )
        .into_bytes();
        body.extend(multipart(None, proof, proof.as_bytes()).1);
        let headers = [
            ("authorization", auth.as_str()),
            ("content-type", "multipart/form-data; boundary=XX"),
            (AGENT_MARKER_HEADER, "1"),
        ];
        let (_, added) = read(kronn.send("POST", "/api/assets", &headers, body).await).await;
        let source = &added["data"]["asset"]["sources"][0];
        assert_eq!(source["cli_session"], session, "{added}");
        assert_eq!(source["creator"], creator, "{added}");
        if proof == "proof" {
            assert_eq!(source["discussion_id"], json!(room), "{added}");
        }
    }
}

#[tokio::test]
async fn a_file_says_where_it_is_and_where_it_was_written() {
    let kronn = kronn().await;
    let folder = tempfile::tempdir().unwrap();
    let held = folder.path().join("held.png");
    std::fs::write(&held, b"wall").unwrap();
    let (held, gone) = (
        held.to_str().unwrap().to_string(),
        folder.path().join("gone").to_str().unwrap().to_string(),
    );
    kronn
        .state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO context_files (id, discussion_id, filename, original_size, disk_path)
                 VALUES ('held', 'room-1', 'a', 4, ?1), ('gone', 'room-2', 'b', 4, ?2)",
                [held, gone],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let wall = id(&kronn
        .upload(OPERATOR, Some("p1"), "wall.png", b"wall")
        .await);
    let details = async || {
        let path = format!("/api/assets/{wall}/details");
        kronn.json("GET", &path, OPERATOR, None).await["data"].clone()
    };
    let before = details().await;
    let rooms: Vec<&str> = before["discussions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|place| place["discussion_id"].as_str().unwrap())
        .collect();
    assert_eq!(rooms, ["room-1"], "{before}");
    assert_eq!(
        (&before["checking"], &before["exports"]),
        (&json!(false), &json!([]))
    );

    let writer = mint(BridgeScope {
        discussion_ids: vec!["room-1".into()],
        writes_files: true,
        ..Default::default()
    })
    .unwrap();
    let written = json!({
        "folder": "/code/site", "path": "public/wall.webp", "size": 12, "media_type": "image/webp",
        "width": 512, "height": 256, "quality": 80,
    });
    let path = format!("/api/assets/{wall}/exported");
    let reader = agent_of("room-1");
    let refused = kronn
        .json("POST", &path, reader.value(), Some(written.clone()))
        .await;
    assert_eq!(refused["error_code"], "asset_read_only", "{refused}");
    let mut hidden = written.clone();
    hidden["path"] = json!("a\nb");
    let refused = kronn
        .json("POST", &path, writer.value(), Some(hidden))
        .await;
    assert_eq!(refused["error_code"], "asset_invalid", "{refused}");
    for _ in 0..2 {
        let kept = kronn
            .json("POST", &path, writer.value(), Some(written.clone()))
            .await;
        assert_eq!(kept["success"], true, "{kept}");
    }
    for (field, value) in [
        ("path", json!("../wall.webp")),
        ("folder", json!("site")),
        ("size", json!(u64::MAX)),
    ] {
        let mut wrong = written.clone();
        wrong[field] = value;
        let refused = kronn.json("POST", &path, writer.value(), Some(wrong)).await;
        assert_eq!(refused["error_code"], "asset_invalid", "{refused}");
    }
    let after = details().await;
    assert_eq!(after["exports"].as_array().unwrap().len(), 1, "{after}");
    assert_eq!(after["exports"][0]["path"], "public/wall.webp");
    assert_eq!(after["exports"][0]["times"], 2);

    // Rooms and folders are for a person: a launch does not open this sheet at all.
    let path = format!("/api/assets/{wall}/details");
    let seen = kronn.json("GET", &path, writer.value(), None).await;
    assert_eq!(seen["success"], false, "{seen}");
    assert_eq!(seen["data"], json!(null));
}

#[tokio::test]
async fn a_page_serves_its_own_files_and_the_library_files_it_may_name() {
    let kronn = kronn().await;
    let one = id(&kronn.upload(OPERATOR, Some("p1"), "wall.png", PNG).await);
    let other = id(&kronn
        .upload(OPERATOR, Some("p2"), "secret.txt", b"of-p2")
        .await);
    let general = id(&kronn
        .upload(OPERATOR, None, "note.txt", b"of-general")
        .await);
    let page = kronn
        .json(
            "POST",
            "/api/pages",
            OPERATOR,
            Some(json!({"title": "Game", "project_id": "p1", "html": "<h1>One</h1>"})),
        )
        .await;
    let page = page["data"]["id"].as_str().expect("page").to_string();
    let save = |body: Value| {
        let path = format!("/api/pages/{page}/html");
        let kronn = &kronn;
        async move {
            let saved = kronn.json("PUT", &path, OPERATOR, Some(body)).await;
            saved["data"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{saved}"))
                .to_string()
        }
    };
    let first = save(json!({"files": [
        {"path": "css/a.css", "content": "h1{color:red}"},
        {"path": "img/wall.png", "asset_id": one},
    ]}))
    .await;
    let second = save(json!({"files": [
        {"path": "css/a.css", "replace": [{"old": "red", "new": "blue"}]},
        {"path": "img/wall.png", "delete": true},
    ]}))
    .await;
    // Its original may leave the library: the page keeps its copy.
    kronn
        .json("DELETE", &format!("/api/assets/{one}"), OPERATOR, None)
        .await;

    let auth = format!("Bearer {OPERATOR}");
    let get = |query: String| {
        let path = format!("/api/pages/{page}/files?{query}");
        let (kronn, auth) = (&kronn, auth.as_str());
        async move {
            let response = kronn
                .send("GET", &path, &[("authorization", auth)], Vec::new())
                .await;
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string()
            };
            let told = (
                response.status().as_u16(),
                header("content-type"),
                header("cache-control"),
                header("content-security-policy"),
                header("x-content-type-options"),
            );
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (told, body)
        }
    };
    let (now, text) = get("path=css/a.css".into()).await;
    assert_eq!((now.0, &text[..]), (200, &b"h1{color:blue}"[..]));
    assert!(now.1.starts_with("text/css"), "{now:?}");
    assert_eq!(now.2, "private, no-cache", "the next revision changes it");
    assert!(now.3.contains("sandbox"), "{now:?}");
    assert_eq!(now.4, "nosniff");
    let (then, text) = get(format!("path=css/a.css&revision={first}")).await;
    assert_eq!((then.0, &text[..]), (200, &b"h1{color:red}"[..]));
    assert!(then.2.contains("immutable"), "{then:?}");
    let (picture, bytes) = get(format!("path=img/wall.png&revision={first}")).await;
    assert_eq!(
        (picture.0, picture.1.as_str(), &bytes[..]),
        (200, "image/png", PNG)
    );
    // The page itself is only ever given as text.
    let (index, _) = get("path=index.html".into()).await;
    assert!(index.1.starts_with("text/plain"), "{index:?}");
    let (shared, text) = get(format!("path=kronn-asset:{general}")).await;
    assert_eq!((shared.0, &text[..]), (200, &b"of-general"[..]));
    for wrong in [
        format!("path=img/wall.png&revision={second}"),
        "path=css/none.css".into(),
        "path=../css/a.css".into(),
        "path=css/a.css&revision=another".into(),
        format!("path=kronn-asset:{other}"),
        "path=kronn-asset:none".into(),
    ] {
        assert_eq!(get(wrong.clone()).await.0 .0, 404, "{wrong}");
    }
}
