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
        // Loopback, exactly like an agent on this machine.
        http.extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40404))));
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
}

fn req(method: &'static str, path: &str, body: Option<Value>) -> Req {
    Req {
        method,
        path: path.to_owned(),
        body,
        headers: Vec::new(),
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

    fn bearer(mut self, token: &str) -> Self {
        self.headers
            .push(("authorization", format!("Bearer {token}")));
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
        (
            "PUT",
            "/api/projects/p1/validations-access",
            Some(json!({"access": "host"})),
        ),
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
        ("POST", "/api/agents/install", Some(json!({}))),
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
            (status == 403 || status == 429) && refused["error_code"] == REQUIRED,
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
        if path == "/api/setup/reset" || path.ends_with("/auth-token/regenerate") {
            // These really act on the instance; the gate's silence is shown by
            // the others and by `a_request_with_a_code_is_not_spent_without_enrolment`.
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

/// Five wrong codes lock the confirmation, for every route.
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
    // The failure that starts the lockout says so.
    let (status, starts) = harness
        .send(req("DELETE", "/api/projects/p1", None).code("000000"))
        .await;
    assert_eq!(status, 429, "{starts}");
    // Locked: a code of the authenticator is refused without being verified.
    let (status, locked) = harness
        .send(req("DELETE", "/api/projects/p1", None).code("123456"))
        .await;
    assert_eq!(status, 429, "{locked}");
    assert!(
        locked["error"].as_str().unwrap().contains("locked"),
        "{locked}"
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
