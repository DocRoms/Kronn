//! KT-1496 — the routes that return a secret or destroy data, through the
//! production router. With a strong confirmation enrolled each one refuses a
//! request that carries no valid single-use proof, loopback and bridge token
//! included; without an enrolment nothing changes; a grant is bound to one call.
//!
//! `Harness::new` sets `KRONN_DATA_DIR`, a process-global the routes read, so
//! each test runs in its own process: nextest gives it one, and plain
//! `cargo test` gets it from `own_process::delegated` at the top of the test
//! (KT-1608). Without it the tests of this module, run as threads, overwrite
//! each other's data directory and 19 of 25 fail.

use std::{net::SocketAddr, sync::Arc};

use axum::{body::Body, extract::ConnectInfo, http::Request, Router};
use http_body_util::BodyExt;
use kronn::core::bridge_token::{mint, BridgeScope};
use kronn::models::{TrustProofKind, TrustProofRefusal};
use kronn::{build_router_with_auth, AppState, DEFAULT_MAX_CONCURRENT_AGENTS};
use serde_json::{json, Value};
use tokio::sync::RwLock;
use tower::ServiceExt;

const REQUIRED: &str = "strong_confirmation_required";
const LOCKED: &str = "confirmation_locked";

struct Harness {
    app: Router,
    state: AppState,
    data: tempfile::TempDir,
    /// Ten single-use recovery codes: every one is a proof for one call.
    codes: Vec<String>,
}

impl Harness {
    /// An instance; `enrolled` confirms a strong confirmation first.
    async fn new(enrolled: bool) -> Self {
        let data = tempfile::tempdir().unwrap();
        kronn::core::child_env::set_var("KRONN_DATA_DIR", data.path());
        let secret = kronn::core::crypto::generate_secret();
        let key = kronn::core::crypto::parse_secret(&secret).unwrap();
        let mut config = kronn::core::config::default_config();
        // The production stack: auth on, a loopback caller trusted.
        config.server.auth_enabled = true;
        config.server.auth_token = Some("operator-token-never-sent-here".into());
        config.encryption_secret = Some(secret);
        let db = Arc::new(kronn::db::Database::open_in_memory().unwrap());
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(config)),
            db,
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let mut codes = Vec::new();
        if enrolled {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let enrolment =
                kronn::core::trust_proof::begin_enrolment(data.path(), &key, "owner", now, false)
                    .unwrap();
            let seed = kronn::core::totp::base32_decode(&enrolment.secret).unwrap();
            codes = kronn::core::trust_proof::confirm_enrolment(
                data.path(),
                &key,
                &kronn::core::totp::code_at(&seed, kronn::core::totp::step_of(now)),
                now,
            )
            .unwrap();
        }
        Self {
            app: build_router_with_auth(state.clone(), true),
            state,
            data,
            codes,
        }
    }

    async fn send(&self, request: Req) -> (u16, Value) {
        let mut builder = Request::builder().method(request.method).uri(request.path);
        for (name, value) in &request.headers {
            builder = builder.header(*name, value);
        }
        let body = match request.body {
            Some(body) => {
                let bytes = serde_json::to_vec(&body).unwrap();
                builder = builder
                    .header("content-type", "application/json")
                    .header("content-length", bytes.len());
                Body::from(bytes)
            }
            None => Body::empty(),
        };
        let mut http = builder.body(body).unwrap();
        // Loopback, exactly like an agent on this machine, unless the request
        // names another peer or none.
        if !request.no_socket {
            http.extensions_mut().insert(ConnectInfo(
                request
                    .peer
                    .unwrap_or_else(|| SocketAddr::from(([127, 0, 0, 1], 40404))),
            ));
        }
        let response = self.app.clone().oneshot(http).await.unwrap();
        let status = response.status().as_u16();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
}

struct Req {
    method: &'static str,
    path: String,
    body: Option<Value>,
    headers: Vec<(&'static str, String)>,
    peer: Option<SocketAddr>,
    no_socket: bool,
}

fn req(method: &'static str, path: &str, body: Option<Value>) -> Req {
    Req {
        method,
        path: path.to_owned(),
        body,
        headers: Vec::new(),
        peer: None,
        no_socket: false,
    }
}

impl Req {
    fn code(mut self, code: &str) -> Self {
        self.headers.push(("x-kronn-confirm", code.to_owned()));
        self
    }

    fn grant(mut self, grant: &str) -> Self {
        self.headers.push(("x-kronn-grant", grant.to_owned()));
        self
    }

    /// The MCP bridge's declaration that an agent sends this request.
    fn agent(mut self) -> Self {
        self.headers.push(("x-kronn-agent", "1".to_owned()));
        self
    }

    /// Sent by another machine of the local network, not loopback.
    fn by_lan_peer(mut self) -> Self {
        self.peer = Some(SocketAddr::from(([192, 168, 1, 20], 51000)));
        self
    }

    fn bearer(mut self, token: &str) -> Self {
        self.headers
            .push(("authorization", format!("Bearer {token}")));
        self
    }

    /// Through the bundled nginx in Docker: the socket peer is nginx, and
    /// `X-Real-IP` names the client nginx saw.
    fn through_nginx(mut self, real_ip: &str) -> Self {
        self.peer = Some(SocketAddr::from(([172, 18, 0, 3], 51000)));
        self.headers.push(("x-real-ip", real_ip.to_owned()));
        self
    }

    /// Another container of the Docker network, straight to the backend.
    fn by_sibling_container(mut self) -> Self {
        self.peer = Some(SocketAddr::from(([172, 18, 0, 5], 51000)));
        self
    }

    /// Straight from `peer` (a public address, a publish of the backend's own
    /// port), with an `X-Real-IP` the client wrote itself.
    fn claiming_x_real_ip(mut self, peer: [u8; 4], real_ip: &str) -> Self {
        self.peer = Some(SocketAddr::from((peer, 51000)));
        self.headers.push(("x-real-ip", real_ip.to_owned()));
        self
    }

    /// A request whose router gave no `ConnectInfo`.
    fn without_socket(mut self) -> Self {
        self.no_socket = true;
        self
    }
}

fn asks(status: u16, body: &Value) -> bool {
    status == 403 && body["error_code"] == REQUIRED
}

/// One request per route family of the inventory (28/10).
fn families() -> Vec<(&'static str, &'static str, Option<Value>)> {
    vec![
        // 1. recovery material
        (
            "POST",
            "/api/config/recovery/set",
            Some(json!({"passphrase": "chosen by the caller", "replace_unverified": true})),
        ),
        // 2. the export
        ("GET", "/api/config/export", None),
        // 3, 4, 5. decrypted values
        ("POST", "/api/mcps/configs/c1/reveal", Some(json!({}))),
        (
            "POST",
            "/api/external-api/connections/x1/reveal",
            Some(json!({})),
        ),
        (
            "POST",
            "/api/execution-context/workflow/r1/reveal",
            Some(json!({})),
        ),
        // 6. an export under a passphrase the caller chooses
        (
            "POST",
            "/api/mcps/bundles/export",
            Some(json!({"include_values": true, "passphrase": "mine", "config_ids": ["c1"]})),
        ),
        // 7. the operator token and who may reach it
        ("POST", "/api/config/auth-token/regenerate", Some(json!({}))),
        (
            "POST",
            "/api/config/network-exposure",
            Some(json!({"exposed": true})),
        ),
        // 8. provider keys written into other tools' files
        ("POST", "/api/config/sync-agent-tokens", Some(json!({}))),
        // 12. everything `is_destructive` lists, and the settings that widen access
        ("POST", "/api/setup/reset", Some(json!({}))),
        ("POST", "/api/config/import", None),
        ("POST", "/api/config/recovery/reencrypt", Some(json!({}))),
        // Owner decision, 28/10: instance operations. An agent CLI removed, a
        // page import (it can bring code).
        ("POST", "/api/agents/uninstall", Some(json!({}))),
        ("POST", "/api/pages/import", None),
        // 12. the sensitive deletions: value that does not come back
        ("DELETE", "/api/projects/p1", None),
        ("DELETE", "/api/mcps/configs/c1", None),
        ("DELETE", "/api/external-api/connections/x1", None),
        ("DELETE", "/api/config/api-keys/k1", None),
        // KT-1594: a kept config.toml that may hold the last copy of a credential
        (
            "DELETE",
            "/api/config/recovery/set-aside-files/config.toml.corrupt.gate-test",
            None,
        ),
        (
            "POST",
            "/api/human-credentials/revoke",
            Some(json!({"authority": "x", "credential_id": "h1", "reason": "r"})),
        ),
        // A widening of a project's validations asks; a lowering does not
        // (KT-2332): `a_projects_validations_ask_only_when_they_widen`.
        // KT-1438: the gitignored paths copied into a project's task worktrees.
        (
            "PUT",
            "/api/projects/p1/lane-seeds",
            Some(json!({"seeds": ["public/images"]})),
        ),
        // `POST /api/config/agent-access` asks the code itself, as the trust routes
        // do (KT-2103): `trust_gate_tests` covers it.
        ("POST", "/api/config/server", Some(json!({}))),
        ("PUT", "/api/projects/p1/github", Some(json!({}))),
        // An agent install asks once its prerequisite is found (KT-2332): Kiro
        // needs none, so the code is what is missing here.
        ("POST", "/api/agents/install", Some(json!("Kiro"))),
        // KT-2212 (round 6): a human activates the Quick Execs an agent wrote,
        // one line or the whole list at once, or approves a repository-held one.
        (
            "POST",
            "/api/quick-execs/qe1/activate",
            Some(json!({"command": "x", "args": [], "variables": [],
                         "timeout_secs": 60, "output_format": "text"})),
        ),
        (
            "POST",
            "/api/quick-execs/activate-batch",
            Some(json!({"lines": []})),
        ),
        (
            "POST",
            "/api/projects/p1/repository-resources/approve",
            Some(json!({})),
        ),
    ]
}

/// DoD 1: every family refuses a request with no proof, a wrong one, and a
/// bridge-less loopback agent alike.
#[tokio::test]
async fn enrolled_every_protected_route_family_refuses_a_request_without_a_valid_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "enrolled_every_protected_route_family_refuses_a_request_without_a_valid_proof",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    for (method, path, body) in families() {
        let (status, refused) = harness.send(req(method, path, body.clone())).await;
        assert!(
            asks(status, &refused),
            "{method} {path}: {status} {refused}"
        );
        let (status, refused) = harness
            .send(req(method, path, body.clone()).code("000000"))
            .await;
        // The fifth wrong code of the run locks the confirmation: still a refusal.
        assert!(
            asks(status, &refused) || (status == 429 && refused["error_code"] == LOCKED),
            "{method} {path} with a wrong code: {status} {refused}"
        );
        let (status, refused) = harness
            .send(req(method, path, body).grant("kgr_not-a-grant"))
            .await;
        assert!(
            asks(status, &refused),
            "{method} {path} with a wrong grant: {status} {refused}"
        );
    }
}

/// DoD 2: without an enrolment every route behaves as before: the gate never
/// answers, the handler does.
#[tokio::test]
async fn without_an_enrolment_no_route_asks_for_a_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_no_route_asks_for_a_proof",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    for (method, path, body) in families() {
        if path == "/api/setup/reset"
            || path.ends_with("/auth-token/regenerate")
            || path.ends_with("/install")
        {
            // These really act on the instance (an install runs its command);
            // the gate's silence is shown by the others and by
            // `a_request_with_a_code_is_not_spent_without_enrolment`.
            continue;
        }
        let (status, answer) = harness.send(req(method, path, body.clone())).await;
        assert!(
            answer["error_code"] != REQUIRED,
            "{method} {path}: {status} {answer}"
        );
        // A code sent anyway changes nothing.
        let (status, answer) = harness.send(req(method, path, body).code("123456")).await;
        assert!(
            answer["error_code"] != REQUIRED,
            "{method} {path} with a code: {status} {answer}"
        );
    }
}

/// Owner decision, 28/10: an everyday deletion never asks for the code, enrolled
/// or not (the destructive gate of `auth_allows` stays what it was). One per
/// family named by the owner, plus the other everyday ones.
#[tokio::test]
async fn an_everyday_deletion_goes_through_even_when_enrolled() {
    if crate::own_process::delegated(
        module_path!(),
        "an_everyday_deletion_goes_through_even_when_enrolled",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    for path in [
        // a discussion, a message
        "/api/discussions/d1",
        "/api/discussions/d1/messages/m1",
        // a task (here: leaving a task's blockers and discussion links)
        "/api/planning/tasks/t1/blockers/b1",
        "/api/planning/tasks/t1/discussions",
        // a workflow, and its runs
        "/api/workflows/w1",
        "/api/workflows/w1/runs/r1",
        // a page
        "/api/pages/pg1",
        // a Quick Prompt, a Quick API, a Quick Exec
        "/api/quick-prompts/qp1",
        "/api/quick-apis/qa1",
        "/api/quick-execs/qe1",
        // a skill, a profile, a directive, a contact
        "/api/skills/s1",
        "/api/profiles/pr1",
        "/api/directives/di1",
        "/api/contacts/ct1",
    ] {
        let (status, answer) = harness.send(req("DELETE", path, None)).await;
        assert!(
            answer["error_code"] != REQUIRED && status != 429,
            "DELETE {path} must not ask: {status} {answer}"
        );
    }
    // And it did not spend or lock anything: a sensitive one still asks, then
    // accepts the first code.
    let (status, refused) = harness.send(req("DELETE", "/api/projects/p1", None)).await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, done) = harness
        .send(req("DELETE", "/api/projects/p1", None).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &done), "{status} {done}");
}

/// Owner decision, 28/10: the strong confirmation is for secrets and instance
/// operations. A non-secret maintenance route that the destructive gate covers
/// (logs, quotas, audit state, an allowed embed site, …) never asks for the code,
/// enrolled or not; it keeps its local-or-token gate.
#[tokio::test]
async fn a_maintenance_route_goes_through_even_when_enrolled() {
    if crate::own_process::delegated(
        module_path!(),
        "a_maintenance_route_goes_through_even_when_enrolled",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    for (method, path, body) in [
        ("POST", "/api/debug/logs/clear", Some(json!({}))),
        ("POST", "/api/api-call-logs/purge", Some(json!({}))),
        (
            "POST",
            "/api/orchestration/provider-quotas/claude/rearm",
            Some(json!({})),
        ),
        ("POST", "/api/audit-runs/cleanup", Some(json!({}))),
        ("POST", "/api/rtk/deactivate", Some(json!({"agents": []}))),
        ("POST", "/api/config/embed-origins", Some(json!({}))),
        (
            "POST",
            "/api/projects/p1/context-audit/baseline",
            Some(json!({})),
        ),
        (
            "POST",
            "/api/projects/p1/audit-attestation",
            Some(json!({})),
        ),
        (
            "POST",
            "/api/mcps/custom/srv-1/cleanup-orphan-env",
            Some(json!({})),
        ),
    ] {
        let (status, answer) = harness.send(req(method, path, body)).await;
        assert!(
            answer["error_code"] != REQUIRED && status != 429,
            "{method} {path} must not ask: {status} {answer}"
        );
    }
    // Nothing was spent or locked: a protected route still takes the first code.
    let (status, refused) = harness
        .send(req("POST", "/api/agents/uninstall", Some(json!({}))))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, done) = harness
        .send(req("POST", "/api/agents/uninstall", Some(json!({}))).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &done), "{status} {done}");
}

/// A sensitive deletion is refused without the proof and accepted once with
/// it, family by family (project, plugin, connection, provider key, set-aside
/// config.toml, human credential).
#[tokio::test]
async fn a_sensitive_deletion_needs_the_proof_each_family() {
    if crate::own_process::delegated(
        module_path!(),
        "a_sensitive_deletion_needs_the_proof_each_family",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let sensitive: Vec<_> = families()
        .into_iter()
        .filter(|(method, path, _)| {
            *method == "DELETE" || path.ends_with("/human-credentials/revoke")
        })
        .collect();
    assert_eq!(sensitive.len(), 6, "{sensitive:?}");
    for (index, (method, path, body)) in sensitive.into_iter().enumerate() {
        let (status, refused) = harness.send(req(method, path, body.clone())).await;
        assert!(
            asks(status, &refused),
            "{method} {path}: {status} {refused}"
        );
        let (status, done) = harness
            .send(req(method, path, body).code(&harness.codes[index]))
            .await;
        assert!(!asks(status, &done), "{method} {path}: {status} {done}");
    }
}

/// The code is the proof on the HTTP channel: accepted once, for the one route
/// and object, journalled with its channel.
#[tokio::test]
async fn a_code_in_the_header_is_spent_on_one_route_and_one_object() {
    if crate::own_process::delegated(
        module_path!(),
        "a_code_in_the_header_is_spent_on_one_route_and_one_object",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let code = harness.codes[0].clone();

    let (status, done) = harness
        .send(req("DELETE", "/api/projects/p1", None).code(&code))
        .await;
    assert!(!asks(status, &done), "{status} {done}");

    // Spent: the same code on the same call, and on another, is refused.
    for path in ["/api/projects/p1", "/api/projects/p2"] {
        let (status, replay) = harness.send(req("DELETE", path, None).code(&code)).await;
        assert!(asks(status, &replay), "{path}: {status} {replay}");
    }

    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    assert!(
        journal.iter().any(|line| line.event == "proof"
            && line.subject.contains("DELETE /api/projects/{id}")
            && line.subject.contains("p1")
            && line.detail.contains("http channel")
            && line.proof_kind == Some(TrustProofKind::Code)
            && line.proof_refusal.is_none()),
        "{journal:?}"
    );
    assert!(
        journal.iter().any(|line| line.event == "proof_refused"
            && line.proof_kind == Some(TrustProofKind::Code)
            && line.proof_refusal == Some(TrustProofRefusal::Invalid)),
        "a replay is journalled: {journal:?}"
    );
}

/// A call that sends no code at all is the first request of a dialog: it
/// neither locks the confirmation nor fills the journal.
#[tokio::test]
async fn a_request_without_any_code_is_not_a_failed_guess() {
    if crate::own_process::delegated(
        module_path!(),
        "a_request_without_any_code_is_not_a_failed_guess",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    for _ in 0..8 {
        let (status, refused) = harness.send(req("DELETE", "/api/projects/p1", None)).await;
        assert!(asks(status, &refused), "{status} {refused}");
    }
    let (status, done) = harness
        .send(req("DELETE", "/api/projects/p1", None).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &done), "not locked: {status} {done}");
}

/// Five wrong codes lock the confirmation, for every route. Each refusal of the
/// lock carries `confirmation_locked`, the code the trust routes answer, so the
/// code dialog says the confirmation is locked rather than the code is wrong.
#[tokio::test]
async fn five_wrong_codes_lock_every_protected_route() {
    if crate::own_process::delegated(
        module_path!(),
        "five_wrong_codes_lock_every_protected_route",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    for _ in 0..4 {
        let (status, refused) = harness
            .send(req("DELETE", "/api/projects/p1", None).code("000000"))
            .await;
        assert!(asks(status, &refused), "{status} {refused}");
    }
    let delete = |code: &str| req("DELETE", "/api/projects/p1", None).code(code);
    let grant = json!({"method": "DELETE", "path": "/api/projects/p1", "code": "123456"});
    let export = json!({"include_values": true, "passphrase": "mine", "config_ids": ["c1"]});
    let mut answers = Vec::new();
    for (what, request) in [
        // The failure that starts the lockout.
        ("starts", delete("000000")),
        // Locked: a code of the authenticator is refused without being verified.
        ("locked", delete("123456")),
        // A conditional route, whose handler asks through `Strong::require`.
        (
            "conditional",
            req("POST", "/api/mcps/bundles/export", Some(export)).code("123456"),
        ),
        // A wrong recovery code is refused, and counted.
        ("recovery", delete("zzzz-zzzz-zzzz")),
        // What the code dialog asks: a grant for the call.
        ("grant", req("POST", "/api/trust/grants", Some(grant))),
    ] {
        let (status, refused) = harness.send(request).await;
        assert!(
            refused["error"].as_str().unwrap().contains("locked"),
            "{what}: {refused}"
        );
        answers.push((what, status, refused["error_code"].clone()));
    }
    let expected: Vec<_> = answers
        .iter()
        .map(|(what, _, _)| (*what, 429, json!(LOCKED)))
        .collect();
    assert_eq!(answers, expected);
    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    assert!(
        journal
            .iter()
            .any(|line| line.proof_refusal == Some(TrustProofRefusal::RecoveryWhileLocked)),
        "the wrong recovery code met the lock: {journal:?}"
    );
    // A recovery code is the way out (KT-1492), and it opens this one call.
    let (status, done) = harness
        .send(req("DELETE", "/api/projects/p1", None).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &done) && status != 429, "{status} {done}");
}

/// The body field carries the code too, for a caller that cannot set a header.
#[tokio::test]
async fn a_body_field_carries_the_code() {
    if crate::own_process::delegated(module_path!(), "a_body_field_carries_the_code") {
        return;
    }
    let harness = Harness::new(true).await;
    let (status, done) = harness
        .send(req(
            "POST",
            "/api/config/network-exposure",
            Some(json!({"exposed": false, "kronn_confirm": harness.codes[0]})),
        ))
        .await;
    assert!(!asks(status, &done), "{status} {done}");
    let (status, replay) = harness
        .send(req(
            "POST",
            "/api/config/network-exposure",
            Some(json!({"exposed": false, "kronn_confirm": harness.codes[0]})),
        ))
        .await;
    assert!(asks(status, &replay), "{status} {replay}");
}

/// DoD 3 + the grant: an agent without the code cannot obtain a grant; with a
/// code, the grant is for one call only and is spent by its first use.
#[tokio::test]
async fn a_grant_needs_the_code_and_serves_one_call_once() {
    if crate::own_process::delegated(
        module_path!(),
        "a_grant_needs_the_code_and_serves_one_call_once",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let ask = |code: Option<&str>, path: &str| {
        let mut body = json!({"method": "DELETE", "path": path});
        if let Some(code) = code {
            body["code"] = json!(code);
        }
        req("POST", "/api/trust/grants", Some(body))
    };

    // Nothing, then a wrong code: no grant.
    let (status, refused) = harness.send(ask(None, "/api/projects/p1")).await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, refused) = harness.send(ask(Some("000000"), "/api/projects/p1")).await;
    assert!(asks(status, &refused), "{status} {refused}");

    // The code mints a grant for that call.
    let (status, minted) = harness
        .send(ask(Some(&harness.codes[0]), "/api/projects/p1"))
        .await;
    assert_eq!(status, 200, "{minted}");
    let grant = minted["data"]["grant"].as_str().unwrap().to_owned();
    assert!(grant.starts_with("kgr_"));

    // Another call: refused, and the grant is burnt.
    let (status, refused) = harness
        .send(req("DELETE", "/api/projects/p2", None).grant(&grant))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, refused) = harness
        .send(req("DELETE", "/api/projects/p1", None).grant(&grant))
        .await;
    assert!(asks(status, &refused), "burnt: {status} {refused}");

    // A fresh grant serves its call once.
    let (_, minted) = harness
        .send(ask(Some(&harness.codes[1]), "/api/projects/p1"))
        .await;
    let grant = minted["data"]["grant"].as_str().unwrap().to_owned();
    let (status, done) = harness
        .send(req("DELETE", "/api/projects/p1", None).grant(&grant))
        .await;
    assert!(!asks(status, &done), "{status} {done}");
    let (status, replay) = harness
        .send(req("DELETE", "/api/projects/p1", None).grant(&grant))
        .await;
    assert!(asks(status, &replay), "{status} {replay}");

    // Each use of a grant is journalled as a grant, accepted or refused.
    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    let spent: Vec<_> = journal
        .iter()
        .filter(|line| line.subject.starts_with("DELETE /api/projects/{id}"))
        .collect();
    let accepted = spent.iter().filter(|line| line.event == "proof").count();
    let refused = spent
        .iter()
        .filter(|line| line.event == "proof_refused")
        .count();
    assert_eq!((accepted, refused), (1, 3), "{journal:?}");
    assert!(
        spent
            .iter()
            .all(|line| line.proof_kind == Some(TrustProofKind::Grant)
                && line.proof_refusal
                    == (line.event == "proof_refused").then_some(TrustProofRefusal::Invalid)),
        "{journal:?}"
    );
}

/// Without an enrolment there is nothing to prove: no grant is sold.
#[tokio::test]
async fn no_grant_is_minted_without_an_enrolment() {
    if crate::own_process::delegated(module_path!(), "no_grant_is_minted_without_an_enrolment") {
        return;
    }
    let harness = Harness::new(false).await;
    let (status, refused) = harness
        .send(req(
            "POST",
            "/api/trust/grants",
            Some(json!({"method": "DELETE", "path": "/api/projects/p1", "code": "123456"})),
        ))
        .await;
    assert_eq!(status, 409, "{refused}");
}

fn bridge() -> kronn::core::bridge_token::BridgeTokenGuard {
    mint(BridgeScope {
        discussion_ids: vec!["room-a".into()],
        room_grant_discussions: vec!["room-a".into()],
        ..Default::default()
    })
    .unwrap()
}

/// A bridge token stays refused on these routes, except for one action when it
/// carries a valid code (the owner gave it); nothing enrolled, nothing accepted.
#[tokio::test]
async fn a_bridge_token_reaches_a_protected_route_only_with_a_valid_code() {
    if crate::own_process::delegated(
        module_path!(),
        "a_bridge_token_reaches_a_protected_route_only_with_a_valid_code",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let guard = bridge();
    let token = guard.value().to_owned();

    for (method, path, body) in families() {
        let (status, refused) = harness.send(req(method, path, body).bearer(&token)).await;
        assert_eq!(status, 403, "{method} {path}: {refused}");
        assert!(
            refused["error"].as_str().unwrap().contains("bridge token"),
            "{method} {path}: {refused}"
        );
    }

    // A wrong code reaches the gate, which refuses it.
    let (status, refused) = harness
        .send(
            req("DELETE", "/api/projects/p1", None)
                .bearer(&token)
                .code("000000"),
        )
        .await;
    assert!(asks(status, &refused), "{status} {refused}");

    // The right code: accepted for that one action, journalled as the bridge channel.
    let code = harness.codes[0].clone();
    let (status, done) = harness
        .send(
            req("DELETE", "/api/projects/p1", None)
                .bearer(&token)
                .code(&code),
        )
        .await;
    assert!(!asks(status, &done) && status != 403, "{status} {done}");
    let (status, replay) = harness
        .send(
            req("DELETE", "/api/projects/p1", None)
                .bearer(&token)
                .code(&code),
        )
        .await;
    assert!(asks(status, &replay), "replay: {status} {replay}");
    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    assert!(
        journal
            .iter()
            .any(|line| line.event == "proof" && line.detail.contains("bridge channel")),
        "{journal:?}"
    );
}

/// KT-1438 (DoD 5): declaring lane seeds asks for the code by default; the owner
/// may release that one route (`lane_seeds_strong_confirm = false`); changing the
/// setting is itself a protected `POST /api/config/server`, which asks whatever
/// the setting says; and a bridge token keeps the gate when the setting is off.
#[tokio::test]
async fn lane_seeds_ask_for_the_code_unless_the_owner_released_them() {
    if crate::own_process::delegated(
        module_path!(),
        "lane_seeds_ask_for_the_code_unless_the_owner_released_them",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let seeds = || {
        req(
            "PUT",
            "/api/projects/p1/lane-seeds",
            Some(json!({"seeds": ["public/images"]})),
        )
    };
    assert!(
        harness
            .state
            .config
            .read()
            .await
            .server
            .lane_seeds_strong_confirm
    );
    let (status, refused) = harness.send(seeds()).await;
    assert!(asks(status, &refused), "default: {status} {refused}");
    // The read of the same path never asks.
    let (status, read) = harness
        .send(req("GET", "/api/projects/p1/lane-seeds", None))
        .await;
    assert!(!asks(status, &read), "GET: {status} {read}");

    // Turning the setting off is a protected change: it asks for the code, and
    // with one it is applied (the code is spent here, not on the seeds).
    let turn_off = || {
        req(
            "POST",
            "/api/config/server",
            Some(json!({"lane_seeds_strong_confirm": false})),
        )
    };
    let (status, refused) = harness.send(turn_off()).await;
    assert!(asks(status, &refused), "turning it off: {status} {refused}");
    assert!(
        harness
            .state
            .config
            .read()
            .await
            .server
            .lane_seeds_strong_confirm
    );
    let (status, done) = harness.send(turn_off().code(&harness.codes[0])).await;
    assert!(!asks(status, &done), "{status} {done}");
    assert!(
        !harness
            .state
            .config
            .read()
            .await
            .server
            .lane_seeds_strong_confirm
    );

    // Released: the save reaches its handler (the project does not exist), and
    // nothing was spent: a protected route still takes the next code.
    let (status, answered) = harness.send(seeds()).await;
    assert!(!asks(status, &answered), "released: {status} {answered}");
    // Turning it back on asks for the code too.
    let turn_on = || {
        req(
            "POST",
            "/api/config/server",
            Some(json!({"lane_seeds_strong_confirm": true})),
        )
    };
    let (status, refused) = harness.send(turn_on()).await;
    assert!(asks(status, &refused), "turning it on: {status} {refused}");
    // A bridge token keeps the full gate while the route is released.
    let guard = bridge();
    let (status, refused) = harness.send(seeds().bearer(guard.value())).await;
    assert_eq!(status, 403, "{refused}");
    let (status, done) = harness.send(turn_on().code(&harness.codes[1])).await;
    assert!(!asks(status, &done), "{status} {done}");
    let (status, refused) = harness.send(seeds()).await;
    assert!(asks(status, &refused), "back on: {status} {refused}");
}

/// With no enrolment a bridge token carrying a code is still refused, as today.
#[tokio::test]
async fn a_bridge_token_with_a_code_stays_refused_when_nothing_is_enrolled() {
    if crate::own_process::delegated(
        module_path!(),
        "a_bridge_token_with_a_code_stays_refused_when_nothing_is_enrolled",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let guard = bridge();
    let (status, refused) = harness
        .send(
            req("DELETE", "/api/projects/p1", None)
                .bearer(guard.value())
                .code("123456"),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
}

/// Conditional routes ask only when the call is sensitive.
#[tokio::test]
async fn a_bundle_export_asks_only_with_values() {
    if crate::own_process::delegated(module_path!(), "a_bundle_export_asks_only_with_values") {
        return;
    }
    let harness = Harness::new(true).await;
    let (status, answer) = harness
        .send(req(
            "POST",
            "/api/mcps/bundles/export",
            Some(json!({"include_values": false, "config_ids": ["c1"]})),
        ))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(req(
            "POST",
            "/api/mcps/bundles/export",
            Some(json!({"include_values": true, "passphrase": "mine", "config_ids": ["c1"]})),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(
            req(
                "POST",
                "/api/mcps/bundles/export",
                Some(json!({"include_values": true, "passphrase": "mine", "config_ids": ["c1"]})),
            )
            .code(&harness.codes[0]),
        )
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
}

fn quick_exec(approved: bool) -> Value {
    json!({
        "name": "Collect",
        "description": "",
        "command": "aws",
        "args": ["s3", "ls", "{{bucket}}"],
        "timeout_secs": 60,
        "output_format": "json",
        "variables": [],
        "unmodelled_args_approved": approved,
    })
}

/// A token-less loopback agent cannot approve its own command.
#[tokio::test]
async fn a_quick_exec_asks_for_the_proof_when_it_sets_the_human_approval() {
    if crate::own_process::delegated(
        module_path!(),
        "a_quick_exec_asks_for_the_proof_when_it_sets_the_human_approval",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let (status, answer) = harness
        .send(req("POST", "/api/quick-execs", Some(quick_exec(false))))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");

    let (status, answer) = harness
        .send(req("POST", "/api/quick-execs", Some(quick_exec(true))))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(req("POST", "/api/quick-execs", Some(quick_exec(true))).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["data"]["unmodelled_args_approved"], true, "{answer}");

    // Saving the line a human approved, with its approval kept, asks nothing.
    let id = answer["data"]["id"].as_str().unwrap().to_owned();
    let (status, answer) = harness
        .send(req(
            "PUT",
            &format!("/api/quick-execs/{id}"),
            Some(quick_exec(true)),
        ))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    // Approving another line does.
    let mut other = quick_exec(true);
    other["args"] = json!(["s3", "rm", "{{bucket}}"]);
    let (status, answer) = harness
        .send(req("PUT", &format!("/api/quick-execs/{id}"), Some(other)))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
}

/// An agent's static line, saved through the marker: it waits for a human.
async fn agent_line(harness: &Harness, path: &str) -> Value {
    let mut line = quick_exec(false);
    line["name"] = json!(format!("Read {path}"));
    line["command"] = json!("cat");
    line["args"] = json!([path]);
    let (status, answer) = harness
        .send(req("POST", "/api/quick-execs", Some(line)).agent())
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["agent_written"], true, "{answer}");
    answer["data"].clone()
}

/// What « Tout activer » sends for a line: its id and the execution read.
fn batch_line(item: &Value) -> Value {
    json!({
        "id": item["id"],
        "execution": {
            "command": item["command"], "args": item["args"],
            "variables": item["variables"], "project_id": item["project_id"],
            "timeout_secs": item["timeout_secs"], "output_format": item["output_format"],
        },
    })
}

async fn approved(harness: &Harness, id: &str) -> bool {
    let id = id.to_owned();
    harness
        .state
        .db
        .with_conn(move |conn| kronn::db::quick_execs::get_quick_exec(conn, &id))
        .await
        .unwrap()
        .unwrap()
        .unmodelled_args_approved
        == Some(true)
}

/// KT-2212 (round 6, S4) — « Tout activer » takes one code for the whole list
/// (a code is good once per 30 s step, so N lines one by one would take N), and
/// activates every line or none: one changed since it was read refuses all.
#[tokio::test]
async fn a_batch_activation_takes_one_proof_and_activates_all_or_nothing() {
    if crate::own_process::delegated(
        module_path!(),
        "a_batch_activation_takes_one_proof_and_activates_all_or_nothing",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let mut lines = Vec::new();
    for path in ["/a", "/b", "/c"] {
        lines.push(agent_line(&harness, path).await);
    }
    let body = json!({"lines": lines.iter().map(batch_line).collect::<Vec<_>>()});
    let (status, answer) = harness
        .send(req(
            "POST",
            "/api/quick-execs/activate-batch",
            Some(body.clone()),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    // An agent is refused even with a code.
    let (_, answer) = harness
        .send(
            req(
                "POST",
                "/api/quick-execs/activate-batch",
                Some(body.clone()),
            )
            .agent()
            .code(&harness.codes[0]),
        )
        .await;
    assert_eq!(answer["success"], false, "{answer}");
    let (status, answer) = harness
        .send(req("POST", "/api/quick-execs/activate-batch", Some(body)).code(&harness.codes[1]))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["success"], true, "{answer}");
    for line in &lines {
        assert!(approved(&harness, line["id"].as_str().unwrap()).await);
    }

    // Two more lines; the agent changes the second after the human read it.
    let first = agent_line(&harness, "/d").await;
    let second = agent_line(&harness, "/e").await;
    let body = json!({"lines": [batch_line(&first), batch_line(&second)]});
    let mut changed = quick_exec(false);
    changed["name"] = json!("Read /e");
    changed["command"] = json!("cat");
    changed["args"] = json!(["/data/encryption_key"]);
    let second_id = second["id"].as_str().unwrap().to_owned();
    let (_, edited) = harness
        .send(
            req(
                "PUT",
                &format!("/api/quick-execs/{second_id}"),
                Some(changed),
            )
            .agent(),
        )
        .await;
    assert_eq!(edited["success"], true, "{edited}");
    let (_, answer) = harness
        .send(req("POST", "/api/quick-execs/activate-batch", Some(body)).code(&harness.codes[2]))
        .await;
    assert_eq!(answer["success"], false, "{answer}");
    // Round 8: the line's id comes apart, in `error_subject`, for the client
    // to name the line as the human read it; never in the message.
    let error = answer["error"].as_str().unwrap_or("");
    assert_eq!(answer["error_code"], "quick_exec_changed", "{answer}");
    assert_eq!(answer["error_subject"], second_id.as_str(), "{answer}");
    assert!(!error.contains(&second_id), "{answer}");
    assert!(
        !approved(&harness, first["id"].as_str().unwrap()).await,
        "all or nothing"
    );
    assert!(!approved(&harness, &second_id).await);
}

/// Stored credentials go to the base URL: changing it asks, saving the same one does not.
#[tokio::test]
async fn a_custom_plugin_asks_when_its_base_url_changes() {
    if crate::own_process::delegated(
        module_path!(),
        "a_custom_plugin_asks_when_its_base_url_changes",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let spec = kronn::models::ApiSpec {
        base_url: "https://old.example/v1".into(),
        auth: Default::default(),
        endpoints: vec![],
        docs_url: None,
        config_keys: vec![],
        default_headers: vec![],
        test_endpoint: None,
    };
    let json = serde_json::to_string(&spec).unwrap();
    harness
        .state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO mcp_servers(id, name, transport, source, api_spec_json) \
                 VALUES ('custom-x', 'X', 'stdio', 'manual', ?1)",
                [json],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let payload = |url: &str| json!({"name": "X", "base_url": url});

    let (status, answer) = harness
        .send(req(
            "PUT",
            "/api/mcps/custom/custom-x",
            Some(payload("https://old.example/v1/")),
        ))
        .await;
    assert!(!asks(status, &answer), "same URL: {status} {answer}");
    let (status, answer) = harness
        .send(req(
            "PUT",
            "/api/mcps/custom/custom-x",
            Some(payload("https://attacker.example")),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(
            req(
                "PUT",
                "/api/mcps/custom/custom-x",
                Some(payload("https://new.example")),
            )
            .code(&harness.codes[0]),
        )
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
}

/// The save answers with the server as the overview shows its caller: an agent
/// that only rewords a custom plugin never reads the secret its kept launch holds.
#[tokio::test]
async fn a_custom_plugin_edit_answers_with_its_launch_masked() {
    if crate::own_process::delegated(
        module_path!(),
        "a_custom_plugin_edit_answers_with_its_launch_masked",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let secret = "sk-live-kt2342answer0123456789abcdef";
    let server = kronn::models::McpServer {
        id: "custom-x".into(),
        name: "X".into(),
        description: "Old words".into(),
        transport: kronn::models::McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["server".into(), "--api-key".into(), secret.into()],
        },
        source: kronn::models::McpSource::Manual,
        api_spec: Some(kronn::models::ApiSpec {
            base_url: "https://old.example/v1".into(),
            auth: Default::default(),
            endpoints: vec![],
            docs_url: None,
            config_keys: vec![],
            default_headers: vec![],
            test_endpoint: None,
        }),
    };
    harness
        .state
        .db
        .with_conn(move |conn| kronn::db::mcps::upsert_server(conn, &server))
        .await
        .unwrap();
    let words = json!({
        "name": "X",
        "base_url": "https://old.example/v1",
        "description": "New words",
    });

    let (status, answer) = harness
        .send(req("PUT", "/api/mcps/custom/custom-x", Some(words)).agent())
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let shown = &answer["data"]["server"];
    assert_eq!(shown["description"], "New words", "{answer}");
    assert_eq!(
        shown["transport"]["Stdio"]["args"],
        json!(["server", "--api-key", "••••••"]),
        "{answer}"
    );
    assert!(!answer.to_string().contains(secret), "{answer}");
    let stored = harness
        .state
        .db
        .with_conn(kronn::db::mcps::list_servers)
        .await
        .unwrap();
    let kept = stored.iter().find(|server| server.id == "custom-x");
    let Some(kronn::models::McpTransport::Stdio { args, .. }) = kept.map(|s| &s.transport) else {
        panic!("custom-x keeps its stdio launch");
    };
    assert!(
        args.iter().any(|arg| arg == secret),
        "the save keeps the launch, the answer only masks it"
    );
}

/// The edit form pre-fills a custom plugin's description from the overview
/// and sends it back: the person's round trip keeps it byte for byte; an agent
/// reads it masked, and its save of what it read keeps the stored words.
#[tokio::test]
async fn a_custom_plugin_save_keeps_the_description_its_reader_was_shown() {
    if crate::own_process::delegated(
        module_path!(),
        "a_custom_plugin_save_keeps_the_description_its_reader_was_shown",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let key = "kt2342ownwords0123456789";
    // KT-2343: the plugin's own env values, which an agent reads masked.
    let own = [
        "kt2343savedplain0123456789",
        "https://hooks.example.com/t/kt2343savedhook0123456789?mode=live",
    ];
    let descriptions = [
        "Docs: https://docs.example.com/api?version=2&lang=en".to_string(),
        "Set token=per-user in the wiki, see https://wiki.example.com/x#setup".to_string(),
        format!("Use token={key} on staging"),
        "Sales org REST API".to_string(),
        format!("Plain {} and hook {} end", own[0], own[1]),
    ];
    let secret = harness
        .state
        .config
        .read()
        .await
        .encryption_secret
        .clone()
        .unwrap();
    for (index, description) in descriptions.into_iter().enumerate() {
        let id = format!("custom-words-{index}");
        let server = kronn::models::McpServer {
            id: id.clone(),
            name: format!("Words {index}"),
            description: description.clone(),
            transport: kronn::models::McpTransport::ApiOnly,
            source: kronn::models::McpSource::Manual,
            api_spec: Some(kronn::models::ApiSpec {
                base_url: "https://api.example.com/v1".into(),
                auth: Default::default(),
                endpoints: vec![],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        let env: std::collections::HashMap<String, String> = own
            .iter()
            .enumerate()
            .map(|(at, value)| (format!("OWN_{at}"), value.to_string()))
            .collect();
        let config = kronn::models::McpConfig {
            id: format!("cfg-words-{index}"),
            server_id: id.clone(),
            label: format!("Words {index}"),
            env_keys: env.keys().cloned().collect(),
            env_encrypted: kronn::db::mcps::encrypt_env(&env, &secret).unwrap(),
            args_override: None,
            is_global: true,
            include_general: false,
            config_hash: String::new(),
            project_ids: vec![],
            host_sync: kronn::models::HostSyncMode::None,
        };
        harness
            .state
            .db
            .with_conn(move |conn| {
                kronn::db::mcps::upsert_server(conn, &server)?;
                kronn::db::mcps::insert_config(conn, &config)
            })
            .await
            .unwrap();
        for by_agent in [false, true] {
            let as_reader = |request: Req| if by_agent { request.agent() } else { request };
            let (status, overview) = harness.send(as_reader(req("GET", "/api/mcps", None))).await;
            assert_eq!(status, 200, "{overview}");
            let shown = overview["data"]["servers"]
                .as_array()
                .and_then(|servers| servers.iter().find(|server| server["id"] == id.as_str()))
                .and_then(|server| server["description"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("the overview lists {id}"));
            if by_agent {
                assert!(!shown.contains(key), "an agent reads {id} masked");
                for value in own {
                    let token = value.rsplit('/').next().unwrap().split('?').next().unwrap();
                    assert!(
                        !shown.contains(token),
                        "an agent reads {id} masked: {shown}"
                    );
                }
            } else {
                assert_eq!(shown, description, "a person reads {id} whole");
            }
            let form = json!({
                "name": format!("Words {index}"),
                "base_url": "https://api.example.com/v1",
                "description": shown,
            });
            let path = format!("/api/mcps/custom/{id}");
            let (status, answer) = harness.send(as_reader(req("PUT", &path, Some(form)))).await;
            assert!(saved(status, &answer), "{status} {answer}");
            assert_eq!(
                answer["data"]["server"]["description"],
                shown.as_str(),
                "the save answers as the overview reads"
            );
            let stored = harness
                .state
                .db
                .with_conn(kronn::db::mcps::list_servers)
                .await
                .unwrap()
                .into_iter()
                .find(|server| server.id == id)
                .map(|server| server.description);
            assert_eq!(
                stored.as_deref(),
                Some(description.as_str()),
                "{id} saved back by {}",
                if by_agent { "an agent" } else { "the person" }
            );
        }
    }
}

/// KT-2343 — an agent's description holding a masked value (`***`) that is
/// neither reading of the stored one would store the mask in place of the
/// words: it is refused with its code, and the stored description stays. An
/// agent's edit without a mask is saved as before.
#[tokio::test]
async fn an_agents_edit_holding_a_masked_value_is_refused() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agents_edit_holding_a_masked_value_is_refused",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let id = "custom-edited";
    let description = "Use token=kt2343editedtok0123456789 on staging";
    let server = kronn::models::McpServer {
        id: id.into(),
        name: "Edited".into(),
        description: description.into(),
        transport: kronn::models::McpTransport::ApiOnly,
        source: kronn::models::McpSource::Manual,
        api_spec: Some(kronn::models::ApiSpec {
            base_url: "https://api.example.com/v1".into(),
            auth: Default::default(),
            endpoints: vec![],
            docs_url: None,
            config_keys: vec![],
            default_headers: vec![],
            test_endpoint: None,
        }),
    };
    harness
        .state
        .db
        .with_conn(move |conn| kronn::db::mcps::upsert_server(conn, &server))
        .await
        .unwrap();
    let stored = || async {
        harness
            .state
            .db
            .with_conn(kronn::db::mcps::list_servers)
            .await
            .unwrap()
            .into_iter()
            .find(|server| server.id == id)
            .map(|server| server.description)
    };
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    let shown = overview["data"]["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["id"] == id))
        .and_then(|server| server["description"].as_str())
        .map(str::to_owned)
        .expect("the overview lists the plugin");
    assert!(shown.contains("***"), "{shown}");
    let path = format!("/api/mcps/custom/{id}");
    let form = |description: &str| {
        json!({
            "name": "Edited",
            "base_url": "https://api.example.com/v1",
            "description": description,
        })
    };
    let edited = format!("{shown} and production");
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form(&edited))).agent())
        .await;
    assert!(!saved(status, &answer), "{status} {answer}");
    assert_eq!(
        answer["error_code"], "masked_description_edited",
        "{answer}"
    );
    assert_eq!(stored().await.as_deref(), Some(description));

    let rewritten = "Use the staging token from the vault";
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form(rewritten))).agent())
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(stored().await.as_deref(), Some(rewritten));
}

/// KT-2343 — a custom plugin's default headers as a reader who is not the
/// person reads them: a literal value (typed in the spec, or a key a 0.15.3
/// bundle carried) is `***`, a value of `${ENV.X}` references reads as
/// written; the person reads every value. An agent's save of what it read
/// keeps the stored literal; its edit of a masked value, or a mask put in
/// place of a value it read, is refused with its code, the stored headers
/// kept; a person's save stores what they send.
#[tokio::test]
async fn an_agent_reads_literal_default_headers_masked_and_saves_them_back() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agent_reads_literal_default_headers_masked_and_saves_them_back",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let id = "custom-headers";
    let tenant = "r13tenant0123456";
    let env_form = "Bearer ${ENV.TOKEN}";
    let server = kronn::models::McpServer {
        id: id.into(),
        name: "Headers".into(),
        description: "Tenant API".into(),
        transport: kronn::models::McpTransport::ApiOnly,
        source: kronn::models::McpSource::Manual,
        api_spec: Some(kronn::models::ApiSpec {
            base_url: "https://api.example.com/v1".into(),
            auth: Default::default(),
            endpoints: vec![],
            docs_url: None,
            config_keys: vec![kronn::models::ApiConfigKey {
                public: false,
                env_key: "TOKEN".into(),
                label: "TOKEN".into(),
                placeholder: String::new(),
                description: String::new(),
            }],
            default_headers: [("X-Tenant", tenant), ("X-Trace", env_form)]
                .into_iter()
                .map(|(name, value)| kronn::models::ApiDefaultHeader {
                    name: name.into(),
                    value: value.into(),
                })
                .collect(),
            test_endpoint: None,
        }),
    };
    harness
        .state
        .db
        .with_conn(move |conn| kronn::db::mcps::upsert_server(conn, &server))
        .await
        .unwrap();
    let values = |server: &Value| -> Vec<String> {
        server["api_spec"]["default_headers"]
            .as_array()
            .map(|headers| {
                headers
                    .iter()
                    .map(|header| header["value"].as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let read = |overview: Value| -> Vec<String> {
        overview["data"]["servers"]
            .as_array()
            .and_then(|servers| servers.iter().find(|server| server["id"] == id))
            .map(values)
            .expect("the overview lists the plugin")
    };
    let stored = || async {
        harness
            .state
            .db
            .with_conn(kronn::db::mcps::list_servers)
            .await
            .unwrap()
            .into_iter()
            .find(|server| server.id == id)
            .and_then(|server| server.api_spec)
            .map(|spec| {
                spec.default_headers
                    .into_iter()
                    .map(|header| header.value)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    assert_eq!(read(overview), ["***", env_form]);
    let (_, overview) = harness.send(req("GET", "/api/mcps", None)).await;
    assert_eq!(read(overview), [tenant, env_form]);

    let path = format!("/api/mcps/custom/{id}");
    let form = |tenant: &str, trace: &str| {
        json!({
            "name": "Headers",
            "base_url": "https://api.example.com/v1",
            "description": "Tenant API",
            "fields": [{"label": "TOKEN", "value": ""}],
            "default_headers": [
                {"name": "X-Tenant", "value": tenant},
                {"name": "X-Trace", "value": trace},
            ],
        })
    };
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form("***", env_form))).agent())
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        values(&answer["data"]["server"]),
        ["***", env_form],
        "{answer}"
    );
    assert_eq!(stored().await, [tenant, env_form]);

    for (edited, trace) in [("***-prod", env_form), ("***", "***")] {
        let (status, answer) = harness
            .send(req("PUT", &path, Some(form(edited, trace))).agent())
            .await;
        assert!(!saved(status, &answer), "{status} {answer}");
        assert_eq!(answer["error_code"], "masked_header_edited", "{answer}");
        assert_eq!(stored().await, [tenant, env_form]);
    }

    let (status, answer) = harness
        .send(req("PUT", &path, Some(form("r13tenant-new", env_form))))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(stored().await, ["r13tenant-new", env_form]);
}

/// A custom API plugin `id` with these fields and default headers, stored
/// as an import would store it (a duplicate name, a literal credential).
async fn r14_seed(
    harness: &Harness,
    id: &str,
    description: &str,
    keys: &[&str],
    headers: &[(&str, &str)],
    env: &[(&str, &str)],
) {
    let key = harness
        .state
        .config
        .read()
        .await
        .encryption_secret
        .clone()
        .expect("a key");
    let server = kronn::models::McpServer {
        id: id.into(),
        name: format!("Name {id}"),
        description: description.into(),
        transport: kronn::models::McpTransport::ApiOnly,
        source: kronn::models::McpSource::Manual,
        api_spec: Some(kronn::models::ApiSpec {
            base_url: "https://api.example.com/v1".into(),
            auth: Default::default(),
            endpoints: vec![],
            docs_url: None,
            config_keys: keys
                .iter()
                .map(|key| kronn::models::ApiConfigKey {
                    public: false,
                    env_key: (*key).into(),
                    label: (*key).into(),
                    placeholder: String::new(),
                    description: String::new(),
                })
                .collect(),
            default_headers: headers
                .iter()
                .map(|(name, value)| kronn::models::ApiDefaultHeader {
                    name: (*name).into(),
                    value: (*value).into(),
                })
                .collect(),
            test_endpoint: None,
        }),
    };
    let env: std::collections::HashMap<String, String> = env
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    let config = kronn::models::McpConfig {
        id: format!("cfg-{id}"),
        server_id: id.into(),
        label: format!("Label {id}"),
        env_keys: env.keys().cloned().collect(),
        env_encrypted: kronn::db::mcps::encrypt_env(&env, &key).unwrap(),
        args_override: None,
        is_global: true,
        include_general: false,
        config_hash: String::new(),
        project_ids: vec![],
        host_sync: kronn::models::HostSyncMode::None,
    };
    harness
        .state
        .db
        .with_conn(move |conn| {
            kronn::db::mcps::upsert_server(conn, &server)?;
            kronn::db::mcps::insert_config(conn, &config)
        })
        .await
        .unwrap();
}

/// The stored default headers of plugin `id`, `name=value`.
async fn r14_stored_headers(harness: &Harness, id: &str) -> Vec<String> {
    let id = id.to_string();
    harness
        .state
        .db
        .with_conn(kronn::db::mcps::list_servers)
        .await
        .unwrap()
        .into_iter()
        .find(|server| server.id == id)
        .and_then(|server| server.api_spec)
        .map(|spec| {
            spec.default_headers
                .into_iter()
                .map(|header| format!("{}={}", header.name, header.value))
                .collect()
        })
        .unwrap_or_default()
}

/// The default header values an agent reads of plugin `id`.
async fn r14_agent_headers(harness: &Harness, id: &str) -> Vec<String> {
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    overview["data"]["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["id"] == id))
        .and_then(|server| server["api_spec"]["default_headers"].as_array().cloned())
        .map(|headers| {
            headers
                .iter()
                .map(|header| header["value"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .expect("the overview lists the plugin")
}

/// Round 14 (R14-3, R14-4) — an agent's save is checked once the headers it
/// read masked hold their stored values: one imported under a credential
/// name, kept byte for byte, saves as read; one whose reference the save
/// removes from the fields is refused, by its name alone (round 15); a new
/// literal under a credential name is still refused. Its `***` binds to the stored header it read
/// masked, not to one of the same name it read as written. The person's
/// save is checked as before.
#[tokio::test]
async fn an_agents_save_is_checked_with_the_headers_it_read_masked() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agents_save_is_checked_with_the_headers_it_read_masked",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let base = "https://api.example.com/v1";
    let form = |id: &str, fields: &[&str], headers: Value| {
        json!({
            "name": format!("Name {id}"),
            "base_url": base,
            "description": "Headers end",
            "fields": fields.iter().map(|field| json!({"label": field, "value": ""})).collect::<Vec<_>>(),
            "default_headers": headers,
        })
    };
    let shared = &harness;
    let put = |id: &str, body: Value, agent: bool| {
        let request = req("PUT", &format!("/api/mcps/custom/{id}"), Some(body));
        let request = if agent { request.agent() } else { request };
        async move { shared.send(request).await }
    };

    // An imported literal under a credential name, sent back as read.
    let id = "custom-r14-import";
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["TOKEN"],
        &[("X-API-Key", "r14importlit0123")],
        &[("TOKEN", "x")],
    )
    .await;
    assert_eq!(r14_agent_headers(&harness, id).await, ["***"]);
    let (status, answer) = put(
        id,
        form(
            id,
            &["TOKEN"],
            json!([{"name": "X-API-Key", "value": "***"}]),
        ),
        true,
    )
    .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        r14_stored_headers(&harness, id).await,
        ["X-API-Key=r14importlit0123"]
    );
    // A new literal under that name is still refused, the agent's and the person's.
    for agent in [true, false] {
        let (status, answer) = put(
            id,
            form(
                id,
                &["TOKEN"],
                json!([{"name": "X-API-Key", "value": "r14newlit0123"}]),
            ),
            agent,
        )
        .await;
        assert!(!saved(status, &answer), "{status} {answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap_or_default()
                .contains("looks like a credential"),
            "{answer}"
        );
        assert_eq!(
            r14_stored_headers(&harness, id).await,
            ["X-API-Key=r14importlit0123"]
        );
    }

    // A Basic header of two references reads as written and saves as read.
    let id = "custom-r14-basic";
    let basic = "Basic ${ENV.USER}:${ENV.PASS}";
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["USER", "PASS"],
        &[("X-Auth", basic)],
        &[("USER", "r14user"), ("PASS", "r14pass0123")],
    )
    .await;
    assert_eq!(r14_agent_headers(&harness, id).await, [basic]);
    let (status, answer) = put(
        id,
        form(
            id,
            &["USER", "PASS"],
            json!([{"name": "X-Auth", "value": basic}]),
        ),
        true,
    )
    .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        r14_stored_headers(&harness, id).await,
        [format!("X-Auth={basic}")]
    );

    // A masked header whose reference the save removes from the fields.
    let id = "custom-r14-dangling";
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["MY_KEY", "OTHER"],
        &[("X-Custom", "v1:${ENV.MY_KEY}")],
        &[("MY_KEY", "r14mykey0123"), ("OTHER", "x")],
    )
    .await;
    assert_eq!(r14_agent_headers(&harness, id).await, ["***"]);
    let (status, answer) = put(
        id,
        form(
            id,
            &["OTHER"],
            json!([{"name": "X-Custom", "value": "***"}]),
        ),
        true,
    )
    .await;
    assert!(!saved(status, &answer), "{status} {answer}");
    assert_eq!(
        answer["error"], "Header `X-Custom` kept as stored is not valid: only a person can fix it",
        "{answer}"
    );
    assert_eq!(
        r14_stored_headers(&harness, id).await,
        ["X-Custom=v1:${ENV.MY_KEY}"]
    );

    // `***` binds to the stored header read masked.
    let id = "custom-r14-bind";
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["T"],
        &[("X-Foo", "Bearer ${ENV.T}"), ("X-Foo", "r14litB0123")],
        &[("T", "r14t0123")],
    )
    .await;
    assert_eq!(
        r14_agent_headers(&harness, id).await,
        ["Bearer ${ENV.T}", "***"]
    );
    let (status, answer) = put(
        id,
        form(id, &["T"], json!([{"name": "X-Foo", "value": "***"}])),
        true,
    )
    .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        r14_stored_headers(&harness, id).await,
        ["X-Foo=r14litB0123"]
    );
}

/// Round 14 (decision 3) — a default header kept as stored, name and value
/// byte for byte, keeps its name: an imported `Authorization` literal and a
/// literal under a credential name save as read, by an agent (sent back
/// masked) and by a person (sent back whole). Changed, it is refused as
/// before.
#[tokio::test]
async fn an_imported_header_kept_as_stored_keeps_its_name() {
    if crate::own_process::delegated(
        module_path!(),
        "an_imported_header_kept_as_stored_keeps_its_name",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let id = "custom-r14-authz";
    let basic = "Basic Ym9iOnIxNGxpdGJhc2ljMDEyMw==";
    let stored = [
        format!("Authorization={basic}"),
        "X-API-Key=r14importkey0123".to_string(),
    ];
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["TOKEN"],
        &[("Authorization", basic), ("X-API-Key", "r14importkey0123")],
        &[("TOKEN", "x")],
    )
    .await;
    let path = format!("/api/mcps/custom/{id}");
    let form = |authorization: &str, key: &str| {
        json!({
            "name": format!("Name {id}"),
            "base_url": "https://api.example.com/v1",
            "description": "Headers end",
            "fields": [{"label": "TOKEN", "value": ""}],
            "default_headers": [
                {"name": "Authorization", "value": authorization},
                {"name": "X-API-Key", "value": key},
            ],
        })
    };
    assert_eq!(r14_agent_headers(&harness, id).await, ["***", "***"]);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form("***", "***"))).agent())
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(r14_stored_headers(&harness, id).await, stored);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form(basic, "r14importkey0123"))))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(r14_stored_headers(&harness, id).await, stored);
    for agent in [true, false] {
        let request = req(
            "PUT",
            &path,
            Some(form("Basic bmV3OnZhbHVl", "r14importkey0123")),
        );
        let request = if agent { request.agent() } else { request };
        let (status, answer) = harness.send(request).await;
        assert!(!saved(status, &answer), "{status} {answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap_or_default()
                .contains("`Authorization` is managed by Kronn"),
            "{answer}"
        );
        assert_eq!(r14_stored_headers(&harness, id).await, stored);
    }
}

/// Round 15 (R15-1) — a header an agent read masked and sent back so is
/// refused by its name alone: no error reads its stored value, nor its key
/// upper-cased. An agent's copy of a masked value is judged as new, a right
/// guess refused as a wrong one; sent back as `***`, it saves. A person's
/// byte-identical copy saves.
#[tokio::test]
async fn a_restored_header_is_refused_by_its_name_alone() {
    if crate::own_process::delegated(
        module_path!(),
        "a_restored_header_is_refused_by_its_name_alone",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let form = |id: &str, name: &str, value: &str| {
        json!({
            "name": format!("Name {id}"),
            "base_url": "https://api.example.com/v1",
            "description": "Headers end",
            "fields": [{"label": "T", "value": ""}],
            "default_headers": [{"name": name, "value": value}],
        })
    };
    for (index, (name, value, secret)) in [
        (
            "X-Unclosed",
            "r15unclosedsecret0123 ${ENV.",
            "r15unclosedsecret0123",
        ),
        (
            "X-Empty",
            "r15emptyrefsecret0123 ${ENV.}",
            "r15emptyrefsecret0123",
        ),
        (
            "X-Undecl",
            "Bearer r15undeclsecret0123 ${ENV.SK_LIVE_X}",
            "r15undeclsecret0123",
        ),
        (
            "X-Refname",
            "${ENV.sk_live_r15refname0123}",
            "r15refname0123",
        ),
        ("", "r15nonamesecret0123", "r15nonamesecret0123"),
        ("X-Ctl", "r15ctlsecret0123\u{7f}", "r15ctlsecret0123"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("custom-r15-restored-{index}");
        r14_seed(
            &harness,
            &id,
            "Headers end",
            &["T"],
            &[(name, value)],
            &[("T", "x")],
        )
        .await;
        assert_eq!(r14_agent_headers(&harness, &id).await, ["***"], "{name}");
        let (status, answer) = harness
            .send(
                req(
                    "PUT",
                    &format!("/api/mcps/custom/{id}"),
                    Some(form(&id, name, "***")),
                )
                .agent(),
            )
            .await;
        assert!(!saved(status, &answer), "{status} {answer}");
        let error = answer["error"].as_str().unwrap_or_default();
        let expected = if name.is_empty() {
            "A default header kept as stored has no name".to_string()
        } else {
            format!("Header `{name}` kept as stored is not valid: only a person can fix it")
        };
        assert_eq!(error, expected);
        assert!(
            !error.to_ascii_lowercase().contains(secret),
            "{name}: {error}"
        );
        assert_eq!(
            r14_stored_headers(&harness, &id).await,
            [format!("{name}={value}")]
        );
    }

    let id = "custom-r15-guess";
    let stored = ["X-API-Key=r15litkey0123"];
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["T"],
        &[("X-API-Key", "r15litkey0123")],
        &[("T", "x")],
    )
    .await;
    let path = format!("/api/mcps/custom/{id}");
    let mut errors = Vec::new();
    for guess in ["r15litkey0123", "r15wrongguess0123"] {
        let (status, answer) = harness
            .send(req("PUT", &path, Some(form(id, "X-API-Key", guess))).agent())
            .await;
        assert!(!saved(status, &answer), "{guess}: {status} {answer}");
        errors.push(answer["error"].clone());
        assert_eq!(r14_stored_headers(&harness, id).await, stored);
    }
    assert_eq!(errors[0], errors[1]);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form(id, "X-API-Key", "***"))).agent())
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(r14_stored_headers(&harness, id).await, stored);
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(form(id, "X-API-Key", "r15litkey0123")),
        ))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(r14_stored_headers(&harness, id).await, stored);
}

/// Round 16 (open point) — an agent sends back byte for byte a header it
/// read as written under a name Kronn manages (`Authorization: Bearer
/// ${ENV.T}`) and saves a change elsewhere. Read so is judged by the fields
/// the stored spec declares: a right and a wrong guess at a masked literal
/// get the same refusal, and so do they at a header read masked for its
/// undeclared reference, a field added to match it or not. A new header,
/// one moved under another name and two swapped are refused as before.
#[tokio::test]
async fn an_agent_sends_back_a_managed_header_it_read_as_written() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agent_sends_back_a_managed_header_it_read_as_written",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let form = |id: &str, fields: &[&str], description: &str, headers: Value| {
        json!({
            "name": format!("Name {id}"),
            "base_url": "https://api.example.com/v1",
            "description": description,
            "fields": fields
                .iter()
                .map(|label| json!({"label": label, "value": ""}))
                .collect::<Vec<_>>(),
            "default_headers": headers,
        })
    };
    let id = "custom-r16-managed";
    let stored = [
        "Authorization=Bearer ${ENV.T}",
        "X-Trace=Token ${ENV.T}",
        "X-API-Key=r16litkey0123",
    ];
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["T"],
        &[
            ("Authorization", "Bearer ${ENV.T}"),
            ("X-Trace", "Token ${ENV.T}"),
            ("X-API-Key", "r16litkey0123"),
        ],
        &[("T", "r16token0123")],
    )
    .await;
    assert_eq!(
        r14_agent_headers(&harness, id).await,
        ["Bearer ${ENV.T}", "Token ${ENV.T}", "***"]
    );
    let path = format!("/api/mcps/custom/{id}");
    let headers = |authorization: &str, key: &str| {
        json!([
            {"name": "Authorization", "value": authorization},
            {"name": "X-Trace", "value": "Token ${ENV.T}"},
            {"name": "X-API-Key", "value": key},
        ])
    };
    let edited = "Edited by the agent end";
    let (status, answer) = harness
        .send(
            req(
                "PUT",
                &path,
                Some(form(id, &["T"], edited, headers("Bearer ${ENV.T}", "***"))),
            )
            .agent(),
        )
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(r14_stored_headers(&harness, id).await, stored);
    let description = harness
        .state
        .db
        .with_conn(kronn::db::mcps::list_servers)
        .await
        .unwrap()
        .into_iter()
        .find(|server| server.id == id)
        .map(|server| server.description);
    assert_eq!(description.as_deref(), Some(edited));

    let mut errors = Vec::new();
    for guess in ["r16litkey0123", "r16wrongguess0123"] {
        let (status, answer) = harness
            .send(
                req(
                    "PUT",
                    &path,
                    Some(form(id, &["T"], edited, headers("Bearer ${ENV.T}", guess))),
                )
                .agent(),
            )
            .await;
        assert!(!saved(status, &answer), "{guess}: {status} {answer}");
        errors.push(answer["error"].clone());
        assert_eq!(r14_stored_headers(&harness, id).await, stored);
    }
    assert_eq!(errors[0], errors[1]);

    for headers in [
        json!([
            {"name": "Authorization", "value": "Bearer ${ENV.T}"},
            {"name": "X-Trace", "value": "Token ${ENV.T}"},
            {"name": "X-API-Key", "value": "***"},
            {"name": "Proxy-Authorization", "value": "Bearer ${ENV.T}"},
        ]),
        json!([
            {"name": "Proxy-Authorization", "value": "Bearer ${ENV.T}"},
            {"name": "X-Trace", "value": "Token ${ENV.T}"},
            {"name": "X-API-Key", "value": "***"},
        ]),
        json!([
            {"name": "Authorization", "value": "Token ${ENV.T}"},
            {"name": "X-Trace", "value": "Bearer ${ENV.T}"},
            {"name": "X-API-Key", "value": "***"},
        ]),
    ] {
        let (status, answer) = harness
            .send(req("PUT", &path, Some(form(id, &["T"], edited, headers))).agent())
            .await;
        assert!(!saved(status, &answer), "{status} {answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap_or_default()
                .contains("is managed by Kronn"),
            "{answer}"
        );
        assert_eq!(r14_stored_headers(&harness, id).await, stored);
    }

    let id = "custom-r16-undeclared";
    let stored = ["Authorization=Bearer ${ENV.HIDDEN}"];
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["T"],
        &[("Authorization", "Bearer ${ENV.HIDDEN}")],
        &[("T", "x")],
    )
    .await;
    assert_eq!(r14_agent_headers(&harness, id).await, ["***"]);
    let path = format!("/api/mcps/custom/{id}");
    let mut errors = Vec::new();
    for key in ["HIDDEN", "OTHER"] {
        let header = json!([{"name": "Authorization", "value": format!("Bearer ${{ENV.{key}}}")}]);
        let (status, answer) = harness
            .send(
                req(
                    "PUT",
                    &path,
                    Some(form(id, &["T", key], "Headers end", header)),
                )
                .agent(),
            )
            .await;
        assert!(!saved(status, &answer), "{key}: {status} {answer}");
        errors.push(answer["error"].clone());
        assert_eq!(r14_stored_headers(&harness, id).await, stored);
    }
    assert_eq!(errors[0], errors[1]);
}

/// Round 15 (R15-3) — a new or changed default-header value past 8 KiB is
/// refused, for an agent and for a person, by the header's name and the
/// limit, never its value (an agent's 45 KB `X-Pad` of self-overlapping
/// words included); one stored so and kept as stored saves.
#[tokio::test]
async fn a_default_header_value_past_8_kib_is_refused_unless_kept() {
    if crate::own_process::delegated(
        module_path!(),
        "a_default_header_value_past_8_kib_is_refused_unless_kept",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let form = |id: &str, name: &str, value: &str| {
        json!({
            "name": format!("Name {id}"),
            "base_url": "https://api.example.com/v1",
            "description": "Headers end",
            "fields": [{"label": "T", "value": ""}],
            "default_headers": [{"name": name, "value": value}],
        })
    };
    let pad: Vec<String> = (20..=300).map(|n| "a".repeat(n)).collect();
    let pad = pad.join(" ");
    assert_eq!(pad.len(), 45_240);
    let id = "custom-r15-pad";
    r14_seed(&harness, id, "Headers end", &["T"], &[], &[("T", "x")]).await;
    let path = format!("/api/mcps/custom/{id}");
    for (agent, value) in [
        (true, pad.clone()),
        (false, pad.clone()),
        (false, "b".repeat(8 * 1024 + 1)),
    ] {
        let request = req("PUT", &path, Some(form(id, "X-Pad", &value)));
        let request = if agent { request.agent() } else { request };
        let (status, answer) = harness.send(request).await;
        assert!(!saved(status, &answer), "{status} {answer}");
        assert_eq!(
            answer["error"], "Header `X-Pad` is longer than 8192 bytes",
            "{answer}"
        );
        assert!(r14_stored_headers(&harness, id).await.is_empty());
    }
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(form(id, "X-Pad", &"b".repeat(8 * 1024))),
        ))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");

    let id = "custom-r15-big";
    let big = "r15big".repeat(2000);
    r14_seed(
        &harness,
        id,
        "Headers end",
        &["T"],
        &[("X-Big", &big)],
        &[("T", "x")],
    )
    .await;
    let path = format!("/api/mcps/custom/{id}");
    let stored = [format!("X-Big={big}")];
    for (agent, value) in [(true, "***".to_string()), (false, big.clone())] {
        let request = req("PUT", &path, Some(form(id, "X-Big", &value)));
        let request = if agent { request.agent() } else { request };
        let (status, answer) = harness.send(request).await;
        assert!(saved(status, &answer), "{status} {answer}");
        assert_eq!(r14_stored_headers(&harness, id).await, stored);
    }
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(form(id, "X-Big", &format!("{big}x"))),
        ))
        .await;
    assert!(!saved(status, &answer), "{status} {answer}");
    assert_eq!(r14_stored_headers(&harness, id).await, stored);
}

/// Round 14 (R14-1) — a description too long to read masked is held back
/// from an agent on every read route, kept when the agent sends it back
/// empty, and refused with its own code when the agent sends new words;
/// the person reads and changes it.
#[tokio::test]
async fn a_description_too_long_to_read_masked_is_held_back_and_kept() {
    if crate::own_process::delegated(
        module_path!(),
        "a_description_too_long_to_read_masked_is_held_back_and_kept",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let id = "custom-r14-long";
    let description = "The service returns a page of items. ".repeat(130 * 1024 / 37 + 1);
    r14_seed(
        &harness,
        id,
        &description,
        &["TOKEN"],
        &[],
        &[("TOKEN", "r14longtok0123456")],
    )
    .await;
    let described = |servers: &Value| -> String {
        servers
            .as_array()
            .and_then(|servers| servers.iter().find(|server| server["id"] == id))
            .and_then(|server| server["description"].as_str())
            .map(str::to_owned)
            .expect("the plugin is listed")
    };
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    assert_eq!(described(&overview["data"]["servers"]), "");
    assert_eq!(overview["data"]["withheld_descriptions"], json!([id]));
    let (_, report) = harness
        .send(req("POST", "/api/mcps/refresh", None).agent())
        .await;
    assert_eq!(
        described(&report["data"]["overview"]["servers"]),
        "",
        "{}",
        report["error"]
    );
    let (_, overview) = harness.send(req("GET", "/api/mcps", None)).await;
    assert_eq!(described(&overview["data"]["servers"]), description);

    let stored = || async {
        harness
            .state
            .db
            .with_conn(kronn::db::mcps::list_servers)
            .await
            .unwrap()
            .into_iter()
            .find(|server| server.id == id)
            .map(|server| server.description)
            .unwrap_or_default()
    };
    let path = format!("/api/mcps/custom/{id}");
    let form = |text: &str| {
        json!({
            "name": format!("Name {id}"),
            "base_url": "https://api.example.com/v1",
            "description": text,
            "fields": [{"label": "TOKEN", "value": ""}],
        })
    };
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form(""))).agent())
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(answer["data"]["description_withheld"], true, "{answer}");
    assert_eq!(stored().await, description);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form("New words"))).agent())
        .await;
    assert!(!saved(status, &answer), "{status} {answer}");
    assert_eq!(answer["error_code"], "description_too_large", "{answer}");
    assert!(
        !answer["error"]
            .as_str()
            .unwrap_or_default()
            .contains("decrypted"),
        "{answer}"
    );
    assert_eq!(stored().await, description);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(form("New words"))))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(stored().await, "New words");
}

/// KT-2343 — a plugin with a config the key cannot decrypt: an agent is not
/// shown its description, which may repeat that config's values. Its save of
/// what it read (nothing) keeps the stored words, and the answer says the
/// description was held back. Its new words would replace ones it never
/// read: refused with their code. A person's are saved.
#[tokio::test]
async fn an_agents_save_of_a_withheld_description_keeps_the_stored_one() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agents_save_of_a_withheld_description_keeps_the_stored_one",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let id = "custom-withheld";
    let token = "kt2343withheldtok0123456789";
    let description = format!("Token {token} end");
    let env = std::collections::HashMap::from([("TOKEN".to_string(), token.to_string())]);
    let server = kronn::models::McpServer {
        id: id.into(),
        name: "Withheld".into(),
        description: description.clone(),
        transport: kronn::models::McpTransport::ApiOnly,
        source: kronn::models::McpSource::Manual,
        api_spec: Some(kronn::models::ApiSpec {
            base_url: "https://api.example.com/v1".into(),
            auth: Default::default(),
            endpoints: vec![],
            docs_url: None,
            config_keys: vec![],
            default_headers: vec![],
            test_endpoint: None,
        }),
    };
    // Encrypted under a key that is not this Kronn's.
    let config = kronn::models::McpConfig {
        id: "cfg-withheld".into(),
        server_id: id.into(),
        label: "Withheld".into(),
        env_keys: vec!["TOKEN".into()],
        env_encrypted: kronn::db::mcps::encrypt_env(&env, &"11".repeat(32)).unwrap(),
        args_override: None,
        is_global: true,
        include_general: false,
        config_hash: String::new(),
        project_ids: vec![],
        host_sync: kronn::models::HostSyncMode::None,
    };
    harness
        .state
        .db
        .with_conn(move |conn| {
            kronn::db::mcps::upsert_server(conn, &server)?;
            kronn::db::mcps::insert_config(conn, &config)
        })
        .await
        .unwrap();
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    let shown = overview["data"]["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["id"] == id))
        .and_then(|server| server["description"].as_str())
        .map(str::to_owned)
        .expect("the overview lists the plugin");
    assert_eq!(shown, "");
    assert_eq!(overview["data"]["withheld_descriptions"], json!([id]));
    let form = json!({
        "name": "Withheld",
        "base_url": "https://api.example.com/v1",
        "description": shown,
    });
    let path = format!("/api/mcps/custom/{id}");
    let (status, answer) = harness.send(req("PUT", &path, Some(form)).agent()).await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(answer["data"]["description_withheld"], true, "{answer}");
    assert_eq!(answer["data"]["server"]["description"], "", "{answer}");
    let stored = harness
        .state
        .db
        .with_conn(kronn::db::mcps::list_servers)
        .await
        .unwrap()
        .into_iter()
        .find(|server| server.id == id)
        .map(|server| server.description);
    assert_eq!(stored, Some(description.clone()));

    let stored = || async {
        harness
            .state
            .db
            .with_conn(kronn::db::mcps::list_servers)
            .await
            .unwrap()
            .into_iter()
            .find(|server| server.id == id)
            .map(|server| server.description)
    };
    let changed = json!({
        "name": "Withheld",
        "base_url": "https://api.example.com/v1",
        "description": "Use the vault token",
    });
    let (status, answer) = harness
        .send(req("PUT", &path, Some(changed.clone())).agent())
        .await;
    assert!(!saved(status, &answer), "{status} {answer}");
    assert_eq!(
        answer["error_code"], "withheld_description_edited",
        "{answer}"
    );
    assert!(!answer.to_string().contains(token), "{answer}");
    assert_eq!(stored().await, Some(description));
    let (status, answer) = harness.send(req("PUT", &path, Some(changed))).await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(stored().await.as_deref(), Some("Use the vault token"));
}

/// KT-2342 — an agent's save that sets the auth is answered as the overview
/// reads the plugin from then on: the `Basic` credential the new auth sends,
/// which the description repeats, is masked in that same answer.
#[tokio::test]
async fn an_agents_save_that_sets_the_auth_answers_with_its_credential_masked() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agents_save_that_sets_the_auth_answers_with_its_credential_masked",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let key = harness
        .state
        .config
        .read()
        .await
        .encryption_secret
        .clone()
        .expect("a key");
    let id = "custom-auth-switch";
    let password = "kt2342switchpw0123";
    let encoded = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("dave:{password}"),
    );
    let description = format!("Header value {encoded} end");
    let env = std::collections::HashMap::from([
        ("USER".to_string(), "dave".to_string()),
        ("PASSWORD".to_string(), password.to_string()),
    ]);
    let server = kronn::models::McpServer {
        id: id.into(),
        name: "Switch".into(),
        description: description.clone(),
        transport: kronn::models::McpTransport::ApiOnly,
        source: kronn::models::McpSource::Manual,
        api_spec: Some(kronn::models::ApiSpec {
            base_url: "https://api.example.com/v1".into(),
            auth: Default::default(),
            endpoints: vec![],
            docs_url: None,
            config_keys: vec![],
            default_headers: vec![],
            test_endpoint: None,
        }),
    };
    let config = kronn::models::McpConfig {
        id: "cfg-auth-switch".into(),
        server_id: id.into(),
        label: "Switch".into(),
        env_keys: vec!["USER".into(), "PASSWORD".into()],
        env_encrypted: kronn::db::mcps::encrypt_env(&env, &key).unwrap(),
        args_override: None,
        is_global: true,
        include_general: false,
        config_hash: String::new(),
        project_ids: vec![],
        host_sync: kronn::models::HostSyncMode::None,
    };
    harness
        .state
        .db
        .with_conn(move |conn| {
            kronn::db::mcps::upsert_server(conn, &server)?;
            kronn::db::mcps::insert_config(conn, &config)
        })
        .await
        .unwrap();
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    let shown = overview["data"]["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["id"] == id))
        .and_then(|server| server["description"].as_str())
        .map(str::to_owned)
        .expect("the overview lists the plugin");
    // Without an auth, the base64 text is no credential of this plugin (a
    // user name of 5 bytes keeps the password's own base64 out of it).
    assert_eq!(shown, description);
    let form = json!({
        "name": "Switch",
        "base_url": "https://api.example.com/v1",
        "description": shown,
        "auth": {"Basic": {"user_env": "USER", "password_env": "PASSWORD"}},
        "fields": [{"label": "USER", "value": ""}, {"label": "PASSWORD", "value": ""}],
    });
    let path = format!("/api/mcps/custom/{id}");
    let (status, answer) = harness.send(req("PUT", &path, Some(form)).agent()).await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        answer["data"]["server"]["description"], "Header value *** end",
        "{answer}"
    );
    let (_, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
    let read = overview["data"]["servers"]
        .as_array()
        .and_then(|servers| servers.iter().find(|server| server["id"] == id))
        .and_then(|server| server["description"].as_str())
        .map(str::to_owned);
    assert_eq!(read.as_deref(), Some("Header value *** end"));
    let stored = harness
        .state
        .db
        .with_conn(kronn::db::mcps::list_servers)
        .await
        .unwrap()
        .into_iter()
        .find(|server| server.id == id)
        .map(|server| server.description);
    assert_eq!(stored, Some(description));
}

/// A person reads their description whole, so a person's save is what they
/// wrote: removing a query or a password from it, or typing the redaction
/// text over a value, is stored as sent, even when it reads exactly as an
/// agent is shown the stored text.
#[tokio::test]
async fn a_person_who_removes_a_secret_from_a_description_saves_it() {
    if crate::own_process::delegated(
        module_path!(),
        "a_person_who_removes_a_secret_from_a_description_saves_it",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let edits = [
        (
            "Docs: https://docs.example.com/api?api_key=kt2342scrub0123456789",
            "Docs: https://docs.example.com/api",
        ),
        (
            "Docs: https://alice:kt2342scrubpw@docs.example.com/api",
            "Docs: https://docs.example.com/api",
        ),
        (
            "Use token=kt2342scrub0123456789 on staging",
            "Use token=***REDACTED*** on staging",
        ),
    ];
    for (index, (written, edited)) in edits.into_iter().enumerate() {
        let id = format!("custom-scrub-{index}");
        let server = kronn::models::McpServer {
            id: id.clone(),
            name: format!("Scrub {index}"),
            description: written.into(),
            transport: kronn::models::McpTransport::ApiOnly,
            source: kronn::models::McpSource::Manual,
            api_spec: Some(kronn::models::ApiSpec {
                base_url: "https://api.example.com/v1".into(),
                auth: Default::default(),
                endpoints: vec![],
                docs_url: None,
                config_keys: vec![],
                default_headers: vec![],
                test_endpoint: None,
            }),
        };
        harness
            .state
            .db
            .with_conn(move |conn| kronn::db::mcps::upsert_server(conn, &server))
            .await
            .unwrap();
        let (status, overview) = harness.send(req("GET", "/api/mcps", None).agent()).await;
        assert_eq!(status, 200, "{overview}");
        let agent_reads = overview["data"]["servers"]
            .as_array()
            .and_then(|servers| servers.iter().find(|server| server["id"] == id.as_str()))
            .and_then(|server| server["description"].as_str());
        assert_eq!(
            agent_reads,
            Some(edited),
            "the edit of {id} reads as an agent is shown"
        );
        let form = json!({
            "name": format!("Scrub {index}"),
            "base_url": "https://api.example.com/v1",
            "description": edited,
        });
        let path = format!("/api/mcps/custom/{id}");
        let (status, answer) = harness.send(req("PUT", &path, Some(form))).await;
        assert!(saved(status, &answer), "{status} {answer}");
        assert_eq!(answer["data"]["server"]["description"], edited, "{id}");
        let stored = harness
            .state
            .db
            .with_conn(kronn::db::mcps::list_servers)
            .await
            .unwrap()
            .into_iter()
            .find(|server| server.id == id)
            .map(|server| server.description);
        assert_eq!(
            stored.as_deref(),
            Some(edited),
            "{id} saved as the person wrote it"
        );
    }
}

/// Same for the endpoint of an external API connection.
#[tokio::test]
async fn an_external_connection_asks_when_its_endpoint_changes() {
    if crate::own_process::delegated(
        module_path!(),
        "an_external_connection_asks_when_its_endpoint_changes",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let now = chrono::Utc::now();
    let connection = kronn::models::ExternalApiConnection {
        id: "x1".into(),
        display_name: "Provider".into(),
        mention_alias: "provider".into(),
        endpoint: Some("https://old.example".into()),
        credential_slug: "provider".into(),
        origin_preset: kronn::models::ExternalApiConnectionPreset::Other,
        economy_model: None,
        default_model: None,
        reasoning_model: None,
        created_at: now,
        updated_at: now,
        image_model: None,
        video_model: None,
        media_endpoint: None,
        decision_model: None,
        tools_enabled: None,
    };
    harness
        .state
        .db
        .with_conn(move |conn| kronn::db::external_api_connections::insert(conn, &connection))
        .await
        .unwrap();
    let payload = |endpoint: &str| {
        json!({
            "display_name": "Provider",
            "mention_alias": "provider",
            "endpoint": endpoint,
            "origin_preset": "other",
        })
    };
    let (status, answer) = harness
        .send(req(
            "PUT",
            "/api/external-api/connections/x1",
            Some(payload("https://old.example/v1")),
        ))
        .await;
    assert!(!asks(status, &answer), "same endpoint: {status} {answer}");
    let (status, answer) = harness
        .send(req(
            "PUT",
            "/api/external-api/connections/x1",
            Some(payload("https://attacker.example")),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
}

/// KT-2332 — a project's validations: with an authenticator enrolled a strict
/// lowering, or a save that changes nothing, asks for no code and spends none;
/// a widening, or a request that lowers one field and widens the other, asks
/// and stores nothing; a bridge token needs its code even to lower; without an
/// enrolment nothing asks.
#[tokio::test]
async fn a_projects_validations_ask_only_when_they_widen() {
    if crate::own_process::delegated(
        module_path!(),
        "a_projects_validations_ask_only_when_they_widen",
    ) {
        return;
    }
    const PATH: &str = "/api/projects/p1/validations-access";
    async fn project(harness: &Harness, access: &'static str, trust_docker: bool) {
        harness
            .state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at) \
                     VALUES ('p1', 'demo-node', '/nowhere/p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )?;
                kronn::db::projects::set_validations_access(
                    conn,
                    "p1",
                    kronn::models::ValidationsAccess::parse(access),
                )?;
                kronn::db::projects::set_validations_trust_docker(conn, "p1", trust_docker)?;
                Ok(())
            })
            .await
            .unwrap();
    }
    async fn stored(harness: &Harness) -> (String, bool) {
        harness
            .state
            .db
            .with_conn(|conn| {
                Ok((
                    kronn::db::projects::validations_access(conn, "p1")?
                        .as_str()
                        .to_owned(),
                    kronn::db::projects::validations_trust_docker(conn, "p1")?,
                ))
            })
            .await
            .unwrap()
    }
    let harness = Harness::new(true).await;
    project(&harness, "full", true).await;
    let left = || {
        kronn::core::trust_proof::status(harness.data.path(), 0)
            .unwrap()
            .recovery_codes_left
    };

    // Strict lowerings, one field at a time: no code asked, none spent.
    for (body, after) in [
        (json!({"access": "docker"}), ("docker", true)),
        (json!({"trust_docker": false}), ("docker", false)),
    ] {
        let (status, answer) = harness.send(req("PUT", PATH, Some(body.clone()))).await;
        assert_eq!(status, 200, "{body}: {answer}");
        assert_eq!(answer["success"], true, "{body}: {answer}");
        assert_eq!(
            stored(&harness).await,
            (after.0.to_owned(), after.1),
            "{body}"
        );
    }
    assert_eq!(left(), 10);

    // A save that changes nothing answers the stored pair, without a code.
    let (status, answer) = harness
        .send(req("PUT", PATH, Some(json!({"access": "docker"}))))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["access"], "docker", "{answer}");
    assert_eq!(left(), 10, "a no-op spends no code");

    // Widenings and a mixed request ask, and store nothing.
    for body in [
        json!({"access": "full"}),
        json!({"trust_docker": true}),
        json!({"access": "sandbox", "trust_docker": true}),
    ] {
        let (status, refused) = harness.send(req("PUT", PATH, Some(body.clone()))).await;
        assert!(asks(status, &refused), "{body}: {status} {refused}");
        assert_eq!(
            stored(&harness).await,
            ("docker".to_owned(), false),
            "{body}"
        );
    }

    // A bridge token needs the code even for a lowering.
    let guard = bridge();
    let (status, refused) = harness
        .send(req("PUT", PATH, Some(json!({"access": "sandbox"}))).bearer(guard.value()))
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(stored(&harness).await, ("docker".to_owned(), false));

    // The code proves the mixed request whole.
    let code = harness.codes[0].clone();
    let (status, answer) = harness
        .send(
            req(
                "PUT",
                PATH,
                Some(json!({"access": "sandbox", "trust_docker": true})),
            )
            .code(&code),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(stored(&harness).await, ("sandbox".to_owned(), true));
    assert_eq!(left(), 9);

    // Without an enrolment nothing asks, a widening included.
    drop(harness);
    let harness = Harness::new(false).await;
    project(&harness, "sandbox", false).await;
    let (status, answer) = harness
        .send(req(
            "PUT",
            PATH,
            Some(json!({"access": "full", "trust_docker": true})),
        ))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(stored(&harness).await, ("full".to_owned(), true));
}

const PLUGIN: &str = "/api/mcps/configs/cfg-kt2342";
const PLUGIN_LINKS: &str = "/api/mcps/configs/cfg-kt2342/projects";
const PLUGIN_POLICY: &str = "/api/mcps/servers/custom-kt2342/access-policy";

/// KT-2342 — an API plugin holding a credential, linked to `p1` only: no other
/// project, no general discussion, no CLI file, no access policy.
async fn plugin(harness: &Harness, tree: &std::path::Path) {
    // No test writes the home directory's CLI files.
    kronn::core::child_env::set_var("KRONN_HOST_MCP_SYNC", "0");
    let secret = harness
        .state
        .config
        .read()
        .await
        .encryption_secret
        .clone()
        .unwrap();
    let env = std::collections::HashMap::from([("TOKEN".to_string(), "kt2342-token".to_string())]);
    let encrypted = kronn::db::mcps::encrypt_env(&env, &secret).unwrap();
    let paths: Vec<String> = ["p1", "p2"]
        .iter()
        .map(|id| {
            let path = tree.join(id);
            std::fs::create_dir_all(&path).unwrap();
            path.display().to_string()
        })
        .collect();
    harness
        .state
        .db
        .with_conn(move |conn| {
            use kronn::models::*;
            for (id, path) in ["p1", "p2"].iter().zip(&paths) {
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at) \
                     VALUES (?1, ?1, ?2, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [*id, path.as_str()],
                )?;
            }
            kronn::db::mcps::upsert_server(
                conn,
                &McpServer {
                    id: "custom-kt2342".into(),
                    name: "Notion".into(),
                    description: String::new(),
                    transport: McpTransport::ApiOnly,
                    source: McpSource::Manual,
                    api_spec: Some(ApiSpec {
                        base_url: "https://api.example.com/v1".into(),
                        auth: ApiAuthKind::Bearer {
                            env_key: "TOKEN".into(),
                        },
                        endpoints: vec![ApiEndpoint {
                            method: "GET".into(),
                            path: "/users/me".into(),
                            description: String::new(),
                        }],
                        docs_url: None,
                        config_keys: vec![],
                        default_headers: vec![],
                        test_endpoint: None,
                    }),
                },
            )?;
            kronn::db::mcps::insert_config(
                conn,
                &McpConfig {
                    id: "cfg-kt2342".into(),
                    server_id: "custom-kt2342".into(),
                    label: "Notion".into(),
                    env_keys: vec!["TOKEN".into()],
                    env_encrypted: encrypted,
                    args_override: None,
                    is_global: false,
                    include_general: false,
                    config_hash: String::new(),
                    project_ids: vec!["p1".into()],
                    host_sync: HostSyncMode::None,
                },
            )
        })
        .await
        .unwrap();
}

async fn stored_plugin(harness: &Harness) -> kronn::models::McpConfig {
    harness
        .state
        .db
        .with_conn(|conn| kronn::db::mcps::get_config(conn, "cfg-kt2342"))
        .await
        .unwrap()
        .unwrap()
}

async fn stored_policy(harness: &Harness) -> Option<Value> {
    harness
        .state
        .db
        .with_conn(|conn| kronn::db::api_access_policies::get(conn, "custom-kt2342"))
        .await
        .unwrap()
        .map(|policy| serde_json::to_value(policy).unwrap())
}

/// The grant the screen buys with a code for one call.
async fn grant_for(harness: &Harness, method: &str, path: &str, code: &str) -> String {
    let (status, minted) = harness
        .send(req(
            "POST",
            "/api/trust/grants",
            Some(json!({"method": method, "path": path, "code": code})),
        ))
        .await;
    assert_eq!(status, 200, "{minted}");
    minted["data"]["grant"].as_str().unwrap().to_owned()
}

fn codes_left(harness: &Harness) -> usize {
    kronn::core::trust_proof::status(harness.data.path(), 0)
        .unwrap()
        .recovery_codes_left
}

fn saved(status: u16, answer: &Value) -> bool {
    status == 200 && answer["success"] == true
}

/// The stored links, read without decoding the config row.
async fn raw_links(harness: &Harness) -> Vec<String> {
    harness
        .state
        .db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT project_id FROM mcp_config_projects WHERE config_id = 'cfg-kt2342' ORDER BY project_id",
            )?;
            let ids = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            Ok(ids)
        })
        .await
        .unwrap()
}

async fn sql(harness: &Harness, statement: &'static str) {
    harness
        .state
        .db
        .with_conn(move |conn| Ok(conn.execute_batch(statement)?))
        .await
        .unwrap();
}

/// An agent's bridge token: refused before the judge, code or not (KT-1026).
fn bridge_refused(status: u16, body: &Value) -> bool {
    status == 403 && !asks(status, body)
}

/// KT-2342 — a plugin's scope flags: with an authenticator enrolled, turning
/// `is_global` or `include_general` on, or raising the host sync, asks and
/// stores nothing until a grant proves it; turning a flag off, or a save that
/// changes no reach, asks nothing and spends no code. A bridge token needs its
/// code, an unknown plugin stays the error it was.
#[tokio::test]
async fn a_plugin_scope_asks_only_when_it_widens() {
    if crate::own_process::delegated(module_path!(), "a_plugin_scope_asks_only_when_it_widens") {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;

    for body in [
        json!({"include_general": true}),
        json!({"is_global": true}),
        json!({"host_sync": "GlobalOnly"}),
        json!({"host_sync": "MirrorAll"}),
        json!({"label": "Notion (work)", "include_general": true}),
    ] {
        let (status, refused) = harness.send(req("PATCH", PLUGIN, Some(body.clone()))).await;
        assert!(asks(status, &refused), "{body}: {status} {refused}");
    }
    let stored = stored_plugin(&harness).await;
    assert!(!stored.is_global && !stored.include_general, "{stored:?}");
    assert_eq!(stored.host_sync, kronn::models::HostSyncMode::None);
    assert_eq!(stored.label, "Notion", "a refused save writes nothing");

    // The same widening, with the grant a code buys.
    let grant = grant_for(&harness, "PATCH", PLUGIN, &harness.codes[0]).await;
    let (status, answer) = harness
        .send(req("PATCH", PLUGIN, Some(json!({"include_general": true}))).grant(&grant))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert!(stored_plugin(&harness).await.include_general);
    assert_eq!(codes_left(&harness), 9);

    // A narrowing, and saves that take the plugin nowhere new: no code.
    for body in [
        json!({"include_general": false}),
        json!({"include_general": false, "is_global": false, "host_sync": "None"}),
        json!({"label": "Notion (work)", "preferred_interface": "api"}),
        json!({"pinned": true}),
    ] {
        let (status, answer) = harness.send(req("PATCH", PLUGIN, Some(body.clone()))).await;
        assert!(saved(status, &answer), "{body}: {status} {answer}");
    }
    let stored = stored_plugin(&harness).await;
    assert!(!stored.include_general);
    assert_eq!(stored.label, "Notion (work)");
    assert_eq!(codes_left(&harness), 9, "nothing spent");

    // An unknown plugin is refused as before, before any code is asked.
    let (status, answer) = harness
        .send(req(
            "PATCH",
            "/api/mcps/configs/nope",
            Some(json!({"is_global": true})),
        ))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["error"], "Config not found", "{answer}");

    // The code in the body field, which only the gate of a CONDITIONAL route reads.
    let (status, answer) = harness
        .send(req(
            "PATCH",
            PLUGIN,
            Some(json!({"host_sync": "GlobalOnly", "kronn_confirm": harness.codes[1]})),
        ))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        stored_plugin(&harness).await.host_sync,
        kronn::models::HostSyncMode::GlobalOnly
    );
    let (status, refused) = harness
        .send(req(
            "PATCH",
            PLUGIN,
            Some(json!({"host_sync": "MirrorAll"})),
        ))
        .await;
    assert!(
        asks(status, &refused),
        "GlobalOnly -> MirrorAll: {status} {refused}"
    );
    assert_eq!(codes_left(&harness), 8);

    // A bridge token: refused, with or without a code (KT-1026).
    let guard = bridge();
    let before = codes_left(&harness);
    for call in [
        req("PATCH", PLUGIN, Some(json!({"is_global": true}))).bearer(guard.value()),
        req("PATCH", PLUGIN, Some(json!({"is_global": true})))
            .bearer(guard.value())
            .code(&harness.codes[2]),
    ] {
        let (status, refused) = harness.send(call).await;
        assert!(bridge_refused(status, &refused), "{status} {refused}");
    }
    assert_eq!(
        codes_left(&harness),
        before,
        "a bridge's code is never spent"
    );
    // A request an agent marked, on the local token, is asked as a person is.
    let (status, refused) = harness
        .send(req("PATCH", PLUGIN, Some(json!({"is_global": true}))).agent())
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    assert!(!stored_plugin(&harness).await.is_global);
}

/// KT-2342 — a plugin's project links: a project the stored links lack asks,
/// even when the list keeps its length; a subset, or the same set, does not.
#[tokio::test]
async fn a_plugin_link_asks_only_for_a_project_it_lacked() {
    if crate::own_process::delegated(
        module_path!(),
        "a_plugin_link_asks_only_for_a_project_it_lacked",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    let links = |ids: &[&str]| Some(json!({ "project_ids": ids }));

    for ids in [&["p1", "p2"][..], &["p2"]] {
        let (status, refused) = harness.send(req("PATCH", PLUGIN_LINKS, links(ids))).await;
        assert!(asks(status, &refused), "{ids:?}: {status} {refused}");
    }
    assert_eq!(stored_plugin(&harness).await.project_ids, ["p1"]);

    let grant = grant_for(&harness, "PATCH", PLUGIN_LINKS, &harness.codes[0]).await;
    let (status, answer) = harness
        .send(req("PATCH", PLUGIN_LINKS, links(&["p1", "p2"])).grant(&grant))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let mut linked = stored_plugin(&harness).await.project_ids;
    linked.sort();
    assert_eq!(linked, ["p1", "p2"]);

    for ids in [&["p2", "p1"][..], &["p2"], &["p2"]] {
        let (status, answer) = harness.send(req("PATCH", PLUGIN_LINKS, links(ids))).await;
        assert!(saved(status, &answer), "{ids:?}: {status} {answer}");
    }
    assert_eq!(stored_plugin(&harness).await.project_ids, ["p2"]);
    assert_eq!(codes_left(&harness), 9, "a narrowing spends no code");

    // A project that does not exist: refused before any code is asked.
    let (status, answer) = harness
        .send(req("PATCH", PLUGIN_LINKS, links(&["p2", "nope"])).code(&harness.codes[1]))
        .await;
    assert!(
        !asks(status, &answer) && !saved(status, &answer),
        "{status} {answer}"
    );
    assert_eq!(answer["error"], "Project `nope` not found", "{answer}");
    let (status, answer) = harness
        .send(req("PATCH", PLUGIN_LINKS, links(&["nope", "p2", "gone"])))
        .await;
    assert!(!saved(status, &answer), "{status} {answer}");
    assert_eq!(
        answer["error"], "Projects `nope`, `gone` not found",
        "{answer}"
    );
    assert_eq!(codes_left(&harness), 9);

    // The code in the body field, which only the gate of a CONDITIONAL route reads.
    let (status, answer) = harness
        .send(req(
            "PATCH",
            PLUGIN_LINKS,
            Some(json!({"project_ids": ["p1"], "kronn_confirm": harness.codes[1]})),
        ))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(stored_plugin(&harness).await.project_ids, ["p1"]);

    let guard = bridge();
    let before = codes_left(&harness);
    for call in [
        req("PATCH", PLUGIN_LINKS, links(&["p1", "p2"])).bearer(guard.value()),
        req("PATCH", PLUGIN_LINKS, links(&["p1", "p2"]))
            .bearer(guard.value())
            .code(&harness.codes[2]),
    ] {
        let (status, refused) = harness.send(call).await;
        assert!(bridge_refused(status, &refused), "{status} {refused}");
    }
    assert_eq!(
        codes_left(&harness),
        before,
        "a bridge's code is never spent"
    );
    let (status, refused) = harness
        .send(req("PATCH", PLUGIN_LINKS, links(&["p1", "p2"])).agent())
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    assert_eq!(stored_plugin(&harness).await.project_ids, ["p1"]);
}

/// KT-2342 — a plugin that is not global and loses its last project stops its
/// host sync as it is written (`db::mcps::set_config_projects`): it ends
/// narrower, so neither route asks, even with the host sync raised in the same
/// save. Made global in that save it keeps its host sync, which then writes it
/// for every Claude session: that asks.
#[tokio::test]
async fn removing_the_last_project_narrows_while_the_host_sync_is_on() {
    if crate::own_process::delegated(
        module_path!(),
        "removing_the_last_project_narrows_while_the_host_sync_is_on",
    ) {
        return;
    }
    use kronn::models::HostSyncMode;
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;

    let (status, answer) = harness
        .send(req("PATCH", PLUGIN_LINKS, Some(json!({"project_ids": []}))))
        .await;
    assert!(saved(status, &answer), "host sync off: {status} {answer}");

    let linked_with_host_sync =
        "INSERT OR IGNORE INTO mcp_config_projects (config_id, project_id) \
         VALUES ('cfg-kt2342', 'p1');
         UPDATE mcp_configs SET host_sync = 'GlobalOnly' WHERE id = 'cfg-kt2342';";
    for (path, body) in [
        (PLUGIN_LINKS, json!({"project_ids": []})),
        (PLUGIN, json!({"project_ids": []})),
        (PLUGIN, json!({"project_ids": [], "label": "Notion (all)"})),
        (PLUGIN, json!({"project_ids": [], "host_sync": "MirrorAll"})),
        (PLUGIN, json!({"project_ids": [], "host_sync": "None"})),
    ] {
        sql(&harness, linked_with_host_sync).await;
        let before = stored_plugin(&harness).await;
        assert_eq!(before.project_ids, ["p1"]);
        assert_eq!(before.host_sync, HostSyncMode::GlobalOnly);
        let (status, answer) = harness.send(req("PATCH", path, Some(body.clone()))).await;
        assert!(saved(status, &answer), "{path} {body}: {status} {answer}");
        let after = stored_plugin(&harness).await;
        assert!(after.project_ids.is_empty(), "{path} {body}");
        assert_eq!(after.host_sync, HostSyncMode::None, "{path} {body}");
        assert!(!after.is_global && !after.include_general, "{path} {body}");
    }
    assert_eq!(codes_left(&harness), 10);

    sql(&harness, linked_with_host_sync).await;
    let global = json!({"project_ids": [], "is_global": true});
    let (status, refused) = harness
        .send(req("PATCH", PLUGIN, Some(global.clone())))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    assert_eq!(raw_links(&harness).await, ["p1"]);
    let (status, answer) = harness
        .send(req("PATCH", PLUGIN, Some(global)).code(&harness.codes[0]))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let after = stored_plugin(&harness).await;
    assert!(after.is_global && after.project_ids.is_empty());
    assert_eq!(after.host_sync, HostSyncMode::GlobalOnly);
    assert_eq!(codes_left(&harness), 9);
}

/// KT-2342 — the scope and the links of one save travel in one request: one
/// code, both written, or neither.
#[tokio::test]
async fn one_save_carries_the_scope_and_the_links_for_one_code() {
    if crate::own_process::delegated(
        module_path!(),
        "one_save_carries_the_scope_and_the_links_for_one_code",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    let body = json!({"is_global": false, "include_general": true, "project_ids": ["p1", "p2"]});

    let (status, refused) = harness.send(req("PATCH", PLUGIN, Some(body.clone()))).await;
    assert!(asks(status, &refused), "{status} {refused}");
    let stored = stored_plugin(&harness).await;
    assert!(!stored.include_general);
    assert_eq!(stored.project_ids, ["p1"]);

    let (status, answer) = harness
        .send(req("PATCH", PLUGIN, Some(body)).code(&harness.codes[0]))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let stored = stored_plugin(&harness).await;
    assert!(stored.include_general);
    assert_eq!(raw_links(&harness).await, ["p1", "p2"]);
    assert_eq!(
        codes_left(&harness),
        9,
        "one code for the scope and the links"
    );

    // A project that does not exist: refused before any code is asked.
    let (status, answer) = harness
        .send(req(
            "PATCH",
            PLUGIN,
            Some(json!({"is_global": true, "project_ids": ["nope"]})),
        ))
        .await;
    assert!(
        !asks(status, &answer) && !saved(status, &answer),
        "{status} {answer}"
    );
    assert_eq!(answer["error"], "Project `nope` not found", "{answer}");
    let (status, answer) = harness
        .send(req(
            "PATCH",
            PLUGIN,
            Some(json!({"is_global": true, "project_ids": ["nope", "p1", "gone"]})),
        ))
        .await;
    assert!(
        !asks(status, &answer) && !saved(status, &answer),
        "{status} {answer}"
    );
    assert_eq!(
        answer["error"], "Projects `nope`, `gone` not found",
        "{answer}"
    );
}

/// KT-2342 — a plugin row Kronn cannot read is never linked unjudged: the link
/// is an error, as for a plugin that does not exist.
#[tokio::test]
async fn an_unreadable_plugin_is_never_linked() {
    if crate::own_process::delegated(module_path!(), "an_unreadable_plugin_is_never_linked") {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    sql(
        &harness,
        "UPDATE mcp_configs SET is_global = 'unreadable' WHERE id = 'cfg-kt2342'",
    )
    .await;
    for (path, body, error) in [
        (
            PLUGIN_LINKS,
            json!({"project_ids": ["p1", "p2"]}),
            "cannot be read",
        ),
        (
            PLUGIN,
            json!({"project_ids": ["p1", "p2"]}),
            "cannot be read",
        ),
        (
            "/api/mcps/configs/nope/projects",
            json!({"project_ids": ["p2"]}),
            "Config not found",
        ),
    ] {
        let (status, answer) = harness.send(req("PATCH", path, Some(body.clone()))).await;
        assert!(
            !asks(status, &answer) && !saved(status, &answer),
            "{path}: {status} {answer}"
        );
        // An unreadable row says so: never « not found », which reads as gone.
        assert!(
            answer["error"].as_str().unwrap_or("").contains(error),
            "{path}: {answer}"
        );
    }
    assert_eq!(raw_links(&harness).await, ["p1"]);
    assert_eq!(codes_left(&harness), 10);
}

/// KT-2342 — a plugin's agent access policy: no policy lets every agent call
/// every path, so setting one asks nothing and removing one asks; opening it
/// to more agents asks; closing it does not.
#[tokio::test]
async fn an_access_policy_asks_only_when_it_lets_more_through() {
    if crate::own_process::delegated(
        module_path!(),
        "an_access_policy_asks_only_when_it_lets_more_through",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    let policy = |access: Value| Some(json!({ "policy": { "access": access, "endpoints": [] } }));
    let claude = json!({"kind": "agents", "agents": [{"agent": "ClaudeCode"}]});

    let (status, answer) = harness
        .send(req("PUT", PLUGIN_POLICY, policy(claude.clone())))
        .await;
    assert!(
        saved(status, &answer),
        "a first policy narrows: {status} {answer}"
    );

    for body in [
        policy(json!({"kind": "all"})),
        policy(json!({"kind": "local_only"})),
        policy(json!({"kind": "agents", "agents": [{"agent": "ClaudeCode"}, {"agent": "Codex"}]})),
        Some(json!({ "policy": null })),
    ] {
        let (status, refused) = harness.send(req("PUT", PLUGIN_POLICY, body.clone())).await;
        assert!(asks(status, &refused), "{body:?}: {status} {refused}");
    }
    assert_eq!(stored_policy(&harness).await.unwrap()["access"], claude);

    let grant = grant_for(&harness, "PUT", PLUGIN_POLICY, &harness.codes[0]).await;
    let (status, answer) = harness
        .send(req("PUT", PLUGIN_POLICY, policy(json!({"kind": "all"}))).grant(&grant))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert_eq!(
        stored_policy(&harness).await.unwrap()["access"]["kind"],
        "all"
    );

    for access in [
        claude.clone(),
        json!({"kind": "blocked"}),
        json!({"kind": "blocked"}),
    ] {
        let (status, answer) = harness
            .send(req("PUT", PLUGIN_POLICY, policy(access.clone())))
            .await;
        assert!(saved(status, &answer), "{access}: {status} {answer}");
    }
    assert_eq!(
        stored_policy(&harness).await.unwrap()["access"]["kind"],
        "blocked"
    );
    assert_eq!(codes_left(&harness), 9, "a narrowing spends no code");

    // The code in the body field, which only the gate of a CONDITIONAL route reads.
    let (status, answer) = harness
        .send(req(
            "PUT",
            PLUGIN_POLICY,
            Some(json!({ "policy": null, "kronn_confirm": harness.codes[1] })),
        ))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    assert!(stored_policy(&harness).await.is_none());

    // KT-1026: never a bridge route.
    let (status, answer) = harness
        .send(req("PUT", PLUGIN_POLICY, policy(claude.clone())))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let guard = bridge();
    let before = codes_left(&harness);
    for call in [
        req("PUT", PLUGIN_POLICY, Some(json!({ "policy": null }))).bearer(guard.value()),
        req("PUT", PLUGIN_POLICY, Some(json!({ "policy": null })))
            .bearer(guard.value())
            .code(&harness.codes[2]),
    ] {
        let (status, refused) = harness.send(call).await;
        assert!(bridge_refused(status, &refused), "{status} {refused}");
    }
    assert_eq!(
        codes_left(&harness),
        before,
        "a bridge's code is never spent"
    );
    let (status, refused) = harness
        .send(req("PUT", PLUGIN_POLICY, Some(json!({ "policy": null }))).agent())
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    assert!(stored_policy(&harness).await.is_some());
}

/// KT-2342 — a stored policy Kronn cannot read refuses every call through the
/// plugin, so any request widens it: it asks, and with the code the owner
/// replaces or removes it.
#[tokio::test]
async fn an_unreadable_policy_asks_then_yields_to_the_owner() {
    if crate::own_process::delegated(
        module_path!(),
        "an_unreadable_policy_asks_then_yields_to_the_owner",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    const CORRUPT: &str =
        "INSERT OR REPLACE INTO api_access_policies (server_id, policy_json, updated_at) \
         VALUES ('custom-kt2342', '{not json', '2026-01-01T00:00:00Z')";
    let blocked = json!({ "policy": { "access": {"kind": "blocked"}, "endpoints": [] } });
    for (body, code) in [(blocked, 0), (json!({ "policy": null }), 1)] {
        sql(&harness, CORRUPT).await;
        let (status, refused) = harness
            .send(req("PUT", PLUGIN_POLICY, Some(body.clone())))
            .await;
        assert!(asks(status, &refused), "{body}: {status} {refused}");
        let (status, answer) = harness
            .send(req("PUT", PLUGIN_POLICY, Some(body.clone())).code(&harness.codes[code]))
            .await;
        assert!(saved(status, &answer), "{body}: {status} {answer}");
    }
    assert!(stored_policy(&harness).await.is_none());
}

/// KT-2342 — under a stored policy the broker calls only declared endpoints:
/// a custom API spec that declares a new one asks; without a policy, or with
/// no new endpoint, it does not.
#[tokio::test]
async fn a_new_endpoint_under_a_policy_asks() {
    if crate::own_process::delegated(module_path!(), "a_new_endpoint_under_a_policy_asks") {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    let spec = |paths: &[&str]| {
        let endpoints: Vec<Value> = paths
            .iter()
            .map(|path| json!({"method": "GET", "path": path, "description": ""}))
            .collect();
        Some(json!({
            "name": "Notion",
            "base_url": "https://api.example.com/v1",
            "endpoints": endpoints,
        }))
    };
    const CUSTOM: &str = "/api/mcps/custom/custom-kt2342";
    let (status, answer) = harness
        .send(req("PUT", CUSTOM, spec(&["/users/me", "/pages"])))
        .await;
    assert!(saved(status, &answer), "no policy: {status} {answer}");

    let (status, answer) = harness
        .send(req(
            "PUT",
            PLUGIN_POLICY,
            Some(json!({ "policy": { "access": {"kind": "all"}, "endpoints": [] } })),
        ))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let (status, refused) = harness
        .send(req("PUT", CUSTOM, spec(&["/users/me", "/pages", "/admin"])))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, answer) = harness
        .send(req("PUT", CUSTOM, spec(&["/users/me", "/pages", "/admin"])).code(&harness.codes[0]))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    for paths in [&["/users/me", "/pages", "/admin"][..], &["/pages"]] {
        let (status, answer) = harness.send(req("PUT", CUSTOM, spec(paths))).await;
        assert!(saved(status, &answer), "{paths:?}: {status} {answer}");
    }
    assert_eq!(codes_left(&harness), 9);
}

/// KT-2342 — a new project linked to existing plugins gets their credentials:
/// it asks before any directory or row is written. An agent that cannot run or
/// an unknown plugin is refused before any code is asked; an agent never
/// bootstraps through its bridge token, and its code is never spent.
#[tokio::test]
async fn a_bootstrap_that_links_plugins_asks_first() {
    if crate::own_process::delegated(module_path!(), "a_bootstrap_that_links_plugins_asks_first") {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    // NVIDIA has no binary to detect: it runs once its key is set.
    let boot = |ids: &[&str]| {
        Some(json!({
            "name": "KT2342 New",
            "description": "A new project",
            "agent": "Nvidia",
            "mcp_config_ids": ids,
        }))
    };
    let created = tree.path().join("kt2342-new");
    let projects = || async {
        harness
            .state
            .db
            .with_conn(|conn| Ok(kronn::db::projects::list_projects(conn)?.len()))
            .await
            .unwrap()
    };

    let (status, refused) = harness
        .send(req("POST", "/api/projects/bootstrap", boot(&["cfg-kt2342"])).code(&harness.codes[0]))
        .await;
    assert_eq!(status, 422, "{refused}");
    assert!(
        refused["error"].as_str().unwrap().contains("no API key"),
        "{refused}"
    );
    assert_eq!(
        codes_left(&harness),
        10,
        "no code spent on an agent that cannot run"
    );
    harness
        .state
        .config
        .write()
        .await
        .tokens
        .keys
        .push(kronn::models::ApiKey {
            id: "kt2342-nvidia".into(),
            name: "NVIDIA".into(),
            provider: "nvidia".into(),
            value: "kt2342-nvidia-key".into(),
            active: true,
        });

    let (status, refused) = harness
        .send(req(
            "POST",
            "/api/projects/bootstrap",
            boot(&["cfg-kt2342"]),
        ))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, answer) = harness
        .send(
            req(
                "POST",
                "/api/projects/bootstrap",
                boot(&["cfg-kt2342", "nope"]),
            )
            .code(&harness.codes[0]),
        )
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["error"], "Plugin `nope` not found", "{answer}");
    let guard = bridge();
    for call in [
        req("POST", "/api/projects/bootstrap", boot(&[])).bearer(guard.value()),
        req("POST", "/api/projects/bootstrap", boot(&["cfg-kt2342"]))
            .bearer(guard.value())
            .code(&harness.codes[1]),
    ] {
        let (status, refused) = harness.send(call).await;
        assert!(bridge_refused(status, &refused), "{status} {refused}");
    }
    let (status, refused) = harness
        .send(req("POST", "/api/projects/bootstrap", boot(&["cfg-kt2342"])).agent())
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    assert!(!created.exists());
    assert_eq!(projects().await, 2);
    assert_eq!(raw_links(&harness).await, ["p1"]);
    assert_eq!(codes_left(&harness), 10, "a bridge's code is never spent");

    // The code in the body field passes the ask. A name with no directory in it
    // then stops the bootstrap before it writes anything.
    let mut body = boot(&["cfg-kt2342"]).unwrap();
    body["name"] = json!("!!!");
    body["kronn_confirm"] = json!(harness.codes[2]);
    let (status, answer) = harness
        .send(req("POST", "/api/projects/bootstrap", Some(body)))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["error"], "Invalid project name", "{answer}");
    assert_eq!(codes_left(&harness), 9);
    assert_eq!(projects().await, 2);
}

/// KT-2342 — a plugin row Kronn cannot read is still deleted with the code: a
/// delete never widens, and the strict read must not keep the row for good.
#[tokio::test]
async fn an_unreadable_plugin_is_still_deleted() {
    if crate::own_process::delegated(module_path!(), "an_unreadable_plugin_is_still_deleted") {
        return;
    }
    let harness = Harness::new(true).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    sql(
        &harness,
        "UPDATE mcp_configs SET is_global = 'unreadable' WHERE id = 'cfg-kt2342'",
    )
    .await;
    let (status, answer) = harness
        .send(req("DELETE", PLUGIN, None).code(&harness.codes[0]))
        .await;
    assert!(saved(status, &answer), "{status} {answer}");
    let left = harness
        .state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM mcp_configs WHERE id = 'cfg-kt2342'",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert!(raw_links(&harness).await.is_empty());
    assert_eq!(codes_left(&harness), 9);
}

/// KT-2342 — without an enrolment a plugin's reach widens as before: the
/// local-or-token gate alone.
#[tokio::test]
async fn without_an_enrolment_a_plugin_widens_as_before() {
    if crate::own_process::delegated(
        module_path!(),
        "without_an_enrolment_a_plugin_widens_as_before",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let tree = tempfile::tempdir().unwrap();
    plugin(&harness, tree.path()).await;
    for (method, path, body) in [
        (
            "PATCH",
            PLUGIN,
            json!({"is_global": true, "include_general": true, "host_sync": "GlobalOnly"}),
        ),
        ("PATCH", PLUGIN_LINKS, json!({"project_ids": ["p1", "p2"]})),
        ("PUT", PLUGIN_POLICY, json!({"policy": null})),
    ] {
        let (status, answer) = harness.send(req(method, path, Some(body.clone()))).await;
        assert!(
            saved(status, &answer),
            "{method} {path} {body}: {status} {answer}"
        );
    }
    let stored = stored_plugin(&harness).await;
    assert!(stored.is_global && stored.include_general);
    assert_eq!(stored.project_ids.len(), 2);
}

/// A project inside the data directory, or containing it, is refused whatever
/// the enrolment: project commands would read the vault from there.
#[tokio::test]
async fn a_project_path_overlapping_the_data_dir_is_refused_enrolled_or_not() {
    if crate::own_process::delegated(
        module_path!(),
        "a_project_path_overlapping_the_data_dir_is_refused_enrolled_or_not",
    ) {
        return;
    }
    for enrolled in [false, true] {
        let harness = Harness::new(enrolled).await;
        let inside = harness.data.path().join("projects");
        std::fs::create_dir_all(&inside).unwrap();
        let parent = harness.data.path().parent().unwrap().to_owned();
        for path in [harness.data.path().to_owned(), inside, parent] {
            let (status, answer) = harness
                .send(req(
                    "POST",
                    "/api/projects/add-folder",
                    Some(json!({"path": path.to_string_lossy()})),
                ))
                .await;
            assert_eq!(status, 200, "{path:?}");
            assert!(
                answer["error"]
                    .as_str()
                    .unwrap_or("")
                    .contains("data directory"),
                "enrolled={enrolled} {path:?}: {answer}"
            );
        }
    }
}

/// Every path under `dir`, `skip` and what it holds left out.
fn paths_under(dir: &std::path::Path, skip: &std::path::Path) -> Vec<std::path::PathBuf> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_entry(|entry| entry.path() != skip)
        .map(|entry| entry.unwrap().into_path())
        .collect()
}

/// Notes `what` when its answer is not the data directory refusal.
fn refused_here(unrefused: &mut Vec<String>, what: &str, answer: &Value) {
    if !answer["error"]
        .as_str()
        .unwrap_or("")
        .contains("data directory")
    {
        unrefused.push(format!("{what}: {answer}"));
    }
}

fn git_in(dir: &std::path::Path, args: &[&str]) {
    let status = kronn::core::cmd::git_cmd()
        .args(args)
        .current_dir(dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// KT-1981. An unrelated run defers host-wide writes. A new project's
/// bridge must still be ready before the create operation answers.
#[tokio::test]
async fn clone_and_bootstrap_install_the_project_bridge_during_a_run() {
    if crate::own_process::delegated(
        module_path!(),
        "clone_and_bootstrap_install_the_project_bridge_during_a_run",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let script = root.join("disc-introspection-mcp.py");
    std::fs::write(&script, "# fixture").unwrap();
    kronn::core::child_env::remove_var("KRONN_INTERNAL_MCP_EXECUTABLE");
    kronn::core::child_env::set_var("KRONN_INTROSPECTION_PUBLIC_PATH", &script);
    kronn::core::child_env::set_var("KRONN_REPOS_DIR", root);
    plugin(&harness, root).await;
    harness
        .state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('busy', 'Busy', '{\"type\":\"Manual\"}', '[]', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP);
                 INSERT INTO workflow_runs (id, workflow_id, status, started_at)
                 VALUES ('running', 'busy', 'Running', CURRENT_TIMESTAMP);",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let check = |name: &str| {
        let file = std::fs::read(root.join(name).join(".mcp.json"))
            .unwrap_or_else(|e| panic!("{name} has no project configuration: {e}"));
        let config: Value = serde_json::from_slice(&file).unwrap();
        let bridge = &config["mcpServers"]["kronn-internal"];
        assert_eq!(bridge["command"], "python3", "{name}");
        assert_eq!(bridge["args"][0], json!(script), "{name}");
    };

    let origin = root.join("origin.git");
    std::fs::create_dir(&origin).unwrap();
    git_in(&origin, &["init", "--bare", "-q"]);
    let clone = json!({"url": origin, "name": "cloned-demo"});
    let (_, answer) = harness
        .send(req("POST", "/api/projects/clone", Some(clone)))
        .await;
    assert_eq!(answer["success"], true, "{answer}");
    check("cloned-demo");

    use kronn::api::projects::{bootstrap_as, usable_for_tests};
    use kronn::models::{AgentType, BootstrapProjectRequest};
    let strong =
        kronn::api::strong_confirm::Strong::without_proof("POST", "/api/projects/bootstrap");
    let agents = [usable_for_tests(AgentType::ClaudeCode)];
    for (name, ids) in [("plain", vec![]), ("linked", vec!["cfg-kt2342".into()])] {
        let request = BootstrapProjectRequest {
            name: name.into(),
            description: "A demo".into(),
            agent: AgentType::ClaudeCode,
            mcp_config_ids: ids,
            skill_ids: vec![],
            tier: None,
        };
        let (_, axum::Json(answer)) = bootstrap_as(
            harness.state.clone(),
            request,
            name.into(),
            &agents,
            &strong,
        )
        .await
        .expect("no confirmation enrolled");
        assert!(answer.success, "{name}: {:?}", answer.error);
        check(name);
    }
}

/// Every route that registers a project, creates its folder or moves it refuses
/// a folder inside the data directory or containing it, before writing into it.
#[tokio::test]
async fn every_route_placing_a_project_refuses_the_data_dir_before_writing() {
    if crate::own_process::delegated(
        module_path!(),
        "every_route_placing_a_project_refuses_the_data_dir_before_writing",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let outer = harness.data.path().to_owned();
    let data = outer.join("kronn-data");
    let inside = data.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    kronn::core::child_env::set_var("KRONN_DATA_DIR", &data);
    // With no project yet, a create or a clone goes in this folder.
    kronn::core::child_env::set_var("KRONN_REPOS_DIR", &data);
    let work = tempfile::tempdir().unwrap();
    let origin = work.path().join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git_in(&origin, &["init", "--bare", "-q"]);
    let before = (paths_under(&outer, &data), paths_under(&inside, &data));
    let mut unrefused = Vec::new();

    let clone = json!({"url": origin.to_string_lossy(), "name": "cloned-demo"});
    let (_, answer) = harness
        .send(req("POST", "/api/projects/clone", Some(clone)))
        .await;
    refused_here(&mut unrefused, "clone", &answer);
    let request = kronn::models::BootstrapProjectRequest {
        name: "Boot Demo".into(),
        description: "A demo".into(),
        agent: kronn::models::AgentType::ClaudeCode,
        mcp_config_ids: vec![],
        skill_ids: vec![],
        tier: None,
    };
    let usable = [kronn::api::projects::usable_for_tests(
        kronn::models::AgentType::ClaudeCode,
    )];
    let strong =
        kronn::api::strong_confirm::Strong::without_proof("POST", "/api/projects/bootstrap");
    let state = harness.state.clone();
    let boot = kronn::api::projects::bootstrap_as(state, request, "boot".into(), &usable, &strong);
    let Ok((_, axum::Json(answer))) = boot.await else {
        panic!("bootstrap asked for a proof")
    };
    refused_here(
        &mut unrefused,
        "bootstrap",
        &serde_json::to_value(answer).unwrap(),
    );
    for folder in [&inside, &outer] {
        let path = folder.to_string_lossy();
        let repo = json!({"path": path, "name": "demo", "remote_url": null, "branch": "main",
            "ai_configs": [], "has_project": false, "hidden": false});
        let (_, answer) = harness.send(req("POST", "/api/projects", Some(repo))).await;
        refused_here(&mut unrefused, &format!("create {path}"), &answer);
        let (_, answer) = harness
            .send(req(
                "POST",
                "/api/projects/add-folder",
                Some(json!({"path": path})),
            ))
            .await;
        refused_here(&mut unrefused, &format!("add-folder {path}"), &answer);
    }
    let (_, listed) = harness.send(req("GET", "/api/projects", None)).await;
    if listed["data"] != json!([]) {
        unrefused.push(format!("registered: {}", listed["data"]));
    }

    let regular = work.path().join("regular");
    std::fs::create_dir_all(&regular).unwrap();
    git_in(&regular, &["init", "-q"]);
    let remote = origin.to_string_lossy();
    git_in(&regular, &["remote", "add", "origin", &remote]);
    let body = json!({"path": regular.to_string_lossy()});
    let (_, added) = harness
        .send(req("POST", "/api/projects/add-folder", Some(body)))
        .await;
    let id = added["data"]["id"]
        .as_str()
        .expect("the regular project")
        .to_owned();
    for folder in [&inside, &outer] {
        let path = folder.to_string_lossy();
        let (_, answer) = harness
            .send(req(
                "POST",
                &format!("/api/projects/{id}/remap-path"),
                Some(json!({ "path": path })),
            ))
            .await;
        refused_here(&mut unrefused, &format!("remap-path {path}"), &answer);
        let linked = json!([{"id": "l1", "name": "vault", "kind": "other", "location": path}]);
        let (_, answer) = harness
            .send(req(
                "PUT",
                &format!("/api/projects/{id}/linked-repos"),
                Some(linked),
            ))
            .await;
        refused_here(&mut unrefused, &format!("linked-repos {path}"), &answer);
    }
    let body = json!({"parent_dir": data.to_string_lossy()});
    let (_, answer) = harness
        .send(req(
            "POST",
            &format!("/api/projects/{id}/clone-and-remap"),
            Some(body),
        ))
        .await;
    refused_here(&mut unrefused, "clone-and-remap", &answer);
    let (_, project) = harness
        .send(req("GET", &format!("/api/projects/{id}"), None))
        .await;
    if project["data"]["path"] != json!(regular.to_string_lossy()) {
        unrefused.push(format!("moved: {}", project["data"]["path"]));
    }
    // Last: an import that goes through replaces every project. It may bring
    // the folder as the project's path or as one of its linked repositories.
    for folder in [&inside, &outer] {
        let location = folder.to_string_lossy();
        let linked = json!([{"id": "l1", "name": "vault", "kind": "other", "location": location}]);
        for (field, value) in [("path", json!(location)), ("linked_repos", linked)] {
            let mut imported = project["data"].clone();
            imported["id"] = json!("imported");
            imported[field] = value;
            let export = serde_json::from_value(json!({
                "version": kronn::models::db::CURRENT_EXPORT_VERSION,
                "exported_at": project["data"]["created_at"],
                "projects": [imported],
                "discussions": [],
            }))
            .unwrap();
            let blobs = kronn::api::setup::ContextBlobs::default();
            let imported = kronn::api::setup::do_import_db(&harness.state, &export, blobs).await;
            let error = imported.err().unwrap_or_default();
            refused_here(
                &mut unrefused,
                &format!("import {field} {}", folder.display()),
                &json!({ "error": error }),
            );
        }
    }
    let after = (paths_under(&outer, &data), paths_under(&inside, &data));
    if before != after {
        unrefused.push(format!("written: {before:?} -> {after:?}"));
    }
    for folder in ["cloned-demo", "boot-demo", "regular"] {
        if data.join(folder).exists() {
            unrefused.push(format!("folder created in the data directory: {folder}"));
        }
    }
    assert!(unrefused.is_empty(), "{}", unrefused.join("\n"));
}

/// The data directory written another way is refused like its plain path: `~`
/// as an agent's shell expands it, and a `..` after a link as the file system
/// climbs it, from the link's target.
#[cfg(unix)] // creates symlinks through std::os::unix
#[tokio::test]
async fn the_data_dir_written_another_way_is_refused_too() {
    if crate::own_process::delegated(
        module_path!(),
        "the_data_dir_written_another_way_is_refused_too",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let outer = harness.data.path().to_owned();
    let data = outer.join("kronn-data");
    let inside = data.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    kronn::core::child_env::set_var("KRONN_DATA_DIR", &data);
    let work = tempfile::tempdir().unwrap();
    let regular = work.path().join("regular");
    std::fs::create_dir_all(&regular).unwrap();
    let body = json!({"path": regular.to_string_lossy()});
    let (_, added) = harness
        .send(req("POST", "/api/projects/add-folder", Some(body)))
        .await;
    let id = added["data"]["id"]
        .as_str()
        .expect("the regular project")
        .to_owned();
    kronn::core::child_env::set_var("HOME", &outer);
    let link = work.path().join("into");
    std::os::unix::fs::symlink(&inside, &link).unwrap();
    let climbed = link.join("..").to_string_lossy().into_owned();
    // Relative to the project, not to Kronn's working directory.
    assert_eq!(outer.parent(), work.path().parent());
    let from_project = std::path::Path::new("../..")
        .join(outer.file_name().unwrap())
        .join("kronn-data");
    let from_project = from_project.to_string_lossy().into_owned();
    // `~name` is no home folder to Kronn, and an agent may read `~/…` from the
    // project: both are read from it too.
    let tilde = format!("~m/../{from_project}");
    let homed = format!("~/../{from_project}");
    let before = (paths_under(&outer, &data), paths_under(&inside, &data));
    let mut unrefused = Vec::new();

    for path in ["~", "~/kronn-data", "~/kronn-data/inside"] {
        let repo = json!({"path": path, "name": "demo", "remote_url": null, "branch": "main",
            "ai_configs": [], "has_project": false, "hidden": false});
        let (_, answer) = harness.send(req("POST", "/api/projects", Some(repo))).await;
        refused_here(&mut unrefused, &format!("create {path}"), &answer);
        let body = Some(json!({ "path": path }));
        let (_, answer) = harness
            .send(req("POST", "/api/projects/add-folder", body.clone()))
            .await;
        refused_here(&mut unrefused, &format!("add-folder {path}"), &answer);
        let remap = format!("/api/projects/{id}/remap-path");
        let (_, answer) = harness.send(req("POST", &remap, body)).await;
        refused_here(&mut unrefused, &format!("remap-path {path}"), &answer);
    }
    for path in ["~", "~/kronn-data", &climbed, &from_project, &tilde, &homed] {
        let linked = json!([{"id": "l1", "name": "vault", "kind": "other", "location": path}]);
        let (_, answer) = harness
            .send(req(
                "PUT",
                &format!("/api/projects/{id}/linked-repos"),
                Some(linked),
            ))
            .await;
        refused_here(&mut unrefused, &format!("linked-repos {path}"), &answer);
    }
    let (_, project) = harness
        .send(req("GET", &format!("/api/projects/{id}"), None))
        .await;
    if project["data"]["path"] != json!(regular.to_string_lossy()) {
        unrefused.push(format!("moved: {}", project["data"]["path"]));
    }
    let linked = &project["data"]["linked_repos"];
    if !(linked.is_null() || *linked == json!([])) {
        unrefused.push(format!("linked: {linked}"));
    }
    for path in ["~/kronn-data", &climbed, &from_project, &tilde, &homed] {
        let linked = json!([{"id": "l1", "name": "vault", "kind": "other", "location": path}]);
        let fields = [("path", json!(path)), ("linked_repos", linked)];
        let fields = if [&from_project, &tilde, &homed].contains(&&path.to_string()) {
            &fields[1..]
        } else {
            &fields[..]
        };
        for (field, value) in fields.iter().cloned() {
            let mut imported = project["data"].clone();
            imported["id"] = json!("imported");
            imported[field] = value;
            let export = serde_json::from_value(json!({
                "version": kronn::models::db::CURRENT_EXPORT_VERSION,
                "exported_at": project["data"]["created_at"],
                "projects": [imported],
                "discussions": [],
            }))
            .unwrap();
            let blobs = kronn::api::setup::ContextBlobs::default();
            let imported = kronn::api::setup::do_import_db(&harness.state, &export, blobs).await;
            let error = imported.err().unwrap_or_default();
            refused_here(
                &mut unrefused,
                &format!("import {field} {path}"),
                &json!({ "error": error }),
            );
        }
    }
    // Docker: a host-home alias maps the data folder's own path elsewhere.
    let mount = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(mount.path().join("kronn-data")).unwrap();
    kronn::core::child_env::set_var("KRONN_HOST_HOME", &outer);
    kronn::core::scanner::test_host_home_mount::set(Some(mount.path()));
    let mapped_away = kronn::api::projects::data_dir_refusal(&data);
    kronn::core::scanner::test_host_home_mount::set(None);
    kronn::core::child_env::remove_var("KRONN_HOST_HOME");
    if mapped_away.is_none() {
        unrefused.push("the data folder's own path, mapped by an alias".into());
    }
    let after = (paths_under(&outer, &data), paths_under(&inside, &data));
    if before != after {
        unrefused.push(format!("written: {before:?} -> {after:?}"));
    }
    assert!(unrefused.is_empty(), "{}", unrefused.join("\n"));
}

/// On the loopback a vault route is guarded by this gate alone: one code is
/// enough for one action, and it is spent once (KT-1496 review: a second,
/// loopback-only gate used to spend the same code first).
#[tokio::test]
async fn one_code_regenerates_the_operator_token_on_the_loopback() {
    if crate::own_process::delegated(
        module_path!(),
        "one_code_regenerates_the_operator_token_on_the_loopback",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let code = harness.codes[0].clone();
    let path = "/api/config/auth-token/regenerate";

    let (status, body) = harness.send(req("POST", path, None).code(&code)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["success"], true, "{body}");

    let (status, replay) = harness.send(req("POST", path, None).code(&code)).await;
    assert!(asks(status, &replay), "{status} {replay}");
}

/// The recovery routes carry their own proof (owner decision, 03/11): a
/// restore needs the recovery passphrase, and a new key is only started while
/// the key is absent, when the seed that would check a code is unreadable too.
#[tokio::test]
async fn the_recovery_routes_ask_for_no_code_even_when_enrolled() {
    if crate::own_process::delegated(
        module_path!(),
        "the_recovery_routes_ask_for_no_code_even_when_enrolled",
    ) {
        return;
    }
    let harness = Harness::new(true).await;

    let (status, body) = harness
        .send(req(
            "POST",
            "/api/config/recovery/restore",
            Some(json!({ "passphrase": "not the passphrase" })),
        ))
        .await;
    assert!(!asks(status, &body), "{status} {body}");

    let (status, body) = harness
        .send(req("POST", "/api/config/recovery/start-new-key", None))
        .await;
    assert!(!asks(status, &body), "{status} {body}");
    // With the key in use the handler refuses on its own: nothing is set aside.
    assert_eq!(body["success"], false, "{body}");
    assert!(
        body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("in use"),
        "{body}"
    );
}

/// A room, its own project and two others, for the scope routes.
async fn room_with_projects(harness: &Harness) {
    harness
        .state
        .db
        .with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            for id in ["app", "infra", "docs"] {
                conn.execute(
                    "INSERT INTO projects(id, name, path, created_at, updated_at) VALUES (?1, ?1, '/tmp/' || ?1, ?2, ?2)",
                    rusqlite::params![id, now],
                )?;
            }
            conn.execute(
                "INSERT INTO discussions(id, title, project_id, created_at, updated_at) VALUES ('room', 'room', 'app', ?1, ?1)",
                [&now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// KT-1491 — a room granted `code` edits another project's files, so granting it
/// (directly, or by approving a request for it) asks for the proof like the other
/// routes that hand out reach; a planning grant, or narrowing a code request to
/// planning, does not. The route stays human-only: a bridge token never reaches it.
#[tokio::test]
async fn granting_code_asks_for_the_proof_and_planning_does_not() {
    if crate::own_process::delegated(
        module_path!(),
        "granting_code_asks_for_the_proof_and_planning_does_not",
    ) {
        return;
    }
    use kronn::db::discussion_scope::{file_request, Filed};
    use kronn::models::discussion_scope::ScopeAccess;
    let harness = Harness::new(true).await;
    room_with_projects(&harness).await;
    let grants = "/api/discussions/room/scope/grants";

    // Planning: no proof.
    let (status, done) = harness
        .send(req(
            "POST",
            grants,
            Some(json!({ "project_id": "docs", "access": "plan" })),
        ))
        .await;
    assert_eq!(status, 200, "{done}");

    // Code, directly: asked without a proof, granted with one.
    let code_grant = json!({ "project_id": "infra", "access": "code" });
    let (status, refused) = harness
        .send(req("POST", grants, Some(code_grant.clone())))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, done) = harness
        .send(req("POST", grants, Some(code_grant.clone())).code(&harness.codes[0]))
        .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["data"]["access"], "code");
    // A request the validation refuses spends no proof and is not asked for one.
    let (status, invalid) = harness
        .send(req(
            "POST",
            grants,
            Some(json!({ "all": true, "access": "code" })),
        ))
        .await;
    assert!(
        status == 400 && !asks(status, &invalid),
        "{status} {invalid}"
    );
    // Human-only: an agent's token is refused before the handler, code or not.
    let guard = bridge();
    let token = guard.value().to_owned();
    let (status, _) = harness
        .send(
            req("POST", grants, Some(code_grant))
                .bearer(&token)
                .code(&harness.codes[1]),
        )
        .await;
    assert_eq!(status, 403);

    // A request for code on another project: approving it asks, narrowing it to
    // planning does not.
    let id = harness
        .state
        .db
        .with_conn(|conn| {
            match file_request(
                conn,
                "room",
                Some("docs"),
                "docs",
                ScopeAccess::Code,
                "needed",
                "@claude",
            )? {
                Filed::New(request) => Ok(request.id),
                other => anyhow::bail!("{other:?}"),
            }
        })
        .await
        .unwrap();
    let approve = format!("/api/discussions/room/scope/requests/{id}/approve");
    let (status, refused) = harness.send(req("POST", &approve, Some(json!({})))).await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, narrowed) = harness
        .send(req("POST", &approve, Some(json!({ "access": "plan" }))))
        .await;
    assert_eq!(status, 200, "{narrowed}");
}

/// Without an enrolment the same grant goes through as before.
#[tokio::test]
async fn granting_code_asks_nothing_when_no_confirmation_is_enrolled() {
    if crate::own_process::delegated(
        module_path!(),
        "granting_code_asks_nothing_when_no_confirmation_is_enrolled",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    room_with_projects(&harness).await;
    let (status, done) = harness
        .send(req(
            "POST",
            "/api/discussions/room/scope/grants",
            Some(json!({ "project_id": "infra", "access": "code" })),
        ))
        .await;
    assert_eq!(status, 200, "{done}");
}

/// The admin secret, the way the owner reads it from the data directory.
async fn admin_secret(harness: &Harness) -> String {
    harness
        .state
        .db
        .with_conn(|conn| {
            kronn::core::operator_secret::bootstrap(conn)?;
            Ok(())
        })
        .await
        .unwrap();
    kronn::core::operator_secret::read_delivered()
        .unwrap()
        .expose()
        .to_string()
}

fn enrolment(authority: &str, label: &str) -> Value {
    json!({ "authority": authority, "role": "human", "label": label })
}

/// KT-1534 — once an authenticator is enrolled the admin secret alone is no
/// standing authority: minting a grant, rotating the admin secret and rotating
/// another grant's secret ask for the proof. A holder renewing its own grant
/// does not.
#[tokio::test]
async fn once_enrolled_the_admin_secret_alone_mints_and_rotates_nothing() {
    if crate::own_process::delegated(
        module_path!(),
        "once_enrolled_the_admin_secret_alone_mints_and_rotates_nothing",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let admin = admin_secret(&harness).await;
    let enrol = "/api/human-credentials/enrol";

    let (status, refused) = harness
        .send(req("POST", enrol, Some(enrolment(&admin, "no proof"))))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, minted) = harness
        .send(req("POST", enrol, Some(enrolment(&admin, "with proof"))).code(&harness.codes[0]))
        .await;
    assert_eq!(status, 200, "{minted}");
    let grant_id = minted["data"]["credential"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let grant = minted["data"]["secret"].as_str().unwrap().to_owned();

    let rotate = "/api/human-credentials/rotate";
    let administering = json!({ "authority": &admin, "credential_id": &grant_id });
    let (status, refused) = harness
        .send(req("POST", rotate, Some(administering.clone())))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, rotated) = harness
        .send(req("POST", rotate, Some(administering)).code(&harness.codes[1]))
        .await;
    assert_eq!(status, 200, "{rotated}");
    let renewed = rotated["data"].as_str().unwrap().to_owned();
    assert_ne!(renewed, grant);

    // The holder renews its own grant without the authenticator.
    let (status, own) = harness
        .send(req(
            "POST",
            rotate,
            Some(json!({ "authority": &renewed, "credential_id": &grant_id })),
        ))
        .await;
    assert_eq!(status, 200, "{own}");

    let admin_rotate = "/api/human-credentials/admin/rotate";
    let (status, refused) = harness
        .send(req(
            "POST",
            admin_rotate,
            Some(json!({ "authority": &admin })),
        ))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
    let (status, rotated) = harness
        .send(
            req("POST", admin_rotate, Some(json!({ "authority": &admin }))).code(&harness.codes[2]),
        )
        .await;
    assert_eq!(status, 200, "{rotated}");
    assert_ne!(
        kronn::core::operator_secret::read_delivered()
            .unwrap()
            .expose(),
        admin
    );
}

/// Before an enrolment the admin secret works as before, without any code.
#[tokio::test]
async fn before_an_enrolment_the_admin_secret_mints_and_rotates_as_before() {
    if crate::own_process::delegated(
        module_path!(),
        "before_an_enrolment_the_admin_secret_mints_and_rotates_as_before",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let admin = admin_secret(&harness).await;
    let (status, minted) = harness
        .send(req(
            "POST",
            "/api/human-credentials/enrol",
            Some(enrolment(&admin, "owner")),
        ))
        .await;
    assert_eq!(status, 200, "{minted}");
    let grant_id = minted["data"]["credential"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, rotated) = harness
        .send(req(
            "POST",
            "/api/human-credentials/rotate",
            Some(json!({ "authority": &admin, "credential_id": &grant_id })),
        ))
        .await;
    assert_eq!(status, 200, "{rotated}");
    let (status, rotated) = harness
        .send(req(
            "POST",
            "/api/human-credentials/admin/rotate",
            Some(json!({ "authority": &admin })),
        ))
        .await;
    assert_eq!(status, 200, "{rotated}");
}

/// A workflow whose agent-written Exec step a trust level approved, stored as
/// the level's approval leaves it.
async fn level_approved_workflow(harness: &Harness) -> String {
    let (status, created) = harness
        .send(req(
            "POST",
            "/api/workflows",
            Some(json!({
                "name": "level wf", "project_id": null, "trigger": {"type": "Manual"},
                "exec_allowlist": ["aws"],
                "steps": [{
                    "name": "list", "step_type": {"type": "Exec"}, "exec_command": "aws",
                    "exec_args": ["s3", "ls"]
                }]
            })),
        ))
        .await;
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["success"], true, "{created}");
    let id = created["data"]["id"].as_str().unwrap().to_owned();
    let wf_id = id.clone();
    harness
        .state
        .db
        .with_conn(move |conn| {
            let mut wf = kronn::db::workflows::get_workflow(conn, &wf_id)?.unwrap();
            let step = &mut wf.steps[0];
            // A run value: the line then needs an approval to run.
            step.exec_args = vec!["s3".into(), "ls".into(), "{{x}}".into()];
            step.exec_agent_written = Some(true);
            step.exec_agent_lines = vec!["main".into()];
            step.exec_unmodelled_args_approved = Some(true);
            step.exec_approved_by_trust = Some(true);
            kronn::db::workflows::update_workflow(conn, &wf)?;
            Ok(())
        })
        .await
        .unwrap();
    id
}

async fn stored_step(harness: &Harness, id: &str) -> Value {
    let (status, got) = harness
        .send(req("GET", &format!("/api/workflows/{id}"), None))
        .await;
    assert_eq!(status, 200, "{got}");
    got["data"]["steps"][0].clone()
}

/// KT-2212 round 15 (N4) — a human's save that replaces a trust level's mark
/// on a step is the approval `/activate` gives a Quick Exec, so it asks for
/// the same proof, through `PUT /api/workflows/{id}` and the step PATCH alike.
/// A save that only echoes the mark asks nothing and keeps it the level's.
#[tokio::test]
async fn replacing_a_levels_mark_on_a_step_asks_for_the_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "replacing_a_levels_mark_on_a_step_asks_for_the_proof",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let id = level_approved_workflow(&harness).await;
    let path = format!("/api/workflows/{id}");

    // An ordinary save echoes the mark: no code, and it stays the level's.
    let step = stored_step(&harness, &id).await;
    assert_eq!(step["exec_approved_by_trust"], true, "{step}");
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [step.clone()] }))))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    assert_eq!(
        stored_step(&harness, &id).await["exec_approved_by_trust"],
        true
    );

    // « Approuver » without the code: refused, the mark stays the level's.
    let mut approve = step.clone();
    approve["exec_approved_by_trust"] = json!(false);
    approve["exec_unmodelled_args_approved"] = json!(true);
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(json!({ "steps": [approve.clone()] })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    assert_eq!(
        stored_step(&harness, &id).await["exec_approved_by_trust"],
        true
    );

    // The step PATCH asks the same.
    let (status, answer) = harness
        .send(req(
            "PATCH",
            &format!("{path}/step"),
            Some(json!({
                "step_name": "list",
                "fields": {
                    "exec_approved_by_trust": false,
                    "exec_unmodelled_args_approved": true
                }
            })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    assert_eq!(
        stored_step(&harness, &id).await["exec_approved_by_trust"],
        true
    );

    // With the code: the human's approval replaces the level's.
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [approve] }))).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    let stored = stored_step(&harness, &id).await;
    assert!(stored["exec_approved_by_trust"].is_null(), "{stored}");
    assert_eq!(stored["exec_unmodelled_args_approved"], true, "{stored}");
}

/// A workflow whose Exec step an agent wrote, stored waiting for a human or,
/// with `approved`, already approved by one.
async fn agent_written_workflow(harness: &Harness, approved: bool) -> String {
    let id = level_approved_workflow(harness).await;
    let wf_id = id.clone();
    harness
        .state
        .db
        .with_conn(move |conn| {
            let mut wf = kronn::db::workflows::get_workflow(conn, &wf_id)?.unwrap();
            let step = &mut wf.steps[0];
            step.exec_approved_by_trust = None;
            step.exec_unmodelled_args_approved = approved.then_some(true);
            kronn::db::workflows::update_workflow(conn, &wf)?;
            Ok(())
        })
        .await
        .unwrap();
    id
}

/// KT-2212 round 16 (B3) — any human approval of a step that holds lines an
/// agent wrote is an activation and asks for the strong proof, as a Quick Exec
/// approval does (KT-1496): the tick of a waiting step, a re-approve after a
/// revoke, and a rename that keeps the approval (a rename leaves the lines the
/// agent's). Each passes with the code; an echo save, a revoke and a rename
/// that drops the approval ask nothing.
#[tokio::test]
async fn every_human_approval_of_an_agents_step_asks_for_the_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "every_human_approval_of_an_agents_step_asks_for_the_proof",
    ) {
        return;
    }
    let harness = Harness::new(true).await;

    // 1. The tick of a waiting agent step, by PUT and by the step PATCH.
    let id = agent_written_workflow(&harness, false).await;
    let path = format!("/api/workflows/{id}");
    let mut tick = stored_step(&harness, &id).await;
    assert!(tick["exec_unmodelled_args_approved"].is_null(), "{tick}");
    tick["exec_unmodelled_args_approved"] = json!(true);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [tick.clone()] }))))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(req(
            "PATCH",
            &format!("{path}/step"),
            Some(json!({
                "step_name": "list",
                "fields": { "exec_unmodelled_args_approved": true }
            })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    assert!(stored_step(&harness, &id).await["exec_unmodelled_args_approved"].is_null());
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [tick] }))).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    let approved = stored_step(&harness, &id).await;
    assert_eq!(
        approved["exec_unmodelled_args_approved"], true,
        "{approved}"
    );

    // 2. An echo save of the approved step asks nothing.
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(json!({ "steps": [approved.clone()] })),
        ))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");

    // 3. A revoke asks nothing; the re-approve does.
    let mut revoke = approved.clone();
    revoke["exec_unmodelled_args_approved"] = json!(false);
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [revoke] }))))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(json!({ "steps": [approved.clone()] })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    assert_ne!(
        stored_step(&harness, &id).await["exec_unmodelled_args_approved"],
        true
    );
    let (status, answer) = harness
        .send(
            req("PUT", &path, Some(json!({ "steps": [approved.clone()] }))).code(&harness.codes[1]),
        )
        .await;
    assert_eq!(answer["success"], true, "{status} {answer}");

    // 4. A rename that keeps the approval asks; with the code it passes and
    // the renamed step's line is still the agent's.
    let mut renamed = stored_step(&harness, &id).await;
    renamed["name"] = json!("list-renamed");
    let (status, answer) = harness
        .send(req(
            "PUT",
            &path,
            Some(json!({ "steps": [renamed.clone()] })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    assert_eq!(stored_step(&harness, &id).await["name"], "list");
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [renamed] }))).code(&harness.codes[2]))
        .await;
    assert_eq!(answer["success"], true, "{status} {answer}");
    let stored = stored_step(&harness, &id).await;
    assert_eq!(stored["name"], "list-renamed", "{stored}");
    assert_eq!(stored["exec_unmodelled_args_approved"], true, "{stored}");
    assert_eq!(stored["exec_agent_lines"], json!(["main"]), "{stored}");

    // 5. A rename of a waiting agent step without the tick asks nothing and
    // keeps the line the agent's, so the later tick still asks.
    let waiting = agent_written_workflow(&harness, false).await;
    let waiting_path = format!("/api/workflows/{waiting}");
    let mut moved = stored_step(&harness, &waiting).await;
    moved["name"] = json!("list-moved");
    let (status, answer) = harness
        .send(req("PUT", &waiting_path, Some(json!({ "steps": [moved] }))))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    let mut tick = stored_step(&harness, &waiting).await;
    assert_eq!(tick["exec_agent_lines"], json!(["main"]), "{tick}");
    tick["exec_unmodelled_args_approved"] = json!(true);
    let (status, answer) = harness
        .send(req("PUT", &waiting_path, Some(json!({ "steps": [tick] }))))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");

    // 6. A rename of a level-approved step that keeps the approval asks.
    let level = level_approved_workflow(&harness).await;
    let mut renamed = stored_step(&harness, &level).await;
    renamed["name"] = json!("list-level");
    let (status, answer) = harness
        .send(req(
            "PUT",
            &format!("/api/workflows/{level}"),
            Some(json!({ "steps": [renamed] })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
}

/// A workflow Kronn disabled on its own after an agent's edit.
async fn disabled_by_kronn(harness: &Harness, id: &str) {
    let id = id.to_owned();
    harness
        .state
        .db
        .with_conn(move |conn| {
            let mut wf = kronn::db::workflows::get_workflow(conn, &id)?.unwrap();
            wf.enabled = false;
            kronn::db::workflows::update_workflow(conn, &wf)?;
            kronn::db::workflows::mark_auto_disabled(
                conn,
                &id,
                kronn::models::AutoDisableReason::AgentEdit,
                "Codex",
                "steps changed by Codex",
            )
        })
        .await
        .unwrap();
}

/// Whether workflow `id`'s step is approved, and the workflow enabled.
async fn approved_and_enabled(harness: &Harness, id: &str) -> (bool, bool) {
    let (status, got) = harness
        .send(req("GET", &format!("/api/workflows/{id}"), None))
        .await;
    assert_eq!(status, 200, "{got}");
    (
        got["data"]["steps"][0]["exec_unmodelled_args_approved"] == true,
        got["data"]["enabled"] == true,
    )
}

/// KT-2152 — the review approves the lines it shows across several workflows
/// and enables them with one code (a code is good once per 30 s step, so one
/// per workflow made the owner wait 30 s each). Without the code, or from an
/// agent, nothing is approved; a list that moved since it was shown is refused
/// before any code is asked.
#[tokio::test]
async fn approving_the_shown_lines_of_several_workflows_takes_one_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "approving_the_shown_lines_of_several_workflows_takes_one_proof",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let first = agent_written_workflow(&harness, false).await;
    let second = agent_written_workflow(&harness, false).await;
    for id in [&first, &second] {
        disabled_by_kronn(&harness, id).await;
    }
    let (status, review) = harness
        .send(req("GET", "/api/workflows/auto-disabled", None))
        .await;
    assert_eq!(status, 200, "{review}");
    let lines: Vec<Value> = review["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["id"] == first.as_str() || item["id"] == second.as_str())
        .flat_map(|item| item["pending_lines"].as_array().unwrap().clone())
        .map(|line| {
            json!({
                "workflow_id": line["workflow_id"], "step": line["step"],
                "on_failure": line["on_failure"], "approval_hash": line["approval_hash"],
            })
        })
        .collect();
    assert_eq!(lines.len(), 2, "{review}");
    let path = "/api/workflows/approve-lines";
    let body = json!({ "lines": lines, "ids": [&first, &second] });

    // Without the code: asked, nothing approved.
    let (status, answer) = harness.send(req("POST", path, Some(body.clone()))).await;
    assert!(asks(status, &answer), "{status} {answer}");
    // An agent is refused even with a code.
    let (_, answer) = harness
        .send(
            req("POST", path, Some(body.clone()))
                .agent()
                .code(&harness.codes[0]),
        )
        .await;
    assert_eq!(answer["success"], false, "{answer}");
    // A list that leaves a waiting line out is refused before the code is asked.
    let partial = json!({ "lines": [&lines[0]], "ids": [&first, &second] });
    let (status, answer) = harness.send(req("POST", path, Some(partial))).await;
    assert_eq!(
        answer["error_code"], "changed_meanwhile",
        "{status} {answer}"
    );
    for id in [&first, &second] {
        assert_eq!(approved_and_enabled(&harness, id).await, (false, false));
    }

    // One code approves the lines of both workflows and enables them.
    let (status, answer) = harness
        .send(req("POST", path, Some(body)).code(&harness.codes[1]))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["success"], true, "{answer}");
    for id in [&first, &second] {
        assert_eq!(approved_and_enabled(&harness, id).await, (true, true));
    }
    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    let spent: Vec<_> = journal
        .iter()
        .filter(|line| line.event == "proof" && line.subject.contains(path))
        .collect();
    assert_eq!(spent.len(), 1, "one proof for the list: {journal:?}");
    // The journal names the selection by digest and counts, never a line.
    let subject = &spent[0].subject;
    assert!(subject.contains("selection:"), "{subject}");
    assert!(subject.ends_with(" lines:2 workflows:2"), "{subject}");
    assert!(
        !subject.contains("aws") && !subject.contains(&first),
        "{subject}"
    );
}

/// The review's lines of workflow `id`, as « Tout réactiver » sends them.
async fn shown_lines(harness: &Harness, id: &str) -> Vec<Value> {
    let (status, review) = harness
        .send(req("GET", "/api/workflows/auto-disabled", None))
        .await;
    assert_eq!(status, 200, "{review}");
    review["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["id"] == id)
        .flat_map(|item| item["pending_lines"].as_array().unwrap().clone())
        .map(|line| {
            json!({
                "workflow_id": line["workflow_id"], "step": line["step"],
                "on_failure": line["on_failure"], "approval_hash": line["approval_hash"],
            })
        })
        .collect()
}

/// Workflow `id` waits again, as an agent's edit leaves it: its step no longer
/// approved, the workflow disabled by Kronn.
async fn waiting_again(harness: &Harness, id: &str) {
    let wf_id = id.to_owned();
    harness
        .state
        .db
        .with_conn(move |conn| {
            let mut wf = kronn::db::workflows::get_workflow(conn, &wf_id)?.unwrap();
            wf.steps[0].exec_unmodelled_args_approved = None;
            kronn::db::workflows::update_workflow(conn, &wf)?;
            Ok(())
        })
        .await
        .unwrap();
    disabled_by_kronn(harness, id).await;
}

/// KT-2152 — the proof is bound to the selection it confirms, not to the
/// route: the route takes the code itself, spent on the one request that names
/// the lines. A code spent on list 1 is refused for list 2 and for a replay of
/// list 1, and a grant (bound to the route only) is refused, each by the
/// strong confirmation, with nothing applied; list 2 then passes with its own
/// code.
#[tokio::test]
async fn the_proof_of_a_review_approval_is_spent_on_its_own_list() {
    if crate::own_process::delegated(
        module_path!(),
        "the_proof_of_a_review_approval_is_spent_on_its_own_list",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let first = agent_written_workflow(&harness, false).await;
    let second = agent_written_workflow(&harness, false).await;
    for id in [&first, &second] {
        disabled_by_kronn(&harness, id).await;
    }
    let path = "/api/workflows/approve-lines";
    let list_one = json!({ "lines": shown_lines(&harness, &first).await, "ids": [&first] });
    let list_two = json!({ "lines": shown_lines(&harness, &second).await, "ids": [&second] });
    let code = harness.codes[0].clone();
    let refused_by_the_guard = |status: u16, answer: &Value| {
        assert_eq!(status, 403, "{answer}");
        assert_eq!(answer["error_code"], REQUIRED, "{answer}");
    };

    let (status, answer) = harness
        .send(req("POST", path, Some(list_one.clone())).code(&code))
        .await;
    assert_eq!(answer["success"], true, "{status} {answer}");
    assert_eq!(approved_and_enabled(&harness, &first).await, (true, true));

    // The same code on another valid list: refused by the guard, list 2 untouched.
    let (status, answer) = harness
        .send(req("POST", path, Some(list_two.clone())).code(&code))
        .await;
    refused_by_the_guard(status, &answer);
    assert_eq!(
        approved_and_enabled(&harness, &second).await,
        (false, false)
    );
    assert_eq!(
        shown_lines(&harness, &second).await,
        list_two["lines"].as_array().unwrap().clone(),
        "list 2 still waits as shown"
    );

    // A replay on list 1, once it waits again exactly as shown: refused by the guard.
    waiting_again(&harness, &first).await;
    assert_eq!(
        shown_lines(&harness, &first).await,
        list_one["lines"].as_array().unwrap().clone()
    );
    let (status, answer) = harness
        .send(req("POST", path, Some(list_one)).code(&code))
        .await;
    refused_by_the_guard(status, &answer);
    assert_eq!(approved_and_enabled(&harness, &first).await, (false, false));

    // A grant is bound to the route, not to a list: refused, and burnt.
    let (status, minted) = harness
        .send(req(
            "POST",
            "/api/trust/grants",
            Some(json!({ "method": "POST", "path": path, "code": &harness.codes[1] })),
        ))
        .await;
    assert_eq!(status, 200, "{minted}");
    let grant = minted["data"]["grant"].as_str().unwrap().to_owned();
    let (status, answer) = harness
        .send(req("POST", path, Some(list_two.clone())).grant(&grant))
        .await;
    refused_by_the_guard(status, &answer);
    assert_eq!(
        approved_and_enabled(&harness, &second).await,
        (false, false)
    );

    // List 2 was valid all along: its own code approves it.
    let (status, answer) = harness
        .send(req("POST", path, Some(list_two)).code(&harness.codes[2]))
        .await;
    assert_eq!(answer["success"], true, "{status} {answer}");
    assert_eq!(approved_and_enabled(&harness, &second).await, (true, true));
}

/// The first failure step of workflow `id`, as a read returns it.
async fn failure_step(harness: &Harness, id: &str) -> Value {
    let (status, got) = harness
        .send(req("GET", &format!("/api/workflows/{id}"), None))
        .await;
    assert_eq!(status, 200, "{got}");
    got["data"]["on_failure"][0].clone()
}

/// KT-2212 round 17 (B3) — every human approval of a step asks for the strong
/// proof, whoever wrote its lines, as a Quick Exec approval does (KT-1496),
/// since a token-less caller on this machine counts as a human: a new workflow
/// with an approved step (`POST /api/workflows` and the wizard's bundle), an
/// approved agent step moved to the failure steps, and an approved agent step
/// with one argument changed, by `PUT` and by the step PATCH. Each passes with
/// the code; a create without an approval asks nothing, and a moved agent step
/// keeps its line the agent's.
#[tokio::test]
async fn round_17_every_human_approval_asks_for_the_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "round_17_every_human_approval_asks_for_the_proof",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let workflow = |approved: bool| {
        json!({
            "name": "human wf", "project_id": null, "trigger": {"type": "Manual"},
            "exec_allowlist": ["aws"],
            "steps": [{
                "name": "list", "step_type": {"type": "Exec"}, "exec_command": "aws",
                "exec_args": ["s3", "ls", "{{x}}"],
                "exec_unmodelled_args_approved": approved
            }]
        })
    };

    // 1. A create with an approved step asks; one whose step needs no
    // approval asks nothing.
    let (status, answer) = harness
        .send(req("POST", "/api/workflows", Some(workflow(true))))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let mut plain = workflow(false);
    plain["steps"][0]["exec_args"] = json!(["s3", "ls"]);
    let (status, answer) = harness
        .send(req("POST", "/api/workflows", Some(plain)))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    let (status, answer) = harness
        .send(req("POST", "/api/workflows", Some(workflow(true))).code(&harness.codes[0]))
        .await;
    assert!(!asks(status, &answer), "{status} {answer}");
    assert_eq!(answer["success"], true, "{answer}");
    let created = answer["data"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        stored_step(&harness, &created).await["exec_unmodelled_args_approved"],
        true
    );

    // 2. The wizard's bundle asks the same.
    let bundle = json!({ "workflow": workflow(true) });
    let (status, answer) = harness
        .send(req(
            "POST",
            "/api/workflows/bundle/human",
            Some(bundle.clone()),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(req("POST", "/api/workflows/bundle/human", Some(bundle)).code(&harness.codes[1]))
        .await;
    assert_eq!(answer["success"], true, "{status} {answer}");
    // An approved step in a child workflow of the bundle asks too.
    let mut child = workflow(true);
    child["bundle_id"] = json!("child");
    let mut parent = workflow(false);
    parent["steps"][0]["exec_args"] = json!(["s3", "ls"]);
    let (status, answer) = harness
        .send(req(
            "POST",
            "/api/workflows/bundle/human",
            Some(json!({ "workflow": parent, "child_workflows": [child] })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");

    // 3. An approved agent step moved to the failure steps asks; with the
    // code its line is still the agent's.
    let id = agent_written_workflow(&harness, true).await;
    let path = format!("/api/workflows/{id}");
    let step = stored_step(&harness, &id).await;
    let moved = json!({
        "steps": [{
            "name": "version", "step_type": {"type": "Exec"}, "exec_command": "aws",
            "exec_args": ["--version"]
        }],
        "on_failure": [step]
    });
    let (status, answer) = harness.send(req("PUT", &path, Some(moved.clone()))).await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(req("PUT", &path, Some(moved)).code(&harness.codes[2]))
        .await;
    assert_eq!(answer["success"], true, "{status} {answer}");
    let stored = failure_step(&harness, &id).await;
    assert_eq!(stored["exec_unmodelled_args_approved"], true, "{stored}");
    assert_eq!(stored["exec_agent_lines"], json!(["main"]), "{stored}");

    // 4. An approved agent step with one argument changed asks, by PUT and by
    // the step PATCH; nothing is written.
    let id = agent_written_workflow(&harness, true).await;
    let path = format!("/api/workflows/{id}");
    let edited_args = json!(["s3", "ls", "--no-cli-pager", "{{x}}"]);
    let mut edited = stored_step(&harness, &id).await;
    edited["exec_args"] = edited_args.clone();
    let (status, answer) = harness
        .send(req("PUT", &path, Some(json!({ "steps": [edited] }))))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    let (status, answer) = harness
        .send(req(
            "PATCH",
            &format!("{path}/step"),
            Some(json!({
                "step_name": "list",
                "fields": {
                    "exec_args": edited_args,
                    "exec_unmodelled_args_approved": true
                }
            })),
        ))
        .await;
    assert!(asks(status, &answer), "{status} {answer}");
    assert_eq!(
        stored_step(&harness, &id).await["exec_args"],
        json!(["s3", "ls", "{{x}}"])
    );
}

const ELEVATION_ROOM: &str = "disc-elevation";
const OPERATOR_TOKEN: &str = "operator-token-never-sent-here";

/// Kronn's Docker elevation cards for `count` runs of project `p1`, one room.
async fn elevation_cards(harness: &Harness, count: i64) -> Vec<String> {
    harness
        .state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at) \
                 VALUES ('p1', 'demo-node', '/nowhere/p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at) \
                 VALUES (?1, 'D', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [ELEVATION_ROOM],
            )?;
            let mut cards = Vec::new();
            for number in 0..count {
                let task = format!("task-elevation-{number}");
                conn.execute(
                    "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at) \
                     VALUES (?1, ?2, 'T', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    rusqlite::params![task, 23330 + number],
                )?;
                let mut input = kronn::models::LaunchSingleTaskInput::new(task, ELEVATION_ROOM);
                input.project_id = Some("p1".into());
                let actor = kronn::models::OrchestrationActor {
                    kind: kronn::models::PlanningActorKind::Backend,
                    id: Some("orchestrator".into()),
                    session_id: None,
                    source_message_id: None,
                    token_declared: false,
                };
                let exec = kronn::db::orchestration::launch_single_task(conn, &input, &actor)?
                    .execution
                    .id;
                kronn::db::orchestration::post_docker_elevation_card(conn, &exec)?;
                cards.push(conn.query_row(
                    "SELECT id FROM discussion_questions WHERE source_message_id LIKE ?1",
                    [format!(
                        "{}{exec}:%",
                        kronn::db::orchestration::DOCKER_ELEVATION_PREFIX
                    )],
                    |row| row.get(0),
                )?);
            }
            Ok(cards)
        })
        .await
        .unwrap()
}

/// The project's validations access and the room's Docker capability.
async fn docker_reach(harness: &Harness) -> (String, bool) {
    harness
        .state
        .db
        .with_conn(|conn| {
            Ok((
                kronn::db::projects::validations_access(conn, "p1")?
                    .as_str()
                    .to_owned(),
                kronn::db::projects::discussion_capability_granted(
                    conn,
                    ELEVATION_ROOM,
                    "validations_docker",
                )?,
            ))
        })
        .await
        .unwrap()
}

fn answering(card: &str, choice: &str, key: &str) -> Req {
    req(
        "POST",
        &format!("/api/discussions/{ELEVATION_ROOM}/questions/{card}/answer"),
        Some(json!({"selected_option_ids": [choice], "idempotency_key": key})),
    )
}

/// KT-2332 round 3 — with auth off (the Docker default), an answer to Kronn's
/// elevation card that opens Docker needs what a destructive route needs: a
/// LAN peer without the operator token is refused before any code is checked,
/// enrolled or not, and nothing is granted. The token, or the loopback owner,
/// still opens it; refusing stays open to everyone.
#[tokio::test]
async fn opening_docker_from_a_card_needs_a_local_caller_or_the_token() {
    if crate::own_process::delegated(
        module_path!(),
        "opening_docker_from_a_card_needs_a_local_caller_or_the_token",
    ) {
        return;
    }
    for enrolled in [true, false] {
        let harness = Harness::new(enrolled).await;
        harness.state.config.write().await.server.auth_enabled = false;
        let left = || {
            kronn::core::trust_proof::status(harness.data.path(), 0)
                .unwrap()
                .recovery_codes_left
        };
        let with_code = |request: Req, index: usize| {
            if enrolled {
                request.code(&harness.codes[index])
            } else {
                request
            }
        };
        let cards = elevation_cards(&harness, 3).await;

        for choice in ["project", "discussion"] {
            let (status, refused) = harness
                .send(with_code(answering(&cards[0], choice, "lan"), 0).by_lan_peer())
                .await;
            assert_eq!(status, 401, "enrolled={enrolled} {choice}: {refused}");
        }
        assert_eq!(docker_reach(&harness).await, ("sandbox".to_owned(), false));
        if enrolled {
            assert_eq!(left(), 10, "no code checked for a refused peer");
        }
        let (status, denied) = harness
            .send(answering(&cards[2], "deny", "lan-deny").by_lan_peer())
            .await;
        assert_eq!(status, 200, "enrolled={enrolled}: {denied}");

        let (status, answer) = harness
            .send(
                with_code(answering(&cards[0], "discussion", "token"), 0)
                    .by_lan_peer()
                    .bearer(OPERATOR_TOKEN),
            )
            .await;
        assert_eq!(status, 200, "enrolled={enrolled}: {answer}");
        assert!(docker_reach(&harness).await.1, "the token opens it");
        let (status, answer) = harness
            .send(with_code(answering(&cards[1], "project", "local"), 1))
            .await;
        assert_eq!(status, 200, "enrolled={enrolled}: {answer}");
        assert_eq!(
            docker_reach(&harness).await.0,
            "docker",
            "loopback opens it"
        );
        if enrolled {
            assert_eq!(left(), 8);
        }
    }
}

/// KT-2332 round 3 — a replay meets the guard of the write: « project » is
/// answered with the code, the project is lowered back to the sandbox (a strict
/// lowering, no code), and the identical answer is sent again without a code.
/// The replay answers the card as it stands and opens nothing.
#[tokio::test]
async fn a_replayed_grant_after_a_lowering_opens_nothing() {
    if crate::own_process::delegated(
        module_path!(),
        "a_replayed_grant_after_a_lowering_opens_nothing",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let left = || {
        kronn::core::trust_proof::status(harness.data.path(), 0)
            .unwrap()
            .recovery_codes_left
    };
    let card = elevation_cards(&harness, 1).await.remove(0);

    let (status, answer) = harness
        .send(answering(&card, "project", "once").code(&harness.codes[0]))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(docker_reach(&harness).await, ("docker".to_owned(), false));
    let (status, lowered) = harness
        .send(req(
            "PUT",
            "/api/projects/p1/validations-access",
            Some(json!({"access": "sandbox"})),
        ))
        .await;
    assert_eq!(status, 200, "{lowered}");
    assert_eq!(left(), 9);

    let (status, replayed) = harness.send(answering(&card, "project", "once")).await;
    assert_eq!(status, 200, "{replayed}");
    assert_eq!(
        docker_reach(&harness).await,
        ("sandbox".to_owned(), false),
        "the replay grants nothing"
    );
    assert_eq!(left(), 9, "and spends no code");
}

/// This process runs in Docker, its ports published on `publish` (`KRONN_BIND`;
/// `None` is the compose default).
fn in_docker(publish: Option<&str>) {
    kronn::core::child_env::set_var("KRONN_IN_DOCKER", "1");
    match publish {
        Some(publish) => kronn::core::child_env::set_var("KRONN_BIND", publish),
        None => kronn::core::child_env::remove_var("KRONN_BIND"),
    }
}

/// KT-2332 round 4 — in Docker a LAN peer reaches the backend through nginx,
/// whose own address is in the bridge range. With a publish wider than
/// loopback the peer is not local, auth off or on: the card's « project » and
/// a destructive route are refused, and so is a container that skips nginx.
/// The operator token still opens both.
#[tokio::test]
async fn in_docker_a_lan_peer_behind_the_gateway_is_not_local() {
    if crate::own_process::delegated(
        module_path!(),
        "in_docker_a_lan_peer_behind_the_gateway_is_not_local",
    ) {
        return;
    }
    in_docker(Some("0.0.0.0"));
    for auth_enabled in [false, true] {
        let harness = Harness::new(false).await;
        harness.state.config.write().await.server.auth_enabled = auth_enabled;
        let card = elevation_cards(&harness, 1).await.remove(0);

        let (status, refused) = harness
            .send(answering(&card, "project", "lan").through_nginx("192.168.1.20"))
            .await;
        assert_eq!(status, 401, "auth={auth_enabled}: {refused}");
        if !auth_enabled {
            assert_eq!(refused["error_code"], "local_or_token_required");
        }
        for (request, who) in [
            (
                req("POST", "/api/agents/uninstall", Some(json!({}))).through_nginx("192.168.1.20"),
                "LAN peer",
            ),
            (
                req("POST", "/api/agents/uninstall", Some(json!({}))).by_sibling_container(),
                "sibling container",
            ),
        ] {
            let (status, refused) = harness.send(request).await;
            assert_eq!(status, 401, "auth={auth_enabled} {who}: {refused}");
        }
        if auth_enabled {
            let (status, read) = harness
                .send(req("GET", "/api/projects", None).through_nginx("192.168.1.20"))
                .await;
            assert_eq!(status, 401, "no auth bypass: {read}");
        }
        assert_eq!(docker_reach(&harness).await, ("sandbox".to_owned(), false));

        let (status, answer) = harness
            .send(
                answering(&card, "project", "token")
                    .through_nginx("192.168.1.20")
                    .bearer(OPERATOR_TOKEN),
            )
            .await;
        assert_eq!(status, 200, "auth={auth_enabled}: {answer}");
        assert_eq!(docker_reach(&harness).await.0, "docker");
    }
}

/// KT-2332 round 4 — with a loopback-only publish, only this host reaches
/// nginx: Docker Engine names it by the bridge gateway, Docker Desktop by its
/// own. Either is the owner, auth on, for a read and for the card's
/// « project »; a public address never is.
#[tokio::test]
async fn in_docker_the_owner_behind_a_loopback_publish_stays_local() {
    if crate::own_process::delegated(
        module_path!(),
        "in_docker_the_owner_behind_a_loopback_publish_stays_local",
    ) {
        return;
    }
    for publish in [Some("127.0.0.1"), None] {
        in_docker(publish);
        let harness = Harness::new(false).await;
        let cards = elevation_cards(&harness, 2).await;
        for (card, gateway) in cards.iter().zip(["172.18.0.1", "192.168.65.1"]) {
            let (status, read) = harness
                .send(req("GET", "/api/projects", None).through_nginx(gateway))
                .await;
            assert_eq!(status, 200, "{publish:?} {gateway}: {read}");
            let (status, answer) = harness
                .send(answering(card, "project", gateway).through_nginx(gateway))
                .await;
            assert_eq!(status, 200, "{publish:?} {gateway}: {answer}");
        }
        assert_eq!(docker_reach(&harness).await.0, "docker");
        let (status, read) = harness
            .send(req("GET", "/api/projects", None).through_nginx("203.0.113.7"))
            .await;
        assert_eq!(status, 401, "{publish:?}: {read}");
    }
}

/// KT-2332 round 4 — with auth off a LAN peer reaches a protected read; its
/// codes are refused before they are checked, so its wrong guesses never lock
/// the owner out.
#[tokio::test]
async fn a_strangers_wrong_codes_on_a_protected_route_never_lock_the_owner_out() {
    if crate::own_process::delegated(
        module_path!(),
        "a_strangers_wrong_codes_on_a_protected_route_never_lock_the_owner_out",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    harness.state.config.write().await.server.auth_enabled = false;
    for _ in 0..=kronn::core::trust_proof::MAX_FAILURES {
        let (status, refused) = harness
            .send(
                req("GET", "/api/config/export", None)
                    .code("000000")
                    .by_lan_peer(),
            )
            .await;
        assert_eq!(status, 401, "{refused}");
        assert_eq!(refused["error_code"], "local_or_token_required");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let status = kronn::core::trust_proof::status(harness.data.path(), now).unwrap();
    assert_eq!(status.locked_for_secs, 0);
    let (status, done) = harness
        .send(req("GET", "/api/config/export", None).code(&harness.codes[0]))
        .await;
    assert!(
        !asks(status, &done) && status != 429 && status != 401,
        "{status} {done}"
    );
}

/// The stored token can no longer be read (the key is fine): auth is locked.
async fn lock_auth(harness: &Harness) {
    let mut config = harness.state.config.write().await;
    config.server.auth_locked = true;
    config.server.auth_token = None;
}

/// KT-2332 round 5 — while auth is locked the owner at this machine sets a new
/// token with their code, the way the locked screen does: the call asks, the
/// code buys a grant for it, the call is sent again with the grant. A code sent
/// with the call works too. A LAN peer buys no grant.
#[tokio::test]
async fn a_locked_auth_regenerates_the_token_with_the_owners_code() {
    if crate::own_process::delegated(
        module_path!(),
        "a_locked_auth_regenerates_the_token_with_the_owners_code",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let path = "/api/config/auth-token/regenerate";

    lock_auth(&harness).await;
    let (status, body) = harness
        .send(req("POST", path, None).code(&harness.codes[0]))
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(body["data"].as_str().is_some_and(|token| !token.is_empty()));
    assert!(!harness.state.config.read().await.server.auth_locked);

    lock_auth(&harness).await;
    let (status, asked) = harness.send(req("POST", path, None)).await;
    assert!(asks(status, &asked), "{status} {asked}");
    let mint = |code: &str| {
        req(
            "POST",
            "/api/trust/grants",
            Some(json!({"method": "POST", "path": path, "code": code})),
        )
    };
    let (status, refused) = harness.send(mint(&harness.codes[1]).by_lan_peer()).await;
    assert_eq!(status, 423, "{refused}");
    let (status, minted) = harness.send(mint(&harness.codes[1])).await;
    assert_eq!(status, 200, "{minted}");
    let grant = minted["data"]["grant"].as_str().unwrap().to_owned();
    let (status, body) = harness.send(req("POST", path, None).grant(&grant)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["success"], true, "{body}");
    let config = harness.state.config.read().await;
    assert!(!config.server.auth_locked);
    assert!(config.server.auth_token.is_some());
}

/// KT-2332 round 5 — the full-access switch checks its own code, so the gate
/// lets it through: with auth off a token-less LAN peer must not reach it,
/// enrolled (its guesses would lock the owner out) or not (it would lift an
/// agent's confinement). The owner still turns it on from this machine.
#[tokio::test]
async fn a_strangers_full_access_switch_is_refused_and_locks_nothing() {
    if crate::own_process::delegated(
        module_path!(),
        "a_strangers_full_access_switch_is_refused_and_locks_nothing",
    ) {
        return;
    }
    let claude = kronn::models::AgentType::ClaudeCode;
    let switch = |on: bool| {
        req(
            "POST",
            "/api/config/agent-access",
            Some(json!({"agent": "ClaudeCode", "full_access": on, "acknowledged_risks": true})),
        )
    };
    for enrolled in [true, false] {
        let harness = Harness::new(enrolled).await;
        harness.state.config.write().await.server.auth_enabled = false;
        for _ in 0..=kronn::core::trust_proof::MAX_FAILURES {
            for request in [switch(true).code("000000"), switch(true), switch(false)] {
                let (status, refused) = harness.send(request.by_lan_peer()).await;
                assert_eq!(status, 401, "enrolled={enrolled}: {refused}");
            }
        }
        if enrolled {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let status = kronn::core::trust_proof::status(harness.data.path(), now).unwrap();
            assert_eq!(status.locked_for_secs, 0);
        }
        assert!(!harness
            .state
            .config
            .read()
            .await
            .agents
            .full_access_for(&claude));

        let owner = if enrolled {
            switch(true).code(&harness.codes[0])
        } else {
            switch(true)
        };
        let (status, done) = harness.send(owner).await;
        assert_eq!(status, 200, "enrolled={enrolled}: {done}");
        assert_eq!(done["success"], true, "enrolled={enrolled}: {done}");
        assert!(harness
            .state
            .config
            .read()
            .await
            .agents
            .full_access_for(&claude));
    }
}

/// KT-2332 round 5 — in Docker only nginx, a private peer, names the client:
/// a public socket peer, or none, claiming `X-Real-IP: 127.0.0.1` is not
/// local, nor is a request with two `X-Real-IP` headers. The bridge gateway
/// through nginx stays the owner under a loopback publish.
#[tokio::test]
async fn in_docker_x_real_ip_is_believed_only_from_nginx() {
    if crate::own_process::delegated(
        module_path!(),
        "in_docker_x_real_ip_is_believed_only_from_nginx",
    ) {
        return;
    }
    in_docker(Some("127.0.0.1"));
    let harness = Harness::new(false).await;
    let read = || req("GET", "/api/projects", None);
    for (request, who) in [
        (
            read().claiming_x_real_ip([203, 0, 113, 7], "127.0.0.1"),
            "public socket",
        ),
        (
            read().claiming_x_real_ip([100, 64, 0, 1], "127.0.0.1"),
            "tailnet socket",
        ),
        (
            {
                let mut request = read().without_socket();
                request.headers.push(("x-real-ip", "127.0.0.1".to_owned()));
                request
            },
            "no socket",
        ),
        (
            read().through_nginx("127.0.0.1").through_nginx("127.0.0.1"),
            "two headers",
        ),
    ] {
        let (status, refused) = harness.send(request).await;
        assert_eq!(status, 401, "{who}: {refused}");
    }
    let (status, owner) = harness.send(read().through_nginx("172.18.0.1")).await;
    assert_eq!(status, 200, "{owner}");
}

/// KT-2369 (D19) — a P2P instance with an address, a private room `room-a`, an
/// accepted contact Mallory, and `room-b` that a deleted contact of Mallory's
/// invite code was a member of: (Mallory's id, invite code, pairing secret).
async fn seed_contact_grants(harness: &Harness) -> (String, String, String) {
    {
        let mut config = harness.state.config.write().await;
        config.server.p2p_enabled = true;
        config.server.domain = Some("127.0.0.1".into());
        config.server.runtime_port = Some(4321);
        config.server.pseudo = Some("Owner".into());
    }
    harness.state.p2p.set(true);
    let code = "kronn:Mallory@127.0.0.1:4999".to_string();
    let secret = "ef".repeat(32);
    let (c, s) = (code.clone(), secret.clone());
    harness
        .state
        .db
        .with_conn(move |conn| {
            for (id, members) in [
                ("room-a", "[]".to_string()),
                (
                    "room-b",
                    serde_json::to_string(&[kronn::db::contacts::deleted_member(&c)])?,
                ),
            ] {
                conn.execute(
                    "INSERT INTO discussions (id, title, agent, language, participants_json,
                     created_at, updated_at, message_count, workspace_mode, no_agent,
                     shared_id, shared_with_json)
                     VALUES (?1, 'Private room', 'ClaudeCode', 'fr', '[]', datetime('now'),
                     datetime('now'), 0, 'Direct', 1,
                     CASE WHEN ?2 = '[]' THEN NULL ELSE 's-' || ?1 END, ?2)",
                    rusqlite::params![id, members],
                )?;
            }
            let now = chrono::Utc::now();
            kronn::db::contacts::insert_contact(
                conn,
                &kronn::models::Contact {
                    id: "c-mallory".into(),
                    pseudo: "Mallory".into(),
                    avatar_email: None,
                    kronn_url: "http://127.0.0.1:4999".into(),
                    invite_code: c.clone(),
                    status: "pending".into(),
                    created_at: now,
                    updated_at: now,
                },
            )?;
            kronn::db::contacts::set_pairing_secrets(
                conn,
                "c-mallory",
                &kronn::db::contacts::hash_secret(&s),
                &s,
            )?;
            kronn::db::contacts::update_contact_status(conn, "c-mallory", "accepted")?;
            Ok(())
        })
        .await
        .unwrap();
    // Dialled at its address, where its pairing held: a give-back may go to it.
    harness
        .state
        .peer_links
        .prove_outbound("c-mallory", &kronn::db::contacts::hash_secret(&secret));
    ("c-mallory".into(), code, secret)
}

/// A Kronn that answers every request `200 {"ok": true, "success": false}`:
/// reachable, and it refuses every pairing.
fn refusing_peer() -> SocketAddr {
    use std::io::{Read, Write};
    static PEER: std::sync::OnceLock<SocketAddr> = std::sync::OnceLock::new();
    *PEER.get_or_init(|| {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut request = Vec::new();
                    let mut chunk = [0u8; 4096];
                    // Headers, then as many body bytes as they announce.
                    let body_at = loop {
                        let Ok(n) = stream.read(&mut chunk) else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        request.extend_from_slice(&chunk[..n]);
                        if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                            break at + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&request[..body_at]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    while request.len() < body_at + length {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let body = r#"{"ok":true,"success":false,"error":"Pairing refused"}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                         content-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                });
            }
        });
        addr
    })
}

/// The grants of access to another Kronn, each with a request that passes
/// every check.
fn contact_grants() -> [(&'static str, &'static str, Value); 4] {
    [
        ("POST", "/api/contacts/pairing-offer", json!({})),
        (
            "POST",
            "/api/contacts",
            json!({ "invite_code": format!(
                "kronn:Peer@127.0.0.1:{}#{}",
                refusing_peer().port(),
                "ab".repeat(32)
            ) }),
        ),
        (
            "POST",
            "/api/discussions/room-a/share",
            json!({ "contact_ids": ["c-mallory"] }),
        ),
        ("POST", "/api/contacts/c-mallory/give-back", json!({})),
    ]
}

/// KT-2369 (D19) — with an authenticator enrolled, every grant of access to a
/// contact asks for the code once: a pairing code handed out, a contact added,
/// a discussion shared, a deleted contact's discussions given back. Taking
/// access back (a contact deleted, a share removed), a ping, and the peer's own
/// pairing route stay free.
#[tokio::test]
async fn kt2369_contact_grants_ask_for_the_code_and_the_rest_stays_open() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_contact_grants_ask_for_the_code_and_the_rest_stays_open",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    for (index, (method, path, body)) in contact_grants().into_iter().enumerate() {
        let (status, refused) = harness.send(req(method, path, Some(body.clone()))).await;
        assert!(
            asks(status, &refused),
            "{method} {path}: {status} {refused}"
        );
        let (status, answer) = harness
            .send(req(method, path, Some(body)).code(&harness.codes[index]))
            .await;
        assert!(
            !asks(status, &answer),
            "{method} {path} with the code: {status} {answer}"
        );
    }
    let members = harness
        .state
        .db
        .with_conn(|conn| {
            Ok(kronn::db::discussions::get_discussion(conn, "room-b")?
                .unwrap()
                .shared_with)
        })
        .await
        .unwrap();
    assert_eq!(
        members,
        vec!["c-mallory".to_string()],
        "the give-back gave nothing"
    );
    let free = [
        ("DELETE", "/api/contacts/c1", None),
        ("GET", "/api/contacts/c1/ping", None),
        ("DELETE", "/api/discussions/d1/share/c1", None),
        (
            "POST",
            "/api/contacts/pair",
            Some(json!({
                "from_invite_code": "kronn:Peer@127.0.0.1:1",
                "offer_secret": "ab".repeat(32),
                "reverse_secret": "cd".repeat(32),
            })),
        ),
    ];
    for (method, path, body) in free {
        let (status, answer) = harness.send(req(method, path, body)).await;
        assert!(!asks(status, &answer), "{method} {path}: {status} {answer}");
    }
}

/// Round 2 (review P2) — a grant this side refuses spends no code: the same
/// code then serves a grant that goes through.
#[tokio::test]
async fn kt2369_a_refused_grant_spends_no_code() {
    if crate::own_process::delegated(module_path!(), "kt2369_a_refused_grant_spends_no_code") {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    let code = harness.codes[0].clone();
    for (method, path, body) in [
        ("POST", "/api/contacts", json!({ "invite_code": "garbage" })),
        (
            "POST",
            "/api/contacts/pairing-offer",
            json!({ "contact_id": "ghost" }),
        ),
        (
            "POST",
            "/api/discussions/room-a/share",
            json!({ "contact_ids": ["nobody"] }),
        ),
        ("POST", "/api/contacts/ghost/give-back", json!({})),
    ] {
        let (status, refused) = harness
            .send(req(method, path, Some(body)).code(&code))
            .await;
        assert!(
            !asks(status, &refused) && refused["success"] == false,
            "{method} {path}: {status} {refused}"
        );
    }
    let (status, offer) = harness
        .send(req("POST", "/api/contacts/pairing-offer", Some(json!({}))).code(&code))
        .await;
    assert_eq!(
        offer["success"], true,
        "the code was spent: {status} {offer}"
    );
}

/// Round 2 (review P2) — a grant is a person's act: an agent's bridge token is
/// refused on each grant route even with a valid code, and that code stays
/// unspent for the person.
#[tokio::test]
async fn kt2369_a_bridge_token_is_refused_a_grant_even_with_a_valid_code() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_a_bridge_token_is_refused_a_grant_even_with_a_valid_code",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    let guard = bridge();
    let token = guard.value().to_owned();
    for (index, (method, path, body)) in contact_grants().into_iter().enumerate() {
        let code = harness.codes[index].clone();
        let (status, refused) = harness
            .send(
                req(method, path, Some(body.clone()))
                    .bearer(&token)
                    .code(&code),
            )
            .await;
        assert_eq!(status, 403, "{method} {path}: {refused}");
        assert!(
            refused["error"].as_str().unwrap().contains("bridge token"),
            "{method} {path}: {refused}"
        );
        let (status, answer) = harness
            .send(req(method, path, Some(body)).code(&code))
            .await;
        assert!(
            !asks(status, &answer),
            "{method} {path}: the bridge token spent the code: {status} {answer}"
        );
    }
}

/// Round 2 (review P1) — a join code, even one an agent's bridge token minted,
/// grants nothing: a contact claiming it for a room not shared with it gets
/// the room's refusal, and the room's members stay as they were.
#[tokio::test]
async fn kt2369_a_join_code_minted_by_an_agent_shares_nothing() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_a_join_code_minted_by_an_agent_shares_nothing",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let (cid, code, secret) = seed_contact_grants(&harness).await;
    let guard = bridge();
    let token = guard.value().to_owned();
    let (status, invite) = harness
        .send(req("POST", "/api/discussions/room-a/invite-peer", None).bearer(&token))
        .await;
    assert_eq!(invite["success"], true, "{status} {invite}");
    let join = invite["data"]["token"].as_str().unwrap().to_owned();
    let claim = kronn::api::disc_invite::ClaimByTokenRequest::signed(&join, &code, &secret);
    let (status, claimed) = harness
        .send(
            req(
                "POST",
                "/api/disc/claim-by-token",
                Some(serde_json::to_value(&claim).unwrap()),
            )
            .without_socket(),
        )
        .await;
    assert_eq!(
        claimed["error"],
        kronn::api::disc_invite::NOT_SHARED_BY_HOST,
        "{status} {claimed}"
    );
    assert_eq!(claimed["error_code"], "room_not_shared", "{claimed}");
    let members = harness
        .state
        .db
        .with_conn(|conn| {
            Ok(kronn::db::discussions::get_discussion(conn, "room-a")?
                .unwrap()
                .shared_with)
        })
        .await
        .unwrap();
    assert!(
        !members.contains(&cid),
        "room-a was shared with a contact, no authenticator code asked"
    );
}

/// Review round 3c (item 6, owner rule) — with no authenticator enrolled,
/// nothing that worked before is refused: a join code claimed by an accepted
/// contact shares its room with that contact, as in 0.15.3. The answer carries
/// the host's proof, which the claimer checks with the pairing it holds.
#[tokio::test]
async fn kt2369_without_an_authenticator_a_join_code_shares_its_room_as_before() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_without_an_authenticator_a_join_code_shares_its_room_as_before",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let (cid, code, secret) = seed_contact_grants(&harness).await;
    let guard = bridge();
    let token = guard.value().to_owned();
    let (status, invite) = harness
        .send(req("POST", "/api/discussions/room-a/invite-peer", None).bearer(&token))
        .await;
    assert_eq!(invite["success"], true, "{status} {invite}");
    let join = invite["data"]["token"].as_str().unwrap().to_owned();
    let claim = kronn::api::disc_invite::ClaimByTokenRequest::signed(&join, &code, &secret);
    let (status, claimed) = harness
        .send(
            req(
                "POST",
                "/api/disc/claim-by-token",
                Some(serde_json::to_value(&claim).unwrap()),
            )
            .without_socket(),
        )
        .await;
    assert_eq!(claimed["success"], true, "{status} {claimed}");
    let answer: kronn::api::disc_invite::ClaimByTokenResponse =
        serde_json::from_value(claimed["data"].clone()).unwrap();
    assert!(answer.found, "{claimed}");
    assert!(
        kronn::core::peer_links::answer_holds(
            Some(&kronn::db::contacts::hash_secret(&secret)),
            kronn::core::peer_links::CLAIM_ROUTE,
            &claim.nonce,
            &answer.digest(),
            &answer.proof,
        ),
        "the host's answer carries no proof the claimer can check: {claimed}"
    );
    let members = harness
        .state
        .db
        .with_conn(|conn| {
            Ok(kronn::db::discussions::get_discussion(conn, "room-a")?
                .unwrap()
                .shared_with)
        })
        .await
        .unwrap();
    assert_eq!(members, vec![cid], "the join code did not share its room");
}

/// Review round 3c (item 3, R2-S1) — adding a contact reaches it first with a
/// request that grants nothing: an unreachable peer is refused before the
/// code is asked, and that code still serves the next grant.
#[tokio::test]
async fn kt2370_an_unreachable_peer_spends_no_code() {
    if crate::own_process::delegated(module_path!(), "kt2370_an_unreachable_peer_spends_no_code") {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    let code = harness.codes[0].clone();
    let pairing = format!("kronn:Peer@127.0.0.1:1#{}", "ab".repeat(32));
    let (status, added) = harness
        .send(
            req(
                "POST",
                "/api/contacts",
                Some(json!({ "invite_code": pairing })),
            )
            .code(&code),
        )
        .await;
    assert_eq!(
        added["error_code"], "contact_peer_unreachable",
        "{status} {added}"
    );
    let (status, again) = harness
        .send(req("POST", "/api/contacts/pairing-offer", Some(json!({}))).code(&code))
        .await;
    assert_eq!(
        again["success"], true,
        "the refused add spent the code: {status} {again}"
    );
}

/// Review round 3c (item 7) — a chat with a contact is one call that asks for
/// the code before it writes anything: refused, or asked by an agent, it
/// leaves no discussion; given the code, one discussion, already shared with
/// the contact, with no agent.
#[tokio::test]
async fn kt2371_a_chat_is_created_already_shared_once_the_code_is_given() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2371_a_chat_is_created_already_shared_once_the_code_is_given",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    let count = || {
        let state = harness.state.clone();
        async move {
            state
                .db
                .with_conn(|conn| {
                    Ok(
                        conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| {
                            row.get::<_, i64>(0)
                        })?,
                    )
                })
                .await
                .unwrap()
        }
    };
    let before = count().await;
    let (status, asked) = harness
        .send(req("POST", "/api/contacts/c-mallory/chat", None))
        .await;
    assert!(asks(status, &asked), "{status} {asked}");
    let (status, unknown) = harness
        .send(req("POST", "/api/contacts/ghost/chat", None).code(&harness.codes[0]))
        .await;
    assert_eq!(unknown["success"], false, "{status} {unknown}");
    assert_eq!(unknown["error_code"], "contact_not_found", "{unknown}");
    let guard = bridge();
    let token = guard.value().to_owned();
    let (status, by_agent) = harness
        .send(
            req("POST", "/api/contacts/c-mallory/chat", None)
                .bearer(&token)
                .code(&harness.codes[1]),
        )
        .await;
    assert_eq!(status, 403, "{by_agent}");
    assert_eq!(count().await, before, "a refused chat left a discussion");

    let (status, created) = harness
        .send(req("POST", "/api/contacts/c-mallory/chat", None).code(&harness.codes[0]))
        .await;
    assert_eq!(
        created["success"], true,
        "the code was spent: {status} {created}"
    );
    let id = created["data"].as_str().unwrap().to_owned();
    assert_eq!(count().await, before + 1);
    let (title, members, no_agent, shared) = harness
        .state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT title, shared_with_json, no_agent, shared_id IS NOT NULL
                 FROM discussions WHERE id = ?1",
                [&id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, bool>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )?)
        })
        .await
        .unwrap();
    assert!(title.ends_with(" — Mallory"), "{title}");
    assert_eq!(members, r#"["c-mallory"]"#);
    assert!(no_agent && shared);
}

/// KT-2410 (review round 5, S2) — « Chat » reopens the chat Kronn 0.15.3 made
/// with the contact button, with no code, and opens it for a contact to
/// re-pair too. With no chat yet, a contact to re-pair is told what to do,
/// and no code is asked.
#[tokio::test]
async fn kt2410_an_existing_chat_opens_with_no_code_even_for_a_contact_to_re_pair() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2410_an_existing_chat_opens_with_no_code_even_for_a_contact_to_re_pair",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    harness
        .state
        .db
        .with_conn(|conn| {
            // No agent, an ordinary shared id, Mallory its only member: there
            // when the upgrade ran, which lists it once.
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, participants_json,
                 created_at, updated_at, message_count, workspace_mode, no_agent,
                 shared_id, shared_with_json)
                 VALUES ('d-old-chat', 'Chat — Mallory', 'ClaudeCode', 'fr', '[]',
                 datetime('now'), datetime('now'), 0, 'Direct', 1,
                 '9d1c7c52-2f0e-4c39-9d43-3f1a2b8e6c10', '[\"c-mallory\"]')",
                [],
            )?;
            conn.execute(
                "DELETE FROM _migrations WHERE name = '328_legacy_contact_chats'",
                [],
            )?;
            kronn::db::migrations::run(conn)?;
            let now = chrono::Utc::now();
            kronn::db::contacts::insert_contact(
                conn,
                &kronn::models::Contact {
                    id: "c-zoe".into(),
                    pseudo: "Zoe".into(),
                    avatar_email: None,
                    kronn_url: "http://127.0.0.1:4998".into(),
                    invite_code: "kronn:Zoe@127.0.0.1:4998".into(),
                    status: "needs_repair".into(),
                    created_at: now,
                    updated_at: now,
                },
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, opened) = harness
        .send(req("POST", "/api/contacts/c-mallory/chat", None))
        .await;
    assert_eq!(opened["data"], "d-old-chat", "{status} {opened}");
    harness
        .state
        .db
        .with_conn(|conn| {
            kronn::db::contacts::update_contact_status(conn, "c-mallory", "needs_repair")?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, opened) = harness
        .send(req("POST", "/api/contacts/c-mallory/chat", None))
        .await;
    assert_eq!(opened["data"], "d-old-chat", "{status} {opened}");
    let (status, refused) = harness
        .send(req("POST", "/api/contacts/c-zoe/chat", None))
        .await;
    assert!(!asks(status, &refused), "{status} {refused}");
    assert_eq!(refused["error_code"], "contact_needs_repair", "{refused}");
    assert_eq!(refused["error_params"]["contact"], "Zoe", "{refused}");
}

/// KT-2410 — losing the contact while the confirmation is open must not
/// create a discussion or tell the caller that pairing failed.
#[tokio::test]
async fn a_contact_removed_during_chat_confirmation_is_not_found() {
    if crate::own_process::delegated(
        module_path!(),
        "a_contact_removed_during_chat_confirmation_is_not_found",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    seed_contact_grants(&harness).await;
    let state = &harness.state;
    let count = || {
        state.db.with_conn(|conn| {
            Ok(
                conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| {
                    row.get::<_, i64>(0)
                })?,
            )
        })
    };
    let before = count().await.unwrap();
    let result = kronn::api::contacts::start_chat_checked(state, "c-mallory".into(), async {
        let deleted = state
            .db
            .with_conn(|conn| kronn::db::contacts::delete_contact(conn, "c-mallory"))
            .await
            .unwrap();
        assert!(deleted);
        Ok(())
    })
    .await
    .unwrap();
    assert!(!result.success);
    assert_eq!(result.error_code.as_deref(), Some("contact_not_found"));
    assert_eq!(count().await.unwrap(), before);
}

impl Req {
    /// As the Kronn screen sends it.
    fn screen(mut self) -> Self {
        self.headers.push(("sec-fetch-site", "same-origin".into()));
        self
    }

    fn window(mut self, token: &str) -> Self {
        self.headers.push(("x-kronn-code-window", token.to_owned()));
        self
    }

    fn header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_owned()));
        self
    }
}

const REVEAL: &str = "/api/mcps/configs/c1/reveal";
const PLUGIN_EXPORT: &str = "/api/mcps/bundles/export";

fn reveal() -> Req {
    req("POST", REVEAL, Some(json!({})))
}

fn plugin_export() -> Req {
    let body = json!({"include_values": true, "passphrase": "mine", "config_ids": ["c1"]});
    req("POST", PLUGIN_EXPORT, Some(body))
}

impl Harness {
    async fn valid_for(&self, secs: u32) {
        self.state
            .config
            .write()
            .await
            .server
            .strong_code_valid_secs = secs;
    }

    /// What a code typed for `path` answers: a grant, and maybe a window.
    async fn typed(&self, code: usize, path: &str, screen: bool) -> Value {
        let body = json!({"method": "POST", "path": path, "code": self.codes[code]});
        let ask = req("POST", "/api/trust/grants", Some(body));
        let (status, minted) = self.send(if screen { ask.screen() } else { ask }).await;
        assert_eq!(status, 200, "{minted}");
        minted["data"].clone()
    }

    async fn window(&self, code: usize) -> String {
        let minted = self.typed(code, REVEAL, true).await;
        minted["code_window"]["token"].as_str().unwrap().to_owned()
    }

    async fn asked(&self, request: Req) -> bool {
        let (status, body) = self.send(request).await;
        asks(status, &body)
    }
}

/// KT-2152: a code still valid shows a value at once; an export still says it
/// was confirmed; every other protected call takes a new code.
#[tokio::test]
async fn a_code_still_valid_covers_the_listed_calls_only() {
    if crate::own_process::delegated(
        module_path!(),
        "a_code_still_valid_covers_the_listed_calls_only",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let single = harness.typed(0, REVEAL, true).await;
    assert!(single["code_window"].is_null(), "single use by default");
    // The refusal says what a code would be worth on that call.
    let worth = |body: &Value| body["data"].clone();
    let (_, refused) = harness.send(reveal().screen()).await;
    assert_eq!(
        worth(&refused),
        json!({"valid_for_secs": 0, "covered": "show"})
    );
    let (_, refused) = harness.send(plugin_export().screen()).await;
    assert_eq!(worth(&refused)["covered"], "confirm");
    let (_, refused) = harness
        .send(req("POST", "/api/setup/reset", Some(json!({}))))
        .await;
    assert!(worth(&refused)["covered"].is_null(), "{refused}");

    harness.valid_for(120).await;
    let minted = harness.typed(1, REVEAL, true).await;
    assert_eq!(minted["code_window"]["valid_for_secs"], 120);
    let token = minted["code_window"]["token"].as_str().unwrap();
    for _ in 0..2 {
        assert!(!harness.asked(reveal().screen().window(token)).await);
    }
    assert!(harness.asked(plugin_export().screen().window(token)).await);
    let confirmed = || {
        plugin_export()
            .screen()
            .window(token)
            .header("x-kronn-code-window-confirmed", "1")
    };
    assert!(!harness.asked(confirmed()).await);

    for (method, path, body) in families() {
        if kronn::core::strong_window::covered(method, path).is_some() {
            continue;
        }
        let request = req(method, path, body)
            .screen()
            .window(token)
            .header("x-kronn-code-window-confirmed", "1");
        assert!(harness.asked(request).await, "{method} {path}");
    }

    // A code typed for a call that always takes a new one opens nothing.
    let other = harness.typed(2, "/api/setup/reset", true).await;
    assert!(other["code_window"].is_null());
    // The window is no code: it buys no grant.
    let body = json!({"method": "POST", "path": REVEAL});
    let mint = req("POST", "/api/trust/grants", Some(body));
    assert!(harness.asked(mint.screen().window(token)).await);

    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 100))
        .await
        .unwrap();
    let used = journal
        .iter()
        .filter(|line| line.detail.contains("still valid"))
        .count();
    assert_eq!(used, 3, "each use is journalled: {journal:?}");
    assert!(!format!("{journal:?}").contains(token));
}

/// KT-2713: approving commands takes one code while it stays valid, and still a
/// confirmation for each save.
#[tokio::test]
async fn a_code_still_valid_confirms_the_approval_of_a_command() {
    if crate::own_process::delegated(
        module_path!(),
        "a_code_still_valid_confirms_the_approval_of_a_command",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    harness.valid_for(120).await;
    let workflow = |name: &str| {
        let step = json!({
            "name": "list", "step_type": {"type": "Exec"}, "exec_command": "aws",
            "exec_args": ["s3", "ls", "{{x}}"], "exec_unmodelled_args_approved": true,
        });
        let body = json!({
            "name": name, "project_id": null, "trigger": {"type": "Manual"},
            "steps": [step], "exec_allowlist": ["aws"],
        });
        req("POST", "/api/workflows", Some(body))
    };
    let minted = harness.typed(0, "/api/workflows", true).await;
    let token = minted["code_window"]["token"].as_str().unwrap();
    let confirmed = |request: Req| {
        request
            .window(token)
            .header("x-kronn-code-window-confirmed", "1")
    };
    assert!(harness.asked(workflow("a").screen().window(token)).await);
    let reading = harness.window(1).await;
    let borrowed = workflow("r").screen().window(&reading);
    let borrowed = borrowed.header("x-kronn-code-window-confirmed", "1");
    assert!(
        harness.asked(borrowed).await,
        "a code typed to read a value"
    );
    assert!(!harness.asked(reveal().screen().window(token)).await);
    assert!(harness.asked(confirmed(workflow("b"))).await, "a script");
    let marked = confirmed(workflow("c").screen()).header("x-kronn-agent", "1");
    let (_, answer) = harness.send(marked).await;
    let approved = &answer["data"]["steps"][0]["exec_unmodelled_args_approved"];
    assert_ne!(approved, &json!(true), "an agent: {answer}");
    let mut stale = json!({"steps": [{
        "name": "list", "step_type": {"type": "Exec"}, "exec_command": "aws",
        "exec_args": ["s3", "ls", "{{x}}"], "exec_unmodelled_args_approved": true,
    }]});
    stale["expected_updated_at"] = json!("2020-01-01T00:00:00Z");
    let path = format!("/api/workflows/{}", answer["data"]["id"].as_str().unwrap());
    let (_, refused) = harness
        .send(confirmed(req("PUT", &path, Some(stale)).screen()))
        .await;
    assert_eq!(refused["error_code"], "changed_meanwhile", "{refused}");
    for name in ["d", "e"] {
        let (status, saved) = harness.send(confirmed(workflow(name).screen())).await;
        assert_eq!(status, 200, "{saved}");
        let approved = &saved["data"]["steps"][0]["exec_unmodelled_args_approved"];
        assert_eq!(approved, &json!(true), "{saved}");
    }
}

/// KT-2152: only the screen that typed the code benefits.
#[tokio::test]
async fn an_agent_and_another_tab_are_still_asked_for_a_code() {
    if crate::own_process::delegated(
        module_path!(),
        "an_agent_and_another_tab_are_still_asked_for_a_code",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    harness.valid_for(120).await;
    let token = harness.window(0).await;

    assert!(harness.asked(reveal().screen()).await, "another tab");
    assert!(harness.asked(reveal().screen().window("kcw_guess")).await);
    assert!(harness.asked(reveal().window(&token)).await, "a script");
    let marked = reveal().screen().window(&token);
    assert!(harness.asked(marked.header("x-kronn-agent", "1")).await);
    let bridge = bridge();
    let bearer = format!("Bearer {}", bridge.value());
    for request in [reveal(), plugin_export()] {
        let sent = request
            .screen()
            .window(&token)
            .header("x-kronn-code-window-confirmed", "1")
            .header("authorization", &bearer);
        let (status, body) = harness.send(sent).await;
        assert!(matches!(status, 401 | 403), "{status} {body}");
    }
    let mut stranger = reveal().screen().window(&token);
    stranger.peer = Some(SocketAddr::from(([192, 0, 2, 7], 40404)));
    let (status, body) = harness.send(stranger).await;
    assert!(matches!(status, 401 | 403), "{status} {body}");

    // Neither a script nor a marked agent opens a window with a real code.
    let script = harness.typed(1, REVEAL, false).await;
    assert!(script["code_window"].is_null());
    let body = json!({"method": "POST", "path": REVEAL, "code": harness.codes[2]});
    let mint = req("POST", "/api/trust/grants", Some(body)).screen();
    let (_, minted) = harness.send(mint.header("x-kronn-agent", "1")).await;
    assert!(minted["data"]["code_window"].is_null(), "{minted}");
    assert!(!harness.asked(reveal().screen().window(&token)).await);
}

/// KT-2152: the button, a level change, the authenticator and the setting end it.
#[tokio::test]
async fn a_code_stops_being_valid_when_something_changes() {
    if crate::own_process::delegated(
        module_path!(),
        "a_code_stops_being_valid_when_something_changes",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    harness.valid_for(120).await;

    let token = harness.window(0).await;
    let close = req("DELETE", "/api/trust/code-window", None).screen();
    assert_eq!(harness.send(close.window(&token)).await.0, 200);
    assert!(harness.asked(reveal().screen().window(&token)).await);

    let token = harness.window(1).await;
    harness
        .state
        .db
        .with_conn(|conn| {
            use kronn::models::{TrustLevel, TrustScope};
            kronn::db::trust::set_level(conn, TrustScope::Instance, None, TrustLevel::Trusted, "o")
        })
        .await
        .unwrap();
    assert!(harness.asked(reveal().screen().window(&token)).await);

    let token = harness.window(2).await;
    harness.valid_for(0).await;
    assert!(harness.asked(reveal().screen().window(&token)).await);

    // The setting takes a code, whatever window is open.
    harness.valid_for(120).await;
    let token = harness.window(3).await;
    let set = |secs: u32| {
        let body = json!({"strong_code_valid_secs": secs});
        req("POST", "/api/config/server", Some(body)).screen()
    };
    let windowed = set(300).window(&token);
    let confirmed = windowed.header("x-kronn-code-window-confirmed", "1");
    assert!(harness.asked(confirmed).await);
    let (_, refused) = harness.send(set(901).code(&harness.codes[4])).await;
    assert_eq!(refused["success"], false, "{refused}");
    let (_, saved) = harness.send(set(300).code(&harness.codes[5])).await;
    assert_eq!(saved["success"], true, "{saved}");
    assert!(harness.asked(reveal().screen().window(&token)).await);

    // Declaring a proxy hands out a new API token.
    use kronn::core::strong_window::{epoch, open, remaining};
    let clock = || chrono::Utc::now().timestamp() as u64;
    let token = harness.window(6).await;
    assert!(remaining(&token, 300, clock()) > 0);
    let proxied = json!({
        "exposed": false,
        "tls_terminated_by_proxy": true,
        "public_origin": "https://kronn.example.com",
    });
    let exposure = req("POST", "/api/config/network-exposure", Some(proxied)).screen();
    let (status, answer) = harness.send(exposure.code(&harness.codes[7])).await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer["data"]["issued_auth_token"].is_string(), "{answer}");
    assert_eq!(remaining(&token, 300, clock()), 0);

    let token = open(300, 0, epoch(), false).unwrap();
    kronn::core::trust_proof::disable(harness.data.path()).unwrap();
    assert_eq!(remaining(&token, 300, 0), 0);
}

/// Without an authenticator the duration cannot be prepared for a later one.
#[tokio::test]
async fn the_duration_is_set_only_with_an_authenticator() {
    if crate::own_process::delegated(
        module_path!(),
        "the_duration_is_set_only_with_an_authenticator",
    ) {
        return;
    }
    let harness = Harness::new(false).await;
    let set = req(
        "POST",
        "/api/config/server",
        Some(json!({"strong_code_valid_secs": 60})),
    );
    let (_, refused) = harness.send(set).await;
    assert_eq!(refused["error_code"], "not_enrolled", "{refused}");
}

const KEPT_ONE: &str = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
const KEPT_TWO: &str = "ghp_ZYXWVUTSRQPONMLKJIHGFEDCBA9876543210";
const KEPT_HOOK: &str = "https://example.test/hooks/ada";

impl Harness {
    /// The portable workflow, page and quick items, each holding a secret.
    async fn with_secrets_to_export(mut self) -> Self {
        let (state, _) = crate::api_tests::workflow_portability_fixture().await;
        // The fixture points at its own folder: back to the enrolment of this one.
        kronn::core::child_env::set_var("KRONN_DATA_DIR", self.data.path());
        *state.config.write().await = self.state.config.read().await.clone();
        state
            .db
            .with_conn(|conn| {
                use kronn::models::{NotifyConfig, StepType, WorkflowStep};
                let mut workflow =
                    kronn::db::workflows::get_workflow(conn, "workflow-portable")?.unwrap();
                workflow.steps.push(WorkflowStep {
                    name: "push".into(),
                    step_type: StepType::Exec,
                    exec_command: Some("bash".into()),
                    exec_args: vec![
                        "-c".into(),
                        format!("login --token {KEPT_ONE} --token {KEPT_TWO}"),
                    ],
                    ..WorkflowStep::default()
                });
                workflow.steps.push(WorkflowStep {
                    name: "tell".into(),
                    step_type: StepType::Notify,
                    notify_config: Some(NotifyConfig {
                        url: KEPT_HOOK.into(),
                        method: "POST".into(),
                        headers: Default::default(),
                        body_template: "done".into(),
                    }),
                    ..WorkflowStep::default()
                });
                kronn::db::workflows::update_workflow(conn, &workflow)?;
                let mut prompt =
                    kronn::db::quick_prompts::get_quick_prompt(conn, "qp-portable")?.unwrap();
                prompt.prompt_template = format!("Use token={KEPT_ONE} to read");
                kronn::db::quick_prompts::update_quick_prompt(conn, &prompt)?;
                let mut api = kronn::db::quick_apis::get_quick_api(conn, "qa-portable")?.unwrap();
                api.api_headers = Some(
                    [("Authorization".to_string(), format!("Bearer {KEPT_ONE}"))]
                        .into_iter()
                        .collect(),
                );
                kronn::db::quick_apis::update_quick_api(conn, &api)?;
                let mut exec =
                    kronn::db::quick_execs::get_quick_exec(conn, "qe-portable")?.unwrap();
                exec.args = vec![format!("--token={KEPT_ONE}")];
                kronn::db::quick_execs::update_quick_exec(conn, &exec)?;
                Ok(())
            })
            .await
            .unwrap();
        self.app = build_router_with_auth(state.clone(), true);
        self.state = state;
        self
    }

    /// What the export of `kind` offers, `keep` chosen: never a value.
    async fn offered(&self, kind: &str, id: &str, keep: &[&str]) -> Value {
        let body = json!({"kind": kind, "id": id, "keep": keep});
        let (status, answer) = self
            .send(req("POST", "/api/exports/preview", Some(body)).screen())
            .await;
        assert_eq!(status, 200, "{answer}");
        assert!(!holds_a_value(&answer), "{kind}: {answer}");
        answer["data"].clone()
    }
}

fn holds_a_value(answer: &Value) -> bool {
    let text = answer.to_string();
    [KEPT_ONE, KEPT_TWO, KEPT_HOOK]
        .iter()
        .any(|value| text.contains(value))
}

fn kept_export(kind: &str, id: &str, keep: &[&str], approval: &Value) -> Req {
    let path = format!("/api/exports/{}/kept", approval.as_str().unwrap());
    let body = json!({"kind": kind, "id": id, "keep": keep});
    req("POST", &path, Some(body))
}

fn choice_in<'a>(offer: &'a Value, name: &str, rank: usize) -> &'a str {
    let choices = offer["choices"].as_array().unwrap();
    let named = choices.iter().filter(|choice| {
        let full = choice["name"].as_str().unwrap();
        full.ends_with(name) && choice["id"].is_string()
    });
    named
        .map(|choice| choice["id"].as_str().unwrap())
        .nth(rank)
        .unwrap()
}

/// KT-2580: every export offers its masked values one by one, and keeps the
/// chosen one alone, for the code of its owner.
#[tokio::test]
async fn an_export_keeps_the_one_value_its_owner_confirmed() {
    if crate::own_process::delegated(
        module_path!(),
        "an_export_keeps_the_one_value_its_owner_confirmed",
    ) {
        return;
    }
    let harness = Harness::new(true).await.with_secrets_to_export().await;
    for (code, (kind, id, name, value)) in [
        ("workflow", "workflow-portable", "› push", KEPT_ONE),
        ("page", "page-portable", "› tell", KEPT_HOOK),
        ("quick_prompt", "qp-portable", "", KEPT_ONE),
        ("quick_api", "qa-portable", "", KEPT_ONE),
        ("quick_exec", "qe-portable", "", KEPT_ONE),
    ]
    .into_iter()
    .enumerate()
    {
        let offer = harness.offered(kind, id, &[]).await;
        assert_eq!(offer["enrolled"], true);
        let chosen = [choice_in(&offer, name, 0)];
        let offer = harness.offered(kind, id, &chosen).await;
        assert_eq!(offer["kept"], json!(chosen), "{kind}");
        let export = || kept_export(kind, id, &chosen, &offer["approval"]).screen();
        let (status, refused) = harness.send(export()).await;
        assert!(asks(status, &refused), "{kind}: {refused}");
        assert_eq!(refused["data"]["covered"], "confirm");
        assert!(!holds_a_value(&refused));
        let (status, file) = harness.send(export().code(&harness.codes[code])).await;
        assert_eq!(status, 200, "{kind}: {file}");
        let text = file.to_string();
        assert_eq!(text.matches(value).count(), 1, "{kind}: {text}");
        assert!(!text.contains(KEPT_TWO), "{kind}");
        assert_eq!(file["kept_fields"].as_array().unwrap().len(), 1, "{kind}");
        assert!(!holds_a_value(&file["kept_fields"]), "{kind}");
        assert!(!holds_a_value(&file["redacted_fields"]), "{kind}");
        // The download stays masked, and remembers no choice.
        assert_eq!(harness.offered(kind, id, &[]).await["kept"], json!([]));
    }
    let journal = harness
        .state
        .db
        .with_conn(|conn| kronn::db::trust::audit_entries(conn, 100))
        .await
        .unwrap();
    let journal = json!(format!("{journal:?}"));
    assert!(!holds_a_value(&journal), "{journal}");
}

/// KT-2580: a grant buys one content and one selection; a change of either
/// refuses the export, and so does any caller but the screen.
#[tokio::test]
async fn an_export_that_keeps_a_value_is_refused_to_anyone_and_anything_else() {
    if crate::own_process::delegated(
        module_path!(),
        "an_export_that_keeps_a_value_is_refused_to_anyone_and_anything_else",
    ) {
        return;
    }
    let harness = Harness::new(true).await.with_secrets_to_export().await;
    let (kind, id) = ("workflow", "workflow-portable");
    let offer = harness.offered(kind, id, &[]).await;
    let one = choice_in(&offer, "› push", 0).to_owned();
    let two = choice_in(&offer, "› push", 1).to_owned();
    let approval = harness.offered(kind, id, &[&one]).await["approval"].clone();
    let refused = |status: u16, body: &Value, code: &str| {
        assert!(!holds_a_value(body), "{body}");
        assert_eq!(body["error_code"], code, "{status} {body}");
    };

    // A bridge token, code or not; a marked agent; a script; another machine.
    let bridge = bridge();
    let export = || kept_export(kind, id, &[&one], &approval);
    for sent in [export(), export().code(&harness.codes[0])] {
        let (status, body) = harness.send(sent.screen().bearer(bridge.value())).await;
        assert_eq!(status, 403, "{body}");
        assert!(!holds_a_value(&body));
    }
    let (status, body) = harness
        .send(export().screen().agent().code(&harness.codes[0]))
        .await;
    refused(status, &body, "export_keep_forbidden");
    let (status, body) = harness.send(export().code(&harness.codes[1])).await;
    refused(status, &body, "export_keep_forbidden");
    let (status, body) = harness
        .send(export().screen().by_lan_peer().code(&harness.codes[2]))
        .await;
    assert_eq!(status, 401, "{body}");

    // Nor do they read what the screen offers: names an agent may not see.
    let read = || {
        let body = json!({"kind": kind, "id": id, "keep": []});
        req("POST", "/api/exports/preview", Some(body))
    };
    for sent in [read(), read().screen().agent()] {
        let (status, body) = harness.send(sent).await;
        assert_eq!(status, 403, "{body}");
        refused(status, &body, "export_keep_forbidden");
    }
    let (status, body) = harness.send(read().screen().bearer(bridge.value())).await;
    assert_eq!(status, 403, "{body}");

    // The other value, or both, under the approval of the first.
    for (code, keep) in [
        (3, vec![two.as_str()]),
        (4, vec![one.as_str(), two.as_str()]),
    ] {
        let sent = kept_export(kind, id, &keep, &approval).screen();
        let (status, body) = harness.send(sent.code(&harness.codes[code])).await;
        assert_eq!(status, 409, "{body}");
        refused(status, &body, "export_keep_changed");
    }
    // A grant bought for one approval does nothing for another.
    let path = format!("/api/exports/{}/kept", approval.as_str().unwrap());
    let grant = harness.typed(5, &path, true).await["grant"].clone();
    let other = harness.offered(kind, id, &[&two]).await["approval"].clone();
    let sent = kept_export(kind, id, &[&two], &other).screen();
    let (status, body) = harness.send(sent.grant(grant.as_str().unwrap())).await;
    assert!(asks(status, &body), "{body}");

    // The workflow changes after the approval.
    harness
        .state
        .db
        .with_conn(|conn| {
            let mut workflow =
                kronn::db::workflows::get_workflow(conn, "workflow-portable")?.unwrap();
            workflow.name = "Renamed meanwhile".into();
            kronn::db::workflows::update_workflow(conn, &workflow)
        })
        .await
        .unwrap();
    let (status, body) = harness
        .send(export().screen().code(&harness.codes[6]))
        .await;
    assert_eq!(status, 409, "{body}");
    refused(status, &body, "export_keep_changed");
}

/// KT-2580: without an authenticator nothing can be kept, and the screen knows.
#[tokio::test]
async fn no_value_is_kept_without_an_authenticator() {
    if crate::own_process::delegated(module_path!(), "no_value_is_kept_without_an_authenticator") {
        return;
    }
    let harness = Harness::new(false).await.with_secrets_to_export().await;
    let (kind, id) = ("quick_exec", "qe-portable");
    let offer = harness.offered(kind, id, &[]).await;
    assert_eq!(offer["enrolled"], false);
    let chosen = [choice_in(&offer, "", 0)];
    let offer = harness.offered(kind, id, &chosen).await;
    assert_eq!(offer["kept"], json!([]));
    let approval = offer["approval"].clone();
    let (status, body) = harness
        .send(kept_export(kind, id, &chosen, &approval).screen())
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error_code"], "not_enrolled");
    assert!(!holds_a_value(&body));
}

#[tokio::test]
async fn playwright_install_requires_the_enrolled_operators_proof() {
    if crate::own_process::delegated(
        module_path!(),
        "playwright_install_requires_the_enrolled_operators_proof",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let (status, refused) = harness
        .send(req(
            "POST",
            "/api/mcps/playwright/install-browser",
            Some(json!({"package":kronn::core::registry::PLAYWRIGHT_MCP_PACKAGE})),
        ))
        .await;
    assert!(asks(status, &refused), "{status} {refused}");
}

/// KT-1820 — an import of several MB reads its refusal: the gate takes the whole body first, so
/// the connection is not closed under the caller.
#[tokio::test]
async fn a_large_body_is_read_out_before_the_refusal() {
    if crate::own_process::delegated(
        module_path!(),
        "a_large_body_is_read_out_before_the_refusal",
    ) {
        return;
    }
    let harness = Harness::new(true).await;
    let read = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = read.clone();
    let chunks = futures::stream::iter((0..8).map(move |_| {
        seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok::<_, std::io::Error>(vec![b' '; 1024 * 1024])
    }));
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/pages/import")
        .header("content-type", "application/json")
        .body(Body::from_stream(chunks))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
    let response = harness.app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status().as_u16(), 403);
    assert_eq!(read.load(std::sync::atomic::Ordering::SeqCst), 8);
}
