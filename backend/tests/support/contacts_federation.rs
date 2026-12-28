//! KT-2369 to KT-2371 — contacts and shared discussions between Kronn
//! instances, through the production router, its sockets and two real servers
//! on loopback.

use super::*;

const SECOND: std::time::Duration = std::time::Duration::from_secs(1);

/// An instance with P2P on, served on loopback, known by `pseudo`. With
/// `loopback_domain` its invite code names 127.0.0.1 whatever the build
/// advertises by default (the tests that are not about the address).
async fn instance(pseudo: &str, loopback_domain: bool) -> (AppState, std::net::SocketAddr) {
    let state = test_state();
    enable_p2p(&state).await;
    let addr = start_test_server(state.clone()).await;
    {
        let mut cfg = state.config.write().await;
        cfg.server.runtime_port = Some(addr.port());
        cfg.server.pseudo = Some(pseudo.into());
        if loopback_domain {
            cfg.server.domain = Some("127.0.0.1".into());
        }
    }
    (state, addr)
}

fn router(state: &AppState) -> Router {
    build_router_with_auth(state.clone(), false)
}

/// `POST /api/contacts/pairing-offer`, optionally for an existing contact.
async fn offer(state: &AppState, contact_id: Option<&str>) -> Value {
    let body = match contact_id {
        Some(id) => serde_json::json!({ "contact_id": id }),
        None => serde_json::json!({}),
    };
    post_json(router(state), "/api/contacts/pairing-offer", body)
        .await
        .1
}

async fn add_code(state: &AppState, code: &str) -> Value {
    post_json(
        router(state),
        "/api/contacts",
        serde_json::json!({ "invite_code": code }),
    )
    .await
    .1
}

async fn contact_named(state: &AppState, pseudo: &str) -> Option<kronn::models::Contact> {
    let pseudo = pseudo.to_owned();
    state
        .db
        .with_conn(move |conn| {
            Ok(kronn::db::contacts::list_contacts(conn)?
                .into_iter()
                .find(|c| c.pseudo == pseudo))
        })
        .await
        .unwrap()
}

/// Alice adds Bob's pairing code: (Alice's id for Bob, Bob's id for Alice).
async fn pair(alice: &AppState, bob: &AppState) -> (String, String) {
    pair_as((alice, "Alice"), (bob, "Bob")).await
}

/// `x` adds the pairing code of `y`: (x's id for y, y's id for x).
async fn pair_as(
    (x, x_name): (&AppState, &str),
    (y, y_name): (&AppState, &str),
) -> (String, String) {
    let code = offer(y, None).await;
    let code = code["data"].as_str().expect("a pairing code").to_owned();
    let added = add_code(x, &code).await;
    assert_eq!(added["success"], true, "{added}");
    (
        contact_named(x, y_name).await.unwrap().id,
        contact_named(y, x_name).await.unwrap().id,
    )
}

/// A human-only shared discussion whose members are `members`.
async fn shared_room(state: &AppState, id: &str, shared_id: &str, members: &[&str]) {
    let (id, shared_id) = (id.to_owned(), shared_id.to_owned());
    let members = serde_json::to_string(members).unwrap();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, participants_json,
                 created_at, updated_at, message_count, workspace_mode, no_agent,
                 shared_id, shared_with_json)
                 VALUES (?1, 'Shared', 'ClaudeCode', 'fr', '[]', datetime('now'),
                 datetime('now'), 0, 'Direct', 1, ?2, ?3)",
                rusqlite::params![id, shared_id, members],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// KT-2401 — a discussion created here and shared with `contact_id` through
/// the route the settings panel uses: its shared id.
async fn share_new_room(state: &AppState, id: &str, contact_id: &str) -> String {
    share_new_room_with(state, id, &[contact_id]).await
}

/// `share_new_room` with several contacts at once.
async fn share_new_room_with(state: &AppState, id: &str, contact_ids: &[&str]) -> String {
    let disc_id = id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, participants_json,
                 created_at, updated_at, message_count, workspace_mode, no_agent,
                 shared_with_json)
                 VALUES (?1, 'Offline share', 'ClaudeCode', 'fr', '[]', datetime('now'),
                 datetime('now'), 0, 'Direct', 1, '[]')",
                rusqlite::params![disc_id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (_, shared) = post_json(
        router(state),
        &format!("/api/discussions/{id}/share"),
        serde_json::json!({ "contact_ids": contact_ids }),
    )
    .await;
    assert_eq!(shared["success"], true, "{shared}");
    shared["data"].as_str().unwrap().to_owned()
}

/// Whether `state` received, within 15 s, the discussion shared as `shared_id`.
async fn receives_room(state: &AppState, shared_id: &str) -> bool {
    let deadline = tokio::time::Instant::now() + 15 * SECOND;
    loop {
        let sid = shared_id.to_owned();
        let held = state
            .db
            .with_conn(move |conn| kronn::db::discussions::find_discussion_by_shared_id(conn, &sid))
            .await
            .unwrap()
            .is_some();
        if held || tokio::time::Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(SECOND / 5).await;
    }
}

/// KT-2401 — the members of discussion `id` its share has not reached yet.
async fn share_pending(state: &AppState, id: &str) -> Value {
    get_json(router(state), &format!("/api/discussions/{id}"))
        .await
        .1["data"]["share_pending"]
        .clone()
}

/// A message typed here, through the route the composer uses.
async fn type_message(state: &AppState, disc_id: &str, content: &str) -> String {
    let mut req = Request::builder()
        .method("POST")
        .uri(format!("/api/discussions/{disc_id}/messages"))
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::to_vec(&serde_json::json!({ "content": content, "target_agent": null }))
                .unwrap(),
        ))
        .unwrap();
    req.extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [127, 0, 0, 1],
            45678,
        ))));
    let resp = router(state).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let _ = resp.into_body().collect().await.unwrap();
    let detail = get_json(router(state), &format!("/api/discussions/{disc_id}"))
        .await
        .1;
    detail["data"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["content"] == content)
        .expect("the typed message")["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn message_content(state: &AppState, message_id: &str) -> String {
    let id = message_id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            Ok(
                conn.query_row("SELECT content FROM messages WHERE id = ?1", [&id], |row| {
                    row.get::<_, String>(0)
                })?,
            )
        })
        .await
        .unwrap()
}

/// The admitted peer `TestPeer` on `addr`, as a raw socket.
async fn test_peer_socket(
    state: &AppState,
    addr: std::net::SocketAddr,
) -> (WsSink, futures::stream::SplitStream<WsStream>) {
    // P2P off refuses a peer at the upgrade.
    enable_p2p(state).await;
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws"))
        .await
        .unwrap();
    let (mut sender, mut receiver) = StreamExt::split(ws);
    ws_send_presence(state, &mut sender, &mut receiver).await;
    (sender, receiver)
}

async fn send_frame(sender: &mut WsSink, frame: Value) {
    sender
        .send(tokio_tungstenite::tungstenite::Message::Text(
            frame.to_string().into(),
        ))
        .await
        .unwrap();
}

/// A raw JSON frame of type `kind` from `receiver` within `wait`.
async fn next_frame_of_type<R>(
    receiver: &mut R,
    kind: &str,
    wait: std::time::Duration,
) -> Option<Value>
where
    R: futures::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin,
{
    tokio::time::timeout(wait, async {
        while let Some(Ok(frame)) = StreamExt::next(receiver).await {
            if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                let value: Value = serde_json::from_str(text.as_ref()).unwrap_or(Value::Null);
                if value["type"] == kind {
                    return Some(value);
                }
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

/// KT-2369 — how a socket ended, as its peer reads it.
#[derive(Debug, PartialEq)]
enum SocketEnd {
    /// Still open at the deadline.
    Open,
    /// A close frame, with its code if it carried one.
    Closed(Option<u16>),
    /// The stream ended, or failed, with no close frame.
    Dropped,
}

/// The JSON frames `receiver` yields within `wait`, and how it ended.
async fn read_until_end<R>(receiver: &mut R, wait: std::time::Duration) -> (Vec<Value>, SocketEnd)
where
    R: futures::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin,
{
    use tokio_tungstenite::tungstenite::Message;
    let mut frames = Vec::new();
    let end = tokio::time::timeout(wait, async {
        loop {
            match StreamExt::next(receiver).await {
                Some(Ok(Message::Text(text))) => {
                    frames.push(serde_json::from_str(text.as_ref()).unwrap_or(Value::Null));
                }
                Some(Ok(Message::Close(frame))) => {
                    return SocketEnd::Closed(frame.map(|f| u16::from(f.code)));
                }
                Some(Ok(_)) => continue,
                None | Some(Err(_)) => return SocketEnd::Dropped,
            }
        }
    })
    .await
    .unwrap_or(SocketEnd::Open);
    (frames, end)
}

/// A chat frame of the shared discussion `shared_id`, as a peer writes it.
fn chat_frame(shared_id: &str, message_id: &str, content: &str) -> Value {
    serde_json::json!({
        "type": "chat_message",
        "shared_discussion_id": shared_id,
        "message_id": message_id,
        "from_pseudo": "TestPeer",
        "from_avatar_email": null,
        "from_invite_code": TEST_PEER_CODE,
        "content": content,
        "timestamp": chrono::Utc::now().timestamp_millis(),
    })
}

/// The contact's row is deleted with no `ContactChanged`: its sockets stay
/// open until one of their halves meets the deletion.
async fn delete_quietly(state: &AppState, contact_id: &str) {
    let id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| kronn::db::contacts::delete_contact(conn, &id))
        .await
        .unwrap();
}

async fn contact_status(state: &AppState, contact_id: &str) -> Option<String> {
    let id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| kronn::db::contacts::get_contact(conn, &id))
        .await
        .unwrap()
        .map(|contact| contact.status)
}

/// The contact was paired again with no `ContactChanged`: the sockets opened
/// with its old secret stay open until the next recheck.
async fn re_pair_quietly(state: &AppState, contact_id: &str) {
    let id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE contacts SET inbound_secret_hash = ?1 WHERE id = ?2",
                rusqlite::params!["ab".repeat(32), id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

fn revision_frame(shared_id: &str, target: &str, previous: &str, key: &str) -> Value {
    serde_json::json!({
        "type": "message_revised",
        "shared_discussion_id": shared_id,
        "event_id": format!("ev-{key}"),
        "target_message_id": target,
        "previous_content_hash": kronn::db::discussions::content_hash(previous),
        "expected_revision": "r0",
        "revision": chrono::Utc::now().to_rfc3339(),
        "content": "rewritten by the peer",
        "idempotency_key": format!("idem-{key}"),
        "from_pseudo": "TestPeer",
        "from_invite_code": TEST_PEER_CODE,
    })
}

/// D3 — a peer revises the messages it wrote, never one written here: a
/// revision also discards the replies after its target.
#[tokio::test]
async fn kt2369_a_peer_revises_only_the_messages_it_wrote() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-revise", "s-revise", &[&member]).await;
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;

    let ours = type_message(&state, "d-revise", "written here").await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-revise",
            "message_id": "m-peer",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "written by the peer",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(
        message_content(&state, "m-peer").await,
        "written by the peer"
    );

    send_frame(
        &mut peer,
        revision_frame("s-revise", &ours, "written here", "ours"),
    )
    .await;
    send_frame(
        &mut peer,
        revision_frame("s-revise", "m-peer", "written by the peer", "theirs"),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;

    assert_eq!(
        message_content(&state, &ours).await,
        "written here",
        "a peer revised a message written on this instance"
    );
    assert_eq!(
        message_content(&state, "m-peer").await,
        "rewritten by the peer"
    );
    // The transcript tells which messages came from a peer: those are not
    // offered « Edit and resend » here.
    let detail = get_json(router(&state), "/api/discussions/d-revise")
        .await
        .1;
    assert_eq!(
        detail["data"]["peer_messages"]["m-peer"], "TestPeer",
        "{detail}"
    );
    assert!(detail["data"]["peer_messages"].get(&ours).is_none());
}

/// D6 — the ping is the authenticated link, not the peer's public health route:
/// a peer that no longer knows us is never online, a linked one is.
#[tokio::test]
async fn kt2369_ping_is_online_only_for_an_authenticated_link() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_ping_is_online_only_for_an_authenticated_link",
    ) {
        return;
    }
    let (alice, alice_addr) = instance("Alice", true).await;
    let (bob, bob_addr) = instance("Bob", true).await;
    let (bob_id, bob_side) = pair(&alice, &bob).await;
    assert!(bob_addr.port() > 0);
    // Bob deletes Alice: his health route still answers.
    let (_, deleted) = delete_json(router(&bob), &format!("/api/contacts/{bob_side}")).await;
    assert_eq!(deleted["success"], true);
    let ping = get_json(router(&alice), &format!("/api/contacts/{bob_id}/ping"))
        .await
        .1;
    assert_eq!(
        ping["data"], false,
        "a peer that refuses us shows online: {ping}"
    );

    // TestPeer presents its pairing secret on Alice's socket: linked.
    let (_peer, _rx) = test_peer_socket(&alice, alice_addr).await;
    let linked = test_contact_id(TEST_PEER_CODE);
    let mut ping = Value::Null;
    for _ in 0..20 {
        ping = get_json(router(&alice), &format!("/api/contacts/{linked}/ping"))
            .await
            .1;
        if ping["data"] == true {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(ping["data"], true, "{ping}");
}

/// D6 and D5 — a dial the peer refuses never shows the contact online, and the
/// refusal reaches the interface: the contact is to re-pair, and an event says so.
#[tokio::test]
async fn kt2369_a_refused_dial_is_never_online_and_turns_the_contact_to_repair() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_a_refused_dial_is_never_online_and_turns_the_contact_to_repair",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, bob_side) = pair(&alice, &bob).await;
    let (_, deleted) = delete_json(router(&bob), &format!("/api/contacts/{bob_side}")).await;
    assert_eq!(deleted["success"], true);
    let bob_code = contact_named(&alice, "Bob").await.unwrap().invite_code;

    let mut bus = alice.ws_broadcast.subscribe();
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    let mut changed = None;
    let deadline = tokio::time::Instant::now() + 20 * SECOND;
    while tokio::time::Instant::now() < deadline && changed.is_none() {
        let Ok(Ok(event)) = tokio::time::timeout(SECOND, bus.recv()).await else {
            continue;
        };
        let event = serde_json::to_value(&event).unwrap();
        assert!(
            !(event["type"] == "presence"
                && event["from_invite_code"] == bob_code.as_str()
                && event["online"] == true),
            "a peer that refuses us was shown online: {event}"
        );
        if event["type"] == "contact_changed" && event["contact_id"] == bob_id.as_str() {
            changed = Some(event);
        }
    }
    dialer.abort();
    let changed = changed.expect("the refusal never reached the interface");
    assert_eq!(changed["change"], "needs_repair", "{changed}");
    assert_eq!(
        contact_named(&alice, "Bob").await.unwrap().status,
        "needs_repair"
    );
}

/// An accepted contact this side names `pseudo`, at `code`, paired both ways
/// with the test secret.
async fn insert_named_contact(state: &AppState, id: &str, pseudo: &str, code: &str) {
    let now = chrono::Utc::now();
    let contact = kronn::models::Contact {
        id: id.into(),
        pseudo: pseudo.into(),
        avatar_email: None,
        kronn_url: kronn::db::contacts::parse_invite_code(code).unwrap().1,
        invite_code: code.into(),
        status: "pending".into(),
        created_at: now,
        updated_at: now,
    };
    state
        .db
        .with_conn(move |conn| {
            kronn::db::contacts::insert_contact(conn, &contact)?;
            pair_test_contact(conn, &contact.id, "accepted")
        })
        .await
        .unwrap();
}

/// Another contact of this side, which a peer may try to pass for.
const CAROL_ID: &str = "c-carol";
const CAROL_CODE: &str = "kronn:Carol@127.0.0.1:9";
/// A code no contact holds.
const UNKNOWN_CODE: &str = "kronn:Nobody@127.0.0.1:9";

/// A Presence frame in which a peer names itself Mallory.
fn mallory(code: &str, secret: &str, online: bool) -> WsMessage {
    WsMessage::Presence {
        from_pseudo: "Mallory".into(),
        from_invite_code: code.into(),
        from_secret: secret.into(),
        online,
    }
}

/// From an admitted peer whose code is `own`, on its live link to `side`:
/// Presence frames for another contact, an unknown code and itself, with and
/// without its secret, then a message for a room it is not in. The refusal is
/// written only once the frames before it were handled, and the link must still
/// be up then. The peer then closes and reads to the end of the socket, which
/// comes after the side's last event. Returns every Presence on `bus` by then,
/// as (code, name, online).
async fn pass_for_others<S, R>(
    tx: &mut S,
    rx: &mut R,
    own: &str,
    (side, contact_id): (&AppState, &str),
    bus: &mut tokio::sync::broadcast::Receiver<WsMessage>,
) -> Vec<(String, String, bool)>
where
    S: futures::Sink<tokio_tungstenite::tungstenite::Message> + Unpin,
    S::Error: std::fmt::Debug,
    R: futures::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin,
{
    use tokio_tungstenite::tungstenite::Message;
    for code in [CAROL_CODE, UNKNOWN_CODE, own] {
        for secret in ["", TEST_PEER_SECRET] {
            for online in [true, false] {
                let frame = serde_json::to_string(&mallory(code, secret, online)).unwrap();
                tx.send(Message::Text(frame.into())).await.unwrap();
            }
        }
    }
    let barrier = chat_frame("s-closed", "m-barrier", "after the Presence frames");
    tx.send(Message::Text(barrier.to_string().into()))
        .await
        .unwrap();
    let refused = next_ws_matching(
        rx,
        15 * SECOND,
        |m| matches!(m, WsMessage::DeliveryRefused { message_id, .. } if message_id == "m-barrier"),
    )
    .await;
    assert!(refused.is_some(), "the frames were never all handled");
    assert!(
        side.peer_links.is_online(contact_id),
        "the peer took itself offline"
    );
    assert!(
        !side.peer_links.is_online(CAROL_ID),
        "the peer put Carol online"
    );
    let mut heard = presences_on(bus);
    assert_eq!(heard, stored_presences(own)[..1], "while the link is up");
    tx.send(Message::Close(None))
        .await
        .expect("the link is still open");
    assert!(read_to_eof(rx, 10 * SECOND).await, "the link never ended");
    assert!(
        !side.peer_links.is_online(contact_id),
        "the contact stays online after its link ended"
    );
    heard.extend(presences_on(bus));
    heard
}

/// The Presence events waiting on `bus`, as (code, name, online). A lagging bus
/// fails: it could have dropped one.
fn presences_on(
    bus: &mut tokio::sync::broadcast::Receiver<WsMessage>,
) -> Vec<(String, String, bool)> {
    use tokio::sync::broadcast::error::TryRecvError;
    let mut heard = Vec::new();
    loop {
        match bus.try_recv() {
            Ok(WsMessage::Presence {
                from_pseudo,
                from_invite_code,
                online,
                ..
            }) => heard.push((from_invite_code, from_pseudo, online)),
            Ok(_) => {}
            Err(TryRecvError::Lagged(missed)) => panic!("the bus dropped {missed} events"),
            Err(TryRecvError::Empty | TryRecvError::Closed) => return heard,
        }
    }
}

/// Whether `receiver` reaches the end of its stream within `wait`, past any
/// close frame: the other side dropped the socket. This relies on the side
/// dropping the link, which announces it offline, before the socket: were that
/// to come later, the offline would be missing and the test would fail, not pass.
async fn read_to_eof<R>(receiver: &mut R, wait: std::time::Duration) -> bool
where
    R: futures::Stream<
            Item = Result<
                tokio_tungstenite::tungstenite::Message,
                tokio_tungstenite::tungstenite::Error,
            >,
        > + Unpin,
{
    let end = async { while let Some(Ok(_)) = StreamExt::next(receiver).await {} };
    tokio::time::timeout(wait, end).await.is_ok()
}

/// `code` online, then offline, under the name stored here, and nothing else.
fn stored_presences(code: &str) -> Vec<(String, String, bool)> {
    [true, false]
        .map(|online| (code.to_owned(), "Stored name".to_owned(), online))
        .to_vec()
}

/// DoD 7 — a contact that dials this side shows online, then offline, under the
/// name stored here: not the one in its code, nor any its Presence frames give,
/// before or after its admission.
#[tokio::test]
async fn kt2369_a_contact_that_dials_us_is_present_under_its_stored_name() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    enable_p2p(&state).await;
    // The code names it TestPeer.
    insert_named_contact(&state, "c-peer", "Stored name", TEST_PEER_CODE).await;
    insert_named_contact(&state, CAROL_ID, "Carol", CAROL_CODE).await;
    shared_room(&state, "d-closed", "s-closed", &["someone-else"]).await;
    let mut bus = state.ws_broadcast.subscribe();
    let url = format!("ws://{addr}/api/ws");

    // Before the admission: first, then between the hello and the proof.
    for after_hello in [false, true] {
        let (ws, _) = tokio_tungstenite::connect_async(url.as_str())
            .await
            .unwrap();
        let (mut peer, mut rx) = StreamExt::split(ws);
        if after_hello {
            let hello = WsMessage::PeerHello {
                from_invite_code: TEST_PEER_CODE.into(),
                nonce: kronn::core::peer_links::new_nonce(),
                protocol: kronn::core::peer_links::PROTOCOL,
                recheck: false,
            };
            send_ws(&mut peer, &hello).await;
            let challenge = next_ws_matching(&mut rx, 3 * SECOND, |m| {
                matches!(m, WsMessage::PeerChallenge { .. })
            });
            assert!(challenge.await.is_some(), "the hello is answered");
        }
        send_ws(&mut peer, &mallory(TEST_PEER_CODE, TEST_PEER_SECRET, true)).await;
        let (code, _) = ws_close_reason(&mut rx).await.expect("a close frame");
        assert_eq!(code, kronn::api::ws::WS_OUTDATED_CLOSE_CODE);
    }

    let (ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .unwrap();
    let (mut peer, mut rx) = StreamExt::split(ws);
    assert!(ws_peer_handshake(&mut peer, &mut rx, TEST_PEER_CODE, TEST_PEER_SECRET).await);
    let side = (&state, "c-peer");
    let heard = pass_for_others(&mut peer, &mut rx, TEST_PEER_CODE, side, &mut bus).await;
    assert_eq!(heard, stored_presences(TEST_PEER_CODE));
}

/// DoD 7 — the same for a contact this side dials, whatever it sends before
/// or after it proved the pairing.
#[tokio::test]
async fn kt2369_a_contact_we_dial_is_present_under_its_stored_name() {
    let (alice, _) = instance("Alice", true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let code = format!("kronn:Bob@127.0.0.1:{port}");
    insert_named_contact(&alice, "c-bob", "Stored name", &code).await;
    insert_named_contact(&alice, CAROL_ID, "Carol", CAROL_CODE).await;
    shared_room(&alice, "d-closed", "s-closed", &["someone-else"]).await;
    let mut bus = alice.ws_broadcast.subscribe();
    let bob = {
        let (code, alice) = (code.clone(), alice.clone());
        tokio::spawn(async move {
            let accepted = tokio::time::timeout(15 * SECOND, listener.accept()).await;
            let Ok(Ok((stream, _))) = accepted else {
                return None;
            };
            let upgrade = tokio_tungstenite::accept_async(stream);
            let Ok(Ok(ws)) = tokio::time::timeout(5 * SECOND, upgrade).await else {
                return None;
            };
            let (mut tx, mut rx) = StreamExt::split(ws);
            let Some(WsMessage::PeerHello {
                from_invite_code,
                nonce,
                ..
            }) = next_ws_matching(&mut rx, 5 * SECOND, |m| {
                matches!(m, WsMessage::PeerHello { .. })
            })
            .await
            else {
                return None;
            };
            send_ws(&mut tx, &mallory(&code, TEST_PEER_SECRET, true)).await;
            let ours = kronn::core::peer_links::new_nonce();
            let proof = kronn::core::peer_links::listener_proof(
                &kronn::db::contacts::hash_secret(TEST_PEER_SECRET),
                &from_invite_code,
                &nonce,
                &ours,
            );
            send_ws(&mut tx, &WsMessage::PeerChallenge { nonce: ours, proof }).await;
            next_ws_matching(&mut rx, 5 * SECOND, |m| {
                matches!(m, WsMessage::PeerProof { .. })
            })
            .await?;
            send_ws(&mut tx, &mallory(&code, TEST_PEER_SECRET, true)).await;
            let welcome = WsMessage::PeerWelcome {
                protocol: kronn::core::peer_links::PROTOCOL,
            };
            send_ws(&mut tx, &welcome).await;
            let side = (&alice, "c-bob");
            Some(pass_for_others(&mut tx, &mut rx, &code, side, &mut bus).await)
        })
    };
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    let heard = bob.await.unwrap();
    // Stops the dials, Carol's included, before the task that started them.
    alice.p2p.set(false);
    dialer.abort();
    let heard = heard.expect("the dialer never proved the pairing");
    assert_eq!(heard, stored_presences(&code));
}

/// Round 2 — a refusal turns a contact to re-pair, but proves nothing: an
/// impostor at the peer's address refuses the same way. When the peer proves
/// the pairing again, both sides come back with no new code.
#[tokio::test]
async fn kt2369_a_contact_turned_to_repair_by_a_refusal_comes_back_on_a_proof() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    for (state, id) in [(&alice, bob_id.clone()), (&bob, alice_id)] {
        let demoted = state
            .db
            .with_conn(move |conn| kronn::db::contacts::demote_to_repair(conn, &id))
            .await
            .unwrap();
        assert!(demoted);
    }

    let mut bus = alice.ws_broadcast.subscribe();
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    let mut restored = false;
    let deadline = tokio::time::Instant::now() + 20 * SECOND;
    while tokio::time::Instant::now() < deadline {
        while let Ok(event) = bus.try_recv() {
            let event = serde_json::to_value(&event).unwrap();
            restored |= event["type"] == "contact_changed"
                && event["contact_id"] == bob_id.as_str()
                && event["change"] == "restored";
        }
        if restored && contact_named(&bob, "Alice").await.unwrap().status == "accepted" {
            break;
        }
        tokio::time::sleep(SECOND / 5).await;
    }
    dialer.abort();
    assert!(restored, "Alice's interface was never told");
    assert_eq!(
        contact_named(&alice, "Bob").await.unwrap().status,
        "accepted"
    );
    assert_eq!(
        contact_named(&bob, "Alice").await.unwrap().status,
        "accepted"
    );
}

/// Round 2 — a contact that deleted us is still rechecked every five minutes;
/// that recheck is no contact request, or a declined one would come back.
#[tokio::test]
async fn kt2369_a_recheck_of_a_contact_that_deleted_us_is_no_request() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    let (_, deleted) = delete_json(router(&alice), &format!("/api/contacts/{bob_id}")).await;
    assert_eq!(deleted["success"], true);
    let named_bob = |wait: std::time::Duration| {
        let alice = alice.clone();
        async move {
            let deadline = tokio::time::Instant::now() + wait;
            while tokio::time::Instant::now() < deadline {
                if let Some(contact) = contact_named(&alice, "Bob").await {
                    return Some(contact);
                }
                tokio::time::sleep(SECOND / 5).await;
            }
            None
        }
    };

    // Still accepted on Bob's side: his dial is a request, which Alice declines.
    let dialer = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    let request = named_bob(10 * SECOND).await;
    dialer.abort();
    let request = request.expect("the dial of a contact Alice deleted is a request");
    assert_eq!(request.status, "requested");
    let (_, declined) = delete_json(router(&alice), &format!("/api/contacts/{}", request.id)).await;
    assert_eq!(declined["success"], true);

    // To re-pair on Bob's side: his recheck asks nothing.
    let id = alice_id.clone();
    bob.db
        .with_conn(move |conn| kronn::db::contacts::demote_to_repair(conn, &id))
        .await
        .unwrap();
    let dialer = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    let again = named_bob(6 * SECOND).await;
    dialer.abort();
    assert!(
        again.is_none(),
        "a recheck came back as a request: {:?}",
        again.map(|c| c.status)
    );
}

/// Round 2 — a contact to re-pair is rechecked every five minutes, but one a
/// re-pair accepts again meanwhile is dialled at once, not at the next recheck.
#[tokio::test]
async fn kt2369_a_contact_accepted_again_is_dialled_without_waiting_for_the_recheck() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_a_contact_accepted_again_is_dialled_without_waiting_for_the_recheck",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    let id = bob_id.clone();
    let demoted = alice
        .db
        .with_conn(move |conn| kronn::db::contacts::demote_to_repair(conn, &id))
        .await
        .unwrap();
    assert!(demoted);
    // Bob refuses every dial for now: Alice's recheck fails and waits.
    bob.p2p.set(false);
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    tokio::time::sleep(2 * SECOND).await;
    assert!(!alice.peer_links.is_online(&bob_id));

    // A re-pair accepts Bob again (the same secrets here, so the proof holds).
    bob.p2p.set(true);
    let id = bob_id.clone();
    alice
        .db
        .with_conn(move |conn| kronn::db::contacts::update_contact_status(conn, &id, "accepted"))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + 15 * SECOND;
    while !alice.peer_links.is_online(&bob_id) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(SECOND / 5).await;
    }
    dialer.abort();
    assert!(
        alice.peer_links.is_online(&bob_id),
        "a contact accepted again waited for the next recheck"
    );
}

/// D6 — a message that cannot reach a member is marked as not delivered: the
/// link is refused here, or the peer answers that it refused it.
#[tokio::test]
async fn kt2369_a_message_a_member_cannot_receive_is_marked_not_delivered() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-lost", "s-lost", &[&member]).await;
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;

    // The peer refuses a message it received (it no longer has the room).
    let first = type_message(&state, "d-lost", "first").await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "delivery_refused",
            "shared_discussion_id": "s-lost",
            "message_id": first,
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-lost").await.1;
    assert_eq!(
        detail["data"]["undelivered"][&first],
        serde_json::json!(["TestPeer"]),
        "a message the peer refused shows as delivered: {detail}"
    );

    // The contact is to re-pair: what is typed now reaches nobody.
    let id = member.clone();
    state
        .db
        .with_conn(move |conn| {
            kronn::db::contacts::update_contact_status(conn, &id, "needs_repair")?;
            Ok(())
        })
        .await
        .unwrap();
    let second = type_message(&state, "d-lost", "second").await;
    let detail = get_json(router(&state), "/api/discussions/d-lost").await.1;
    assert_eq!(
        detail["data"]["undelivered"][&second],
        serde_json::json!(["TestPeer"])
    );
}

/// D6 — the receiving side answers a message it refuses, so its author learns it.
#[tokio::test]
async fn kt2369_a_refused_message_is_answered_to_its_sender() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    // A room TestPeer is not a member of.
    shared_room(&state, "d-closed", "s-closed", &["someone-else"]).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-closed",
            "message_id": "m-refused",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "hello?",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    let answer = next_frame_of_type(&mut rx, "delivery_refused", 3 * SECOND)
        .await
        .expect("the refusal is never told to the sender");
    assert_eq!(answer["message_id"], "m-refused");
    assert_eq!(answer["shared_discussion_id"], "s-closed");
}

/// D1 — with no TLS proxy and no domain, Kronn listens on loopback: the pairing
/// code says so, and two instances of one machine pair with nothing else set.
#[tokio::test]
async fn kt2370_two_instances_on_one_machine_pair_with_nothing_set() {
    let (alice, _) = instance("Alice", false).await;
    let (bob, bob_addr) = instance("Bob", false).await;
    let code = offer(&bob, None).await;
    let code = code["data"].as_str().unwrap().to_owned();
    let (public, _) = code.rsplit_once('#').unwrap();
    assert_eq!(
        public,
        format!("kronn:Bob@127.0.0.1:{}", bob_addr.port()),
        "the code advertises an address Kronn does not listen on"
    );
    let added = add_code(&alice, &code).await;
    assert_eq!(added["success"], true, "{added}");
    assert_eq!(added["data"]["contact"]["status"], "accepted");
}

/// D5 — one side is to re-pair, the other still accepted: a Re-pair code from
/// either side pairs both rows in place (ids and shared rooms kept).
#[tokio::test]
async fn kt2370_a_one_sided_repair_pairs_in_place_from_either_side() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    let set_status = |state: &AppState, id: &str, status: &'static str| {
        let (state, id) = (state.clone(), id.to_owned());
        async move {
            state
                .db
                .with_conn(move |conn| {
                    kronn::db::contacts::update_contact_status(conn, &id, status)?;
                    Ok(())
                })
                .await
                .unwrap()
        }
    };

    // 1. Bob is to re-pair, Alice still accepted: Bob's Re-pair, pasted by Alice.
    set_status(&bob, &alice_id, "needs_repair").await;
    let code = offer(&bob, Some(&alice_id)).await;
    assert_eq!(code["success"], true, "Bob gets no Re-pair code: {code}");
    let added = add_code(&alice, code["data"].as_str().unwrap()).await;
    assert_eq!(added["success"], true, "Alice cannot paste it: {added}");
    assert_eq!(added["data"]["contact"]["id"], bob_id.as_str());
    let (a, b) = (
        contact_named(&alice, "Bob").await.unwrap(),
        contact_named(&bob, "Alice").await.unwrap(),
    );
    assert_eq!(
        (a.id.as_str(), a.status.as_str()),
        (bob_id.as_str(), "accepted")
    );
    assert_eq!(
        (b.id.as_str(), b.status.as_str()),
        (alice_id.as_str(), "accepted")
    );

    // 2. Alice is to re-pair, Bob still accepted: Bob's Re-pair on his accepted
    // row, pasted by Alice.
    set_status(&alice, &bob_id, "needs_repair").await;
    let code = offer(&bob, Some(&alice_id)).await;
    assert_eq!(
        code["success"], true,
        "the accepted side gets no Re-pair code: {code}"
    );
    let added = add_code(&alice, code["data"].as_str().unwrap()).await;
    assert_eq!(added["success"], true, "{added}");
    assert_eq!(
        contact_named(&alice, "Bob").await.unwrap().status,
        "accepted"
    );
    assert_eq!(
        contact_named(&bob, "Alice").await.unwrap().status,
        "accepted"
    );
    // The new secrets are the ones each side presents.
    let outbound = {
        let id = bob_id.clone();
        alice
            .db
            .with_conn(move |conn| kronn::db::contacts::outbound_secret(conn, &id))
            .await
            .unwrap()
            .unwrap()
    };
    let alice_code = contact_named(&bob, "Alice").await.unwrap().invite_code;
    let verdict = bob
        .db
        .with_conn(move |conn| {
            Ok(matches!(
                kronn::db::contacts::authenticate_peer(conn, &alice_code, &outbound)?,
                kronn::db::contacts::InviteAuth::Accepted(_)
            ))
        })
        .await
        .unwrap();
    assert!(verdict, "Bob does not recognise Alice's new secret");
}

/// D4 and round 2 — the same peer paired again after a delete gets none of its
/// former rooms by itself: they are offered back, and given back only when this
/// side's person asks.
#[tokio::test]
async fn kt2370_a_deleted_contacts_rooms_are_given_back_only_on_request() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2370_a_deleted_contacts_rooms_are_given_back_only_on_request",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    shared_room(&alice, "d-kept", "s-kept", &[&bob_id]).await;

    for (state, id) in [(&alice, &bob_id), (&bob, &alice_id)] {
        let (_, deleted) = delete_json(router(state), &format!("/api/contacts/{id}")).await;
        assert_eq!(deleted["success"], true);
    }
    let (new_bob, _) = pair(&alice, &bob).await;
    assert_ne!(new_bob, bob_id);
    let members = |state: AppState| async move {
        get_json(router(&state), "/api/discussions/d-kept").await.1["data"]["shared_with"]
            .as_array()
            .unwrap()
            .clone()
    };
    assert!(
        !members(alice.clone())
            .await
            .iter()
            .any(|m| m == new_bob.as_str()),
        "a re-paired contact took its former rooms back by itself"
    );
    // Review round 3c (item 2) — offered once this side dialled Bob's address
    // and the new pairing held there, not before.
    let offered = get_json(router(&alice), "/api/contacts/former-rooms")
        .await
        .1;
    assert_eq!(offered["data"], serde_json::json!([]), "{offered}");
    let (_, early) = post_json(
        router(&alice),
        &format!("/api/contacts/{new_bob}/give-back"),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(early["error_code"], "give_back_unproven", "{early}");
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    let deadline = tokio::time::Instant::now() + 15 * SECOND;
    let offered = loop {
        let offered = get_json(router(&alice), "/api/contacts/former-rooms")
            .await
            .1;
        if offered["data"].as_array().is_some_and(|a| !a.is_empty())
            || tokio::time::Instant::now() >= deadline
        {
            break offered;
        }
        tokio::time::sleep(SECOND / 5).await;
    };
    dialer.abort();
    assert_eq!(
        offered["data"][0]["contact_id"],
        new_bob.as_str(),
        "{offered}"
    );
    assert_eq!(offered["data"][0]["rooms"][0]["discussion_id"], "d-kept");

    let (_, given) = post_json(
        router(&alice),
        &format!("/api/contacts/{new_bob}/give-back"),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(given["success"], true, "{given}");
    assert!(members(alice.clone())
        .await
        .iter()
        .any(|m| m == new_bob.as_str()));
    let offered = get_json(router(&alice), "/api/contacts/former-rooms")
        .await
        .1;
    assert_eq!(offered["data"], serde_json::json!([]));
    let (_, again) = post_json(
        router(&alice),
        &format!("/api/contacts/{new_bob}/give-back"),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(again["success"], false, "nothing left to give: {again}");
}

/// Round 2 (review P3) — a pairing code redeemed by someone who only names a
/// deleted contact's public invite code inherits none of its rooms.
#[tokio::test]
async fn kt2370_a_code_redeemer_naming_a_deleted_contact_inherits_nothing() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    let bob_code = contact_named(&alice, "Bob").await.unwrap().invite_code;
    shared_room(&alice, "d-inh", "s-inh", &[&bob_id]).await;
    let (_, deleted) = delete_json(router(&alice), &format!("/api/contacts/{bob_id}")).await;
    assert_eq!(deleted["success"], true);
    // Alice hands a fresh pairing code to someone else.
    let code = offer(&alice, None).await["data"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, secret) = code.rsplit_once('#').unwrap();
    let (_, paired) = post_json(
        router(&alice),
        "/api/contacts/pair",
        serde_json::json!({
            "from_invite_code": bob_code,
            "offer_secret": secret,
            "reverse_secret": "cd".repeat(32),
        }),
    )
    .await;
    assert_eq!(paired["success"], true, "{paired}");
    let redeemer = contact_named(&alice, "Bob").await.expect("the new contact");
    let detail = get_json(router(&alice), "/api/discussions/d-inh").await.1;
    let members = detail["data"]["shared_with"].as_array().unwrap().clone();
    assert!(
        !members.iter().any(|m| m == redeemer.id.as_str()),
        "a code redeemer that merely names Bob's invite code inherited Bob's rooms: {members:?}"
    );
}

/// Round 2 (review P3b) — that redeemer, admitted on the socket under its own
/// pairing, reads nothing of the deleted contact's room.
#[tokio::test]
async fn kt2370_the_redeemer_reads_nothing_of_the_deleted_contacts_room() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2370_the_redeemer_reads_nothing_of_the_deleted_contacts_room",
    ) {
        return;
    }
    let (alice, alice_addr) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    let bob_code = contact_named(&alice, "Bob").await.unwrap().invite_code;
    shared_room(&alice, "d-inh2", "s-inh2", &[&bob_id]).await;
    let _ = type_message(&alice, "d-inh2", "before the delete").await;
    let (_, deleted) = delete_json(router(&alice), &format!("/api/contacts/{bob_id}")).await;
    assert_eq!(deleted["success"], true);
    let code = offer(&alice, None).await["data"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, secret) = code.rsplit_once('#').unwrap();
    let secret = secret.to_owned();
    let (_, paired) = post_json(
        router(&alice),
        "/api/contacts/pair",
        serde_json::json!({
            "from_invite_code": bob_code,
            "offer_secret": secret,
            "reverse_secret": "cd".repeat(32),
        }),
    )
    .await;
    assert_eq!(paired["success"], true);
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{alice_addr}/api/ws"))
        .await
        .unwrap();
    let (mut tx, mut rx) = StreamExt::split(ws);
    assert!(
        ws_peer_handshake(&mut tx, &mut rx, &bob_code, &secret).await,
        "the redeemer is a contact of its own"
    );
    send_frame(
        &mut tx,
        serde_json::json!({
            "type": "disc_sync_request",
            "shared_discussion_id": "s-inh2",
            "since_timestamp": 0,
        }),
    )
    .await;
    let _ = type_message(&alice, "d-inh2", "after the delete").await;
    let mut got = Vec::new();
    let deadline = tokio::time::Instant::now() + 3 * SECOND;
    while tokio::time::Instant::now() < deadline {
        if let Some(frame) = next_frame_of_type(&mut rx, "chat_message", SECOND).await {
            got.push(frame["content"].as_str().unwrap_or_default().to_owned());
        }
    }
    assert!(
        got.is_empty(),
        "the redeemer reads the deleted contact's room: {got:?}"
    );
}

/// Round 2 — a contact paired again in place: the sockets opened with its old
/// secret close at once.
#[tokio::test]
async fn kt2370_a_re_pair_closes_the_sockets_of_the_old_secret() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2370_a_re_pair_closes_the_sockets_of_the_old_secret",
    ) {
        return;
    }
    let (alice, alice_addr) = instance("Alice", true).await;
    let (_peer, mut rx) = test_peer_socket(&alice, alice_addr).await;
    let member = test_contact_id(TEST_PEER_CODE);
    let code = offer(&alice, Some(&member)).await;
    let code = code["data"].as_str().expect("a Re-pair code").to_owned();
    let (_, secret) = code.rsplit_once('#').unwrap();
    let (_, paired) = post_json(
        router(&alice),
        "/api/contacts/pair",
        serde_json::json!({
            "from_invite_code": TEST_PEER_CODE,
            "offer_secret": secret,
            "reverse_secret": "cd".repeat(32),
        }),
    )
    .await;
    assert_eq!(paired["success"], true, "{paired}");
    let (_, end) = read_until_end(&mut rx, 3 * SECOND).await;
    assert_ne!(
        end,
        SocketEnd::Open,
        "a socket opened with the old secret stays open after a re-pair"
    );
    // KT-2369 — the refusal code says « deleted »: the peer would demote us.
    assert_ne!(
        end,
        SocketEnd::Closed(Some(kronn::api::ws::WS_REFUSED_CLOSE_CODE))
    );
}

/// Round 2 (review P1) and round 3c (item 6) — a join code reaches a room its
/// host already shares with the caller; with no authenticator enrolled on the
/// host (here), a code for another room shares it with the caller, as in
/// 0.15.3. Enrolled, it grants nothing: `strong_confirm_gate`.
#[tokio::test]
async fn kt2369_a_join_code_joins_a_shared_room_and_without_an_authenticator_shares_it() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    shared_room(&alice, "d-member", "s-member", &[&bob_id]).await;
    shared_room(&alice, "d-other", "s-other", &[]).await;
    let token = |disc: &'static str| {
        let alice = alice.clone();
        async move {
            let (_, invite) = post_json(
                router(&alice),
                &format!("/api/discussions/{disc}/invite-peer"),
                serde_json::json!({}),
            )
            .await;
            invite["data"]["token"]
                .as_str()
                .expect("a join code")
                .to_owned()
        }
    };
    let join = |token: String, session: &'static str| {
        let bob = bob.clone();
        async move {
            post_json(
                router(&bob),
                "/api/discussions/peer-join",
                serde_json::json!({ "token": token, "agent_type": "Codex", "session_id": session }),
            )
            .await
            .1
        }
    };
    let joined = join(token("d-member").await, "s-1").await;
    assert_eq!(joined["success"], true, "{joined}");
    let mirror = bob
        .db
        .with_conn(|conn| kronn::db::discussions::find_discussion_by_shared_id(conn, "s-member"))
        .await
        .unwrap();
    assert_eq!(joined["data"]["disc_id"].as_str(), mirror.as_deref());

    let widened = join(token("d-other").await, "s-2").await;
    assert_eq!(widened["success"], true, "{widened}");
    let detail = get_json(router(&alice), "/api/discussions/d-other").await.1;
    assert_eq!(
        detail["data"]["shared_with"],
        serde_json::json!([bob_id]),
        "{detail}"
    );
}

/// Round 2 (review P5) — a contact's revision drops the later replies that
/// came from that same contact; a reply written here, or delivered by another
/// member, stays.
#[tokio::test]
async fn kt2369_a_peer_revision_drops_only_its_own_later_replies() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-drop", "s-drop", &[&member, "c-other"]).await;
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    for (id, role, agent, content) in [
        ("m-peer-first", "User", None, "peer first"),
        (
            "m-peer-agent",
            "Agent",
            Some("Codex"),
            "the peer's agent answers",
        ),
    ] {
        send_frame(
            &mut peer,
            serde_json::json!({
                "type": "chat_message",
                "shared_discussion_id": "s-drop",
                "message_id": id,
                "from_pseudo": "TestPeer",
                "from_avatar_email": null,
                "from_invite_code": TEST_PEER_CODE,
                "content": content,
                "timestamp": chrono::Utc::now().timestamp_millis(),
                "role": role,
                "agent_type": agent,
            }),
        )
        .await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let ours = type_message(&state, "d-drop", "a question written here").await;
    state
        .db
        .with_conn(|conn| {
            for (id, origin) in [("m-local-agent", None), ("m-other-agent", Some("c-other"))] {
                conn.execute(
                    "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order,
                     tokens_used, origin_contact_id)
                     VALUES (?1, 'd-drop', 'Agent', 'an answer', datetime('now'),
                     (SELECT next_message_seq FROM discussions WHERE id = 'd-drop'), 0, ?2)",
                    rusqlite::params![id, origin],
                )?;
                conn.execute(
                    "UPDATE discussions SET next_message_seq = next_message_seq + 1
                     WHERE id = 'd-drop'",
                    [],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    send_frame(
        &mut peer,
        revision_frame("s-drop", "m-peer-first", "peer first", "drop"),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let left: Vec<String> = state
        .db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM messages WHERE discussion_id = 'd-drop' ORDER BY sort_order",
            )?;
            let ids = stmt
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
        .await
        .unwrap();
    assert_eq!(
        message_content(&state, "m-peer-first").await,
        "rewritten by the peer"
    );
    for kept in [ours.as_str(), "m-local-agent", "m-other-agent"] {
        assert!(
            left.iter().any(|id| id == kept),
            "a peer's revision removed {kept}, which it did not write: {left:?}"
        );
    }
    assert!(
        !left.iter().any(|id| id == "m-peer-agent"),
        "the reply the peer's own revision replaces stays: {left:?}"
    );
}

/// Round 2 — what a contact's frames say about it is not shown: its messages
/// and its rooms carry the name stored for it here, it never writes a system
/// notice, its agent cannot pass for this room's own, and a room title it sends
/// is shown without control characters and capped.
#[tokio::test]
async fn kt2369_a_peer_cannot_pass_for_someone_else() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-spoof", "s-spoof", &[&member]).await;
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    for (id, role, agent) in [
        ("m-system", "System", None),
        ("m-claude", "Agent", Some("ClaudeCode")),
        ("m-codex", "Agent", Some("Codex")),
    ] {
        send_frame(
            &mut peer,
            serde_json::json!({
                "type": "chat_message",
                "shared_discussion_id": "s-spoof",
                "message_id": id,
                "from_pseudo": "Owner of this Kronn",
                "from_avatar_email": null,
                "from_invite_code": TEST_PEER_CODE,
                "content": "hello",
                "timestamp": chrono::Utc::now().timestamp_millis(),
                "role": role,
                "agent_type": agent,
            }),
        )
        .await;
    }
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "discussion_invite",
            "shared_discussion_id": "s-spoof-room",
            "title": format!("Urgent\u{7}\n{}", "x".repeat(300)),
            "from_pseudo": "Owner of this Kronn",
            "from_invite_code": TEST_PEER_CODE,
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let rows: Vec<(String, String, Option<String>, Option<String>)> = state
        .db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, role, agent_type, author_pseudo FROM messages
                 WHERE discussion_id = 'd-spoof' ORDER BY id",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    let row = |id: &str| rows.iter().find(|row| row.0 == id).cloned().unwrap();
    assert_eq!(row("m-system").1, "User", "a peer wrote a system notice");
    assert_eq!(
        row("m-claude").2,
        None,
        "a peer's agent passes for this room's own"
    );
    assert_eq!(row("m-codex").2.as_deref(), Some("Codex"));
    for (id, _, _, author) in &rows {
        assert_eq!(author.as_deref(), Some("TestPeer"), "{id}");
    }
    let detail = get_json(router(&state), "/api/discussions/d-spoof").await.1;
    assert_eq!(detail["data"]["peer_messages"]["m-codex"], "TestPeer");
    let title = state
        .db
        .with_conn(|conn| {
            let id = kronn::db::discussions::find_discussion_by_shared_id(conn, "s-spoof-room")?
                .expect("the received room");
            Ok(kronn::db::discussions::get_discussion(conn, &id)?
                .unwrap()
                .title)
        })
        .await
        .unwrap();
    assert!(
        title.ends_with("TestPeer)") && !title.contains("Owner of this Kronn"),
        "the room names its sharer from the contact list: {title}"
    );
    assert!(!title.chars().any(char::is_control), "{title:?}");
    assert!(title.chars().count() < 160, "{title}");
}

/// Round 2 — a delivery refusal is recorded only from an accepted contact,
/// with P2P on, like any other peer frame.
#[tokio::test]
async fn kt2369_a_delivery_refusal_counts_only_from_an_accepted_contact() {
    let state = test_state();
    enable_p2p(&state).await;
    insert_test_contact(&state, TEST_PEER_CODE, "accepted").await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-gate", "s-gate", &[&member]).await;
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order,
                 tokens_used) VALUES ('m-gate', 'd-gate', 'User', 'hello', datetime('now'), 1, 0)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let undelivered = || {
        let state = state.clone();
        async move {
            state
                .db
                .with_conn(|conn| kronn::db::discussions::list_undelivered(conn, "d-gate"))
                .await
                .unwrap()
        }
    };
    let set_status = |status: &'static str| {
        let (state, id) = (state.clone(), member.clone());
        async move {
            state
                .db
                .with_conn(move |conn| {
                    kronn::db::contacts::update_contact_status(conn, &id, status)?;
                    Ok(())
                })
                .await
                .unwrap()
        }
    };
    let not_member = kronn::models::DeliveryRefusal::NotMember;
    state.p2p.set(false);
    kronn::api::federation::record_refused_delivery(
        &state, &member, "s-gate", "m-gate", not_member,
    )
    .await;
    assert!(undelivered().await.is_empty(), "recorded with P2P off");
    state.p2p.set(true);
    set_status("needs_repair").await;
    kronn::api::federation::record_refused_delivery(
        &state, &member, "s-gate", "m-gate", not_member,
    )
    .await;
    assert!(
        undelivered().await.is_empty(),
        "recorded from a contact that is not accepted"
    );
    set_status("accepted").await;
    kronn::api::federation::record_refused_delivery(
        &state, &member, "s-gate", "m-gate", not_member,
    )
    .await;
    assert_eq!(
        undelivered().await.get("m-gate"),
        Some(&vec!["TestPeer".to_string()])
    );
}

/// Round 2 — the dialing side proves nothing and sends nothing to a listener
/// that cannot prove it holds the contact's pairing: no secret, no proof of
/// its own, no room traffic; and what that listener sends before its proof
/// is ignored.
#[tokio::test]
async fn kt2369_an_impostor_listener_gets_no_secret_and_no_room_frame() {
    let (alice, _) = instance("Alice", true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let outbound = "5e".repeat(32);
    let code = format!("kronn:Bob@127.0.0.1:{port}");
    {
        let (code, outbound) = (code.clone(), outbound.clone());
        alice
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now();
                kronn::db::contacts::insert_contact(
                    conn,
                    &kronn::models::Contact {
                        id: "c-bob".into(),
                        pseudo: "Bob".into(),
                        avatar_email: None,
                        kronn_url: format!("http://127.0.0.1:{port}"),
                        invite_code: code,
                        status: "pending".into(),
                        created_at: now,
                        updated_at: now,
                    },
                )?;
                kronn::db::contacts::set_pairing_secrets(
                    conn,
                    "c-bob",
                    &kronn::db::contacts::hash_secret(&"7a".repeat(32)),
                    &outbound,
                )?;
                kronn::db::contacts::update_contact_status(conn, "c-bob", "accepted")?;
                Ok(())
            })
            .await
            .unwrap();
    }
    shared_room(&alice, "d-bob", "s-bob", &["c-bob"]).await;
    let impostor = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let (mut tx, mut rx) = StreamExt::split(ws);
        let mut heard = Vec::new();
        let deadline = tokio::time::Instant::now() + 6 * SECOND;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout_at(deadline, StreamExt::next(&mut rx)).await
        {
            let tokio_tungstenite::tungstenite::Message::Text(text) = frame else {
                continue;
            };
            let text = text.to_string();
            if text.contains("\"peer_hello\"") {
                // Room traffic before any proof, then a challenge it cannot prove.
                for early in [
                    serde_json::json!({
                        "type": "discussion_invite",
                        "shared_discussion_id": "s-early",
                        "title": "Early",
                        "from_pseudo": "Bob",
                        "from_invite_code": "kronn:Bob@127.0.0.1:1",
                    }),
                    serde_json::json!({
                        "type": "chat_message",
                        "shared_discussion_id": "s-bob",
                        "message_id": "m-early",
                        "from_pseudo": "Bob",
                        "from_avatar_email": null,
                        "from_invite_code": "kronn:Bob@127.0.0.1:1",
                        "content": "early",
                        "timestamp": chrono::Utc::now().timestamp_millis(),
                    }),
                ] {
                    let _ = tx
                        .send(tokio_tungstenite::tungstenite::Message::Text(
                            early.to_string().into(),
                        ))
                        .await;
                }
                let challenge = WsMessage::PeerChallenge {
                    nonce: kronn::core::peer_links::new_nonce(),
                    proof: "ab".repeat(32),
                };
                let _ = tx
                    .send(tokio_tungstenite::tungstenite::Message::Text(
                        serde_json::to_string(&challenge).unwrap().into(),
                    ))
                    .await;
            }
            heard.push(text);
        }
        heard
    });
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    tokio::time::sleep(2 * SECOND).await;
    let _ = type_message(&alice, "d-bob", "for Bob only").await;
    let heard = impostor.await.unwrap();
    dialer.abort();
    assert!(
        heard.iter().any(|frame| frame.contains("\"peer_hello\"")),
        "the dialer never reached the listener: {heard:?}"
    );
    for frame in &heard {
        assert!(
            !frame.contains(&outbound),
            "the secret crossed the wire: {frame}"
        );
        assert!(
            !frame.contains(&kronn::db::contacts::hash_secret(&outbound)),
            "the secret's hash crossed the wire: {frame}"
        );
        for kind in [
            "peer_proof",
            "chat_message",
            "discussion_invite",
            "presence",
            "disc_sync_request",
        ] {
            assert!(
                !frame.contains(&format!("\"{kind}\"")),
                "the dialer sent {kind} to a listener that proved nothing: {frame}"
            );
        }
    }
    let early = alice
        .db
        .with_conn(|conn| {
            Ok((
                kronn::db::discussions::find_discussion_by_shared_id(conn, "s-early")?,
                conn.query_row(
                    "SELECT COUNT(*) FROM messages WHERE id = 'm-early'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(
        early,
        (None, 0),
        "a frame sent before the proof was ingested"
    );
}

/// D14 — the side that handed out the code hears that the contact paired.
#[tokio::test]
async fn kt2370_the_side_that_gave_the_code_hears_the_pairing() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let mut bus = bob.ws_broadcast.subscribe();
    let (_, alice_id) = pair(&alice, &bob).await;
    let mut heard = None;
    while let Ok(event) = bus.try_recv() {
        let event = serde_json::to_value(&event).unwrap();
        if event["type"] == "contact_changed" {
            heard = Some(event);
        }
    }
    let heard = heard.expect("Bob is never told that Alice paired");
    assert_eq!(heard["contact_id"], alice_id.as_str());
    assert_eq!(heard["pseudo"], "Alice");
    assert_eq!(heard["change"], "paired");
}

/// D2 and D12 — a received room speaks the receiver's language, names its
/// sharer in it, and never starts the receiver's agent on its own.
#[tokio::test]
async fn kt2371_a_received_room_takes_the_receivers_language_and_no_agent() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2371_a_received_room_takes_the_receivers_language_and_no_agent",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    {
        let mut cfg = state.config.write().await;
        cfg.language = "es".into();
        cfg.ui_language = "es".into();
    }
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "discussion_invite",
            "shared_discussion_id": "s-received",
            "title": "Design Review",
            "from_pseudo": "TestPeer",
            "from_invite_code": TEST_PEER_CODE,
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let (disc, no_agent) = state
        .db
        .with_conn(|conn| {
            let id = kronn::db::discussions::find_discussion_by_shared_id(conn, "s-received")?
                .expect("the received room");
            Ok((
                kronn::db::discussions::get_discussion(conn, &id)?.unwrap(),
                kronn::db::discussions::get_disc_no_agent(conn, &id)?.unwrap(),
            ))
        })
        .await
        .unwrap();
    assert_eq!(
        disc.language, "es",
        "the copy keeps a language the receiver did not choose"
    );
    assert_eq!(disc.title, "Design Review (compartida por TestPeer)");
    assert!(no_agent, "a received room starts the receiver's agent");
}

/// D13 — the sharer takes a room back from one contact; the others keep it.
#[tokio::test]
async fn kt2371_unsharing_takes_the_room_back_from_that_contact_only() {
    let state = test_state();
    shared_room(&state, "d-unshare", "s-unshare", &["c-bob", "c-carol"]).await;
    let (_, removed) = delete_json(router(&state), "/api/discussions/d-unshare/share/c-bob").await;
    assert_eq!(removed["success"], true, "{removed}");
    let detail = get_json(router(&state), "/api/discussions/d-unshare")
        .await
        .1;
    assert_eq!(
        detail["data"]["shared_with"],
        serde_json::json!(["c-carol"])
    );
    let (_, again) = delete_json(router(&state), "/api/discussions/d-unshare/share/c-bob").await;
    assert_eq!(again["success"], false, "{again}");
}

/// KT-2401 — a discussion shared while the contact is offline reaches it when
/// it dials in, with nothing to do; one taken back meanwhile never does.
#[tokio::test]
async fn kt2401_a_share_made_offline_reaches_the_contact_when_it_dials_in() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_a_share_made_offline_reaches_the_contact_when_it_dials_in",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    // No link is up: both shares are made while Bob is offline.
    let kept = share_new_room(&alice, "d-kept", &bob_id).await;
    let taken = share_new_room(&alice, "d-taken", &bob_id).await;
    let (_, removed) = delete_json(
        router(&alice),
        &format!("/api/discussions/d-taken/share/{bob_id}"),
    )
    .await;
    assert_eq!(removed["success"], true, "{removed}");

    let dialer = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    let reached = receives_room(&bob, &kept).await;
    tokio::time::sleep(SECOND).await;
    let leaked = receives_room(&bob, &taken).await;
    dialer.abort();
    assert!(
        reached,
        "a share made while Bob was offline never reached him"
    );
    assert!(
        !leaked,
        "a share taken back before Bob came online reached him"
    );
}

/// KT-2401 — the same when this side dials the contact.
#[tokio::test]
async fn kt2401_a_share_made_offline_reaches_the_contact_when_it_is_dialled() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_a_share_made_offline_reaches_the_contact_when_it_is_dialled",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    let shared = share_new_room(&alice, "d-dialled", &bob_id).await;

    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    let reached = receives_room(&bob, &shared).await;
    dialer.abort();
    assert!(
        reached,
        "a share made while Bob was offline never reached him when Alice dialled"
    );
}

/// KT-2401 — the detail names the members a share has not reached yet, so
/// the panel says it waits for them: Bob while offline, nobody once told; a
/// member taken back leaves the list.
#[tokio::test]
async fn kt2401_the_detail_names_the_members_a_share_has_not_reached() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_the_detail_names_the_members_a_share_has_not_reached",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    let shared = share_new_room(&alice, "d-waits", &bob_id).await;
    assert_eq!(
        share_pending(&alice, "d-waits").await,
        serde_json::json!([bob_id])
    );
    share_new_room(&alice, "d-back", &bob_id).await;
    delete_json(
        router(&alice),
        &format!("/api/discussions/d-back/share/{bob_id}"),
    )
    .await;
    assert_eq!(share_pending(&alice, "d-back").await, serde_json::json!([]));

    let dialer = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    assert!(receives_room(&bob, &shared).await);
    let deadline = tokio::time::Instant::now() + 5 * SECOND;
    while share_pending(&alice, "d-waits").await != serde_json::json!([])
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(SECOND / 5).await;
    }
    dialer.abort();
    assert_eq!(
        share_pending(&alice, "d-waits").await,
        serde_json::json!([]),
        "a share that reached Bob still says it waits for him"
    );
}

/// A process answering at a contact's address: a claim gets `claim`, a file
/// fetch gets `file`, each with a proof made with `key` (an answer from a
/// side that holds the pairing) or with a made-up one.
async fn fake_host(
    claim: kronn::api::disc_invite::ClaimByTokenResponse,
    file: Vec<u8>,
    key: Option<String>,
) -> std::net::SocketAddr {
    use base64::Engine;
    let proof = std::sync::Arc::new(move |route: &str, body: &Value, digest: &str| match &key {
        Some(key) => kronn::core::peer_links::response_proof(
            key,
            route,
            body["nonce"].as_str().unwrap_or_default(),
            digest,
        ),
        None => "ab".repeat(32),
    });
    let claim_proof = proof.clone();
    let app = Router::new()
        .route(
            "/api/disc/claim-by-token",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let mut answer = claim.clone();
                answer.proof = claim_proof(
                    kronn::core::peer_links::CLAIM_ROUTE,
                    &body,
                    &answer.digest(),
                );
                async move { axum::Json(serde_json::json!({ "success": true, "data": answer })) }
            }),
        )
        .route(
            "/api/disc/fetch-file",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let mut answer = kronn::api::disc_invite::FetchFileResponse {
                    found: true,
                    filename: Some("planted.txt".into()),
                    mime_type: Some("text/plain".into()),
                    data_base64: Some(base64::engine::general_purpose::STANDARD.encode(&file)),
                    proof: String::new(),
                };
                answer.proof = proof(
                    kronn::core::peer_links::FETCH_FILE_ROUTE,
                    &body,
                    &answer.digest(Some(&file)),
                );
                async move { axum::Json(serde_json::json!({ "success": true, "data": answer })) }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    addr
}

/// The contact `contact_id` of `state` is now reached at `addr`.
async fn move_contact(state: &AppState, contact_id: &str, addr: std::net::SocketAddr) {
    let id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE contacts SET kronn_url = ?1 WHERE id = ?2",
                rusqlite::params![format!("http://{addr}"), id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// `POST /api/discussions/peer-join` on `state` with `token`.
async fn peer_join(state: &AppState, token: &str, session: &str) -> Value {
    post_json(
        router(state),
        "/api/discussions/peer-join",
        serde_json::json!({ "token": token, "agent_type": "Codex", "session_id": session }),
    )
    .await
    .1
}

/// A join code `state` mints for its discussion `disc`.
async fn join_code(state: &AppState, disc: &str) -> String {
    let (_, invite) = post_json(
        router(state),
        &format!("/api/discussions/{disc}/invite-peer"),
        serde_json::json!({}),
    )
    .await;
    invite["data"]["token"]
        .as_str()
        .expect("a join code")
        .to_owned()
}

async fn discussion_of(state: &AppState, shared_id: &str) -> Option<String> {
    let sid = shared_id.to_owned();
    state
        .db
        .with_conn(move |conn| kronn::db::discussions::find_discussion_by_shared_id(conn, &sid))
        .await
        .unwrap()
}

/// Review round 3c (BLOCKING 1) — an answer counts only with its host's proof
/// over it: a process answering at a contact's address without the pairing
/// puts no file into a discussion and binds no copy, while the real host's
/// file still arrives.
#[tokio::test]
async fn kt2369_an_answer_without_the_hosts_proof_is_refused() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    shared_room(&alice, "d-c1", "s-c1", &[&bob_id]).await;
    let path = std::env::temp_dir().join(format!("kt2369-c1-{}.txt", uuid::Uuid::new_v4()));
    std::fs::write(&path, b"the real file").unwrap();
    let on_disk = path.to_string_lossy().to_string();
    alice
        .db
        .with_conn(move |conn| {
            kronn::db::discussions::insert_context_file(
                conn,
                "f-real",
                "d-c1",
                "real.txt",
                "text/plain",
                13,
                "",
                Some(&on_disk),
            )
            .map_err(|e| anyhow::anyhow!(e))
        })
        .await
        .unwrap();
    // Bob's copy, bound to Alice, and the message the files are attached to.
    let host = alice_id.clone();
    bob.db
        .with_conn(move |conn| {
            let disc = kronn::db::discussions::ensure_mirror_with_host(
                conn,
                "s-c1",
                "Shared",
                "Alice",
                &host,
                false,
                &kronn::db::discussions::MirrorSettings::default(),
            )?;
            conn.execute(
                "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order, tokens_used, origin_contact_id)
                 VALUES ('m-c1', ?1, 'User', 'files', datetime('now'), 1, 0, ?2)",
                [&disc, &host],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let from = kronn::api::ws::PeerAuth::ContactId(alice_id.clone());
    let fetch = |file_id: &'static str| {
        let (bob, from) = (bob.clone(), from.clone());
        async move {
            kronn::api::federation::fetch_and_store_attachment(
                &bob,
                "s-c1",
                "m-c1",
                file_id,
                "f.txt",
                "text/plain",
                13,
                &from,
            )
            .await;
            bob.db
                .with_conn(move |conn| {
                    kronn::db::discussions::context_file_exists(conn, file_id)
                        .map_err(|e| anyhow::anyhow!(e))
                })
                .await
                .unwrap()
        }
    };
    assert!(fetch("f-real").await, "the real host's file did not arrive");
    let token = join_code(&alice, "d-c1").await;

    // Something else answers at Alice's address now.
    let impostor = fake_host(
        kronn::api::disc_invite::ClaimByTokenResponse {
            found: true,
            shared_id: Some("s-planted".into()),
            title: Some("Planted".into()),
            proof: String::new(),
        },
        b"a planted file".to_vec(),
        None,
    )
    .await;
    move_contact(&bob, &alice_id, impostor).await;
    assert!(
        !fetch("f-planted").await,
        "a file answered without the host's proof was stored"
    );
    let joined = peer_join(&bob, &token, "s-c1-join").await;
    assert_eq!(joined["success"], false, "{joined}");
    assert_eq!(
        discussion_of(&bob, "s-planted").await,
        None,
        "a copy was made of a discussion an impostor named"
    );
}

/// Review round 3b (item 4) — even with an answer its host proved, a join
/// binds only that host's own copy: never a discussion hosted here, never a
/// copy received from another contact.
#[tokio::test]
async fn kt2369_a_join_through_a_contact_binds_only_that_contacts_copy() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    shared_room(&alice, "d-c4", "s-c4", &[&bob_id]).await;
    let token = join_code(&alice, "d-c4").await;
    // On Bob's side: a discussion he hosts, shared with nobody, and a copy he
    // received from Carol.
    shared_room(&bob, "d-own", "s-own", &[]).await;
    bob.db
        .with_conn(|conn| {
            kronn::db::discussions::ensure_mirror_with_host(
                conn,
                "s-carol",
                "Carol's",
                "Carol",
                "c-carol",
                false,
                &kronn::db::discussions::MirrorSettings::default(),
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let aid = alice_id.clone();
    let key = bob
        .db
        .with_conn(move |conn| kronn::db::contacts::inbound_secret_hash(conn, &aid))
        .await
        .unwrap();
    for named in ["s-own", "s-carol"] {
        let host = fake_host(
            kronn::api::disc_invite::ClaimByTokenResponse {
                found: true,
                shared_id: Some(named.into()),
                title: Some("Named".into()),
                proof: String::new(),
            },
            Vec::new(),
            key.clone(),
        )
        .await;
        move_contact(&bob, &alice_id, host).await;
        let joined = peer_join(&bob, &token, &format!("join-{named}")).await;
        assert_eq!(joined["success"], false, "{named}: {joined}");
    }
    let members = |id: &'static str| {
        let bob = bob.clone();
        async move {
            bob.db
                .with_conn(move |conn| {
                    Ok(kronn::db::discussions::get_discussion(conn, id)?
                        .unwrap()
                        .shared_with)
                })
                .await
                .unwrap()
        }
    };
    assert!(
        members("d-own").await.is_empty(),
        "a discussion hosted here was shared through a join"
    );
    let carol_copy = discussion_of(&bob, "s-carol").await.unwrap();
    let carol_members = bob
        .db
        .with_conn(move |conn| {
            Ok(kronn::db::discussions::get_discussion(conn, &carol_copy)?
                .unwrap()
                .shared_with)
        })
        .await
        .unwrap();
    assert_eq!(carol_members, vec!["c-carol".to_string()]);
}

/// Review round 3c (item 6) — a host's refusal of a join code is read from
/// its code, never its English sentence, and the joining side answers with
/// that code too.
#[tokio::test]
async fn kt2369_a_join_code_refused_by_its_host_carries_its_code() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    shared_room(&alice, "d-c6", "s-c6", &[&bob_id]).await;
    let token = join_code(&alice, "d-c6").await;
    let aid = alice_id.clone();
    let key = bob
        .db
        .with_conn(move |conn| kronn::db::contacts::inbound_secret_hash(conn, &aid))
        .await
        .unwrap()
        .unwrap();
    let app = Router::new().route(
        "/api/disc/claim-by-token",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| async move {
            let proof = kronn::core::peer_links::response_proof(
                &key,
                kronn::api::disc_invite::CLAIM_ROUTE,
                body["nonce"].as_str().unwrap(),
                &kronn::core::peer_links::answer_digest(&["room_not_shared"]),
            );
            axum::Json(serde_json::json!({
                "success": false,
                "error_code": "room_not_shared",
                "error_params": { "proof": proof },
                "error": "Worded in another language",
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    move_contact(&bob, &alice_id, addr).await;
    let refused = peer_join(&bob, &token, "s-c6-join").await;
    assert_eq!(refused["error_code"], "room_not_shared", "{refused}");
}

/// Review round 3c (item 2, R2-G1, R2-G2) — whoever redeems a pairing code
/// under a deleted contact's public invite code is not that contact until a
/// handshake this side dialled to its address proved the new pairing: its
/// former rooms are neither offered nor given back, even after this side
/// dialled an address that does not hold that pairing.
#[tokio::test]
async fn kt2370_a_redeemer_under_a_deleted_contacts_code_is_given_nothing_back() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    let bob_code = contact_named(&alice, "Bob").await.unwrap().invite_code;
    shared_room(&alice, "d-g2", "s-g2", &[&bob_id]).await;
    let (_, deleted) = delete_json(router(&alice), &format!("/api/contacts/{bob_id}")).await;
    assert_eq!(deleted["success"], true);
    let code = offer(&alice, None).await["data"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, offer_secret) = code.rsplit_once('#').unwrap();
    let (_, paired) = post_json(
        router(&alice),
        "/api/contacts/pair",
        serde_json::json!({
            "from_invite_code": bob_code,
            "offer_secret": offer_secret,
            "reverse_secret": "cd".repeat(32),
        }),
    )
    .await;
    assert_eq!(paired["success"], true, "{paired}");
    let redeemer = contact_named(&alice, "Bob").await.unwrap().id;
    let not_given = |label: &'static str| {
        let (alice, redeemer) = (alice.clone(), redeemer.clone());
        async move {
            let offered = get_json(router(&alice), "/api/contacts/former-rooms")
                .await
                .1;
            assert_eq!(offered["data"], serde_json::json!([]), "{label}: {offered}");
            let (_, given) = post_json(
                router(&alice),
                &format!("/api/contacts/{redeemer}/give-back"),
                serde_json::json!({}),
            )
            .await;
            assert_eq!(
                given["error_code"], "give_back_unproven",
                "{label}: {given}"
            );
            let detail = get_json(router(&alice), "/api/discussions/d-g2").await.1;
            assert!(
                !detail["data"]["shared_with"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m == redeemer.as_str()),
                "{label}: {detail}"
            );
        }
    };
    not_given("before any dial").await;
    // Bob's Kronn still answers at that address, with the former pairing.
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    tokio::time::sleep(3 * SECOND).await;
    dialer.abort();
    not_given("after a dial the address refused").await;
}

/// Review round 3c (item 5, R2-O1) — a message of a shared discussion written
/// before Kronn recorded origins is listed as such, so no edit is offered, and
/// the server's refusal carries its code.
#[tokio::test]
async fn kt2369_a_message_of_unknown_origin_is_listed_and_its_edit_refused_with_a_code() {
    let state = test_state();
    shared_room(&state, "d-o1", "s-o1", &["c-x"]).await;
    let id = type_message(&state, "d-o1", "written before the upgrade").await;
    let mid = id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE messages SET origin_contact_id = 'unknown-origin' WHERE id = ?1",
                [&mid],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let detail = get_json(router(&state), "/api/discussions/d-o1").await.1;
    assert_eq!(detail["data"]["unknown_origin"], serde_json::json!([id]));
    let (_, revised) = post_json(
        router(&state),
        "/api/discussions/d-o1/messages/revise",
        serde_json::json!({
            "message_id": id,
            "content": "edited",
            "expected_revision": "r0",
            "idempotency_key": uuid::Uuid::new_v4().to_string(),
        }),
    )
    .await;
    assert_eq!(revised["success"], false, "{revised}");
    assert_eq!(revised["error_code"], "message_origin_unknown", "{revised}");
    assert_eq!(
        message_content(&state, &id).await,
        "written before the upgrade"
    );
}

/// Review round 3b (items 2 and 5) — what a peer sends is stored as its
/// contact's message and re-broadcast as stored: under the stored name and
/// code, never as this side's agent (a plan action in it proposes nothing),
/// and only under an id this side never used and that is none of Kronn's own.
#[tokio::test]
async fn kt2369_a_peers_message_is_stored_and_re_broadcast_as_a_contacts() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-peer", "s-peer", &[&member]).await;
    let mine = type_message(&state, "d-peer", "written here").await;
    let mut bus = state.ws_broadcast.subscribe();
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    let fence =
        "```kronn-plan-action\n{\"action\":\"create_many\",\"tasks\":[{\"title\":\"A\"}]}\n```";
    let long_id = "m".repeat(129);
    for (id, content) in [
        ("m-plan", fence),
        (mine.as_str(), "overwritten by a peer"),
        ("kronn-notice-1", "under a reserved id"),
        (long_id.as_str(), "under an id too long"),
        ("m with spaces", "under an id out of shape"),
    ] {
        send_frame(
            &mut peer,
            serde_json::json!({
                "type": "chat_message",
                "shared_discussion_id": "s-peer",
                "message_id": id,
                "from_pseudo": "Owner of this Kronn",
                "from_avatar_email": null,
                "from_invite_code": "kronn:Owner@127.0.0.1:1",
                "content": content,
                "timestamp": chrono::Utc::now().timestamp_millis(),
                "role": "Agent",
                "agent_type": "Codex",
            }),
        )
        .await;
    }
    let frame = tokio::time::timeout(5 * SECOND, async {
        loop {
            match bus.recv().await {
                Ok(msg) => {
                    let frame = serde_json::to_value(&msg).unwrap();
                    if frame["type"] == "chat_message" && frame["message_id"] == "m-plan" {
                        return frame;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(e) => panic!("{e}"),
            }
        }
    })
    .await
    .expect("the peer's message is re-broadcast");
    assert_eq!(frame["from_pseudo"], "TestPeer", "{frame}");
    assert_eq!(frame["from_invite_code"], TEST_PEER_CODE, "{frame}");
    assert_eq!(frame["agent_type"], "Codex", "{frame}");
    tokio::time::sleep(SECOND / 2).await;
    assert_eq!(message_content(&state, &mine).await, "written here");
    let (stored, proposals) = state
        .db
        .with_conn(|conn| {
            let stored = conn
                .prepare("SELECT id FROM messages WHERE discussion_id = 'd-peer' ORDER BY id")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let proposals: i64 = conn.query_row(
                "SELECT COUNT(*) FROM planning_proposals WHERE discussion_id = 'd-peer'",
                [],
                |row| row.get(0),
            )?;
            Ok((stored, proposals))
        })
        .await
        .unwrap();
    assert_eq!(proposals, 0, "a peer's message proposed a plan action here");
    let mut expected = vec!["m-plan".to_string(), mine.clone()];
    expected.sort();
    assert_eq!(
        stored, expected,
        "a message under a reserved or malformed id was stored"
    );
}

/// Review round 3b (item 7b) — an older Kronn is told to update whether P2P is
/// on or off here: the answer says nothing of this side's setting.
#[tokio::test]
async fn kt2369_an_older_peer_is_told_to_update_whatever_the_p2p_setting() {
    for on in [false, true] {
        let state = test_state();
        if on {
            enable_p2p(&state).await;
        }
        let secret = "ab".repeat(32);
        for (route, body) in [
            (
                "/api/disc/claim-by-token",
                serde_json::json!({ "token": "t", "from_invite_code": "kronn:Old@127.0.0.1:1", "secret": secret }),
            ),
            (
                "/api/disc/fetch-file",
                serde_json::json!({ "file_id": "f", "from_invite_code": "kronn:Old@127.0.0.1:1", "secret": secret }),
            ),
        ] {
            let (_, answer) = post_json(router(&state), route, body).await;
            assert_eq!(
                answer["error"],
                kronn::api::ws::WS_OUTDATED_REASON,
                "P2P {on}, {route}: {answer}"
            );
        }
    }
}

/// KT-2369 (owner decision, review round 3b item 6) — a plain kronn: code that
/// names another machine is refused with its address and the way out, and
/// nothing is stored; so is a code this side would be dialled back at in
/// plain on the network.
#[tokio::test]
async fn kt2369_a_plain_address_on_the_network_is_refused() {
    let (alice, alice_addr) = instance("Alice", true).await;
    let added = add_code(
        &alice,
        &format!("kronn:Bob@192.168.1.9:3140#{}", "ab".repeat(32)),
    )
    .await;
    assert_eq!(added["error_code"], "contact_plain_address", "{added}");
    assert_eq!(added["error_params"]["address"], "192.168.1.9:3140");
    assert!(
        added["error"].as_str().unwrap().contains("kronns:"),
        "{added}"
    );
    assert!(contact_named(&alice, "Bob").await.is_none());

    let (bob, _) = instance("Bob", true).await;
    let code = offer(&bob, None).await["data"].as_str().unwrap().to_owned();
    alice.config.write().await.server.domain = Some("192.168.1.8".into());
    let added = add_code(&alice, &code).await;
    assert_eq!(added["error_code"], "contact_plain_address", "{added}");
    assert_eq!(
        added["error_params"]["address"],
        format!("192.168.1.8:{}", alice_addr.port())
    );
    assert!(contact_named(&alice, "Bob").await.is_none());
}

/// KT-2369 (owner decision, review round 3b item 6) — with
/// `KRONN_ALLOW_PLAIN_CONTACTS=1` a plain address on the network passes that
/// check, and the contact list says its messages travel in clear.
#[tokio::test]
async fn kt2369_the_insecure_lan_opt_in_lets_a_plain_address_through_and_says_so() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_the_insecure_lan_opt_in_lets_a_plain_address_through_and_says_so",
    ) {
        return;
    }
    kronn::core::child_env::set_var("KRONN_ALLOW_INSECURE_LAN", "1");
    kronn::core::child_env::set_var("KRONN_ALLOW_PLAIN_CONTACTS", "0");
    assert!(!kronn::db::contacts::insecure_lan_allowed());
    kronn::core::child_env::set_var("KRONN_ALLOW_INSECURE_LAN", "0");
    kronn::core::child_env::set_var("KRONN_ALLOW_PLAIN_CONTACTS", "1");
    let (alice, _) = instance("Alice", true).await;
    // Nothing answers there: refused as unreachable, past the plain check.
    let added = add_code(&alice, &format!("kronn:Bob@0.0.0.0:1#{}", "ab".repeat(32))).await;
    assert_eq!(added["error_code"], "contact_peer_unreachable", "{added}");
    let (bob, _) = instance("Bob", true).await;
    pair(&alice, &bob).await;
    let bob_id = contact_named(&alice, "Bob").await.unwrap().id;
    move_contact(&alice, &bob_id, "192.168.1.9:3140".parse().unwrap()).await;
    let listed = get_json(router(&alice), "/api/contacts").await.1;
    let bob = listed["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == bob_id.as_str())
        .cloned()
        .unwrap();
    assert_eq!(bob["transport"], "plain_allowed", "{bob}");
}

/// KT-2401 — a discussion hosted here and shared with `member` that has not
/// reached it yet, last changed at `updated_at`.
async fn pending_room(state: &AppState, id: &str, title: &str, member: &str, updated_at: &str) {
    let (id, title, member, at) = (
        id.to_owned(),
        title.to_owned(),
        member.to_owned(),
        updated_at.to_owned(),
    );
    state
        .db
        .with_conn(move |conn| {
            let members = serde_json::to_string(&[&member])?;
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, participants_json,
                 created_at, updated_at, message_count, workspace_mode, no_agent,
                 shared_id, shared_with_json, share_pending_json)
                 VALUES (?1, ?2, 'ClaudeCode', 'fr', '[]', ?3, ?3, 0, 'Direct', 1, ?4, ?5, ?5)",
                rusqlite::params![id, title, at, format!("s-{id}"), members],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// Whether message `message_id` is stored here within `wait`.
async fn stored_within(state: &AppState, message_id: &str, wait: std::time::Duration) -> bool {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let id = message_id.to_owned();
        let held = state
            .db
            .with_conn(move |conn| kronn::db::discussions::message_id_known(conn, &id))
            .await
            .unwrap();
        if held || tokio::time::Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(SECOND / 10).await;
    }
}

/// KT-2445 — a later message here cannot acknowledge a missed one there.
#[tokio::test]
async fn kt2445_catch_up_replays_a_message_before_a_later_one_in_the_same_room() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2445_catch_up_replays_a_message_before_a_later_one_in_the_same_room",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    shared_room(&alice, "host", "s-gap", &[&bob_id]).await;
    received_room(&bob, "copy", "s-gap", &alice_id).await;
    let missed = type_message(&alice, "host", "sent offline").await;
    let later = type_message(&bob, "copy", "already here").await;
    assert!(!stored_within(&bob, &missed, SECOND / 10).await);

    let dialler = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    let arrived = stored_within(&bob, &missed, 10 * SECOND).await;
    dialler.abort();
    assert!(arrived, "the newer local message hid the older one");
    assert_eq!(message_content(&bob, &missed).await, "sent offline");
    assert_eq!(message_content(&bob, &later).await, "already here");
}

/// Review round 4 (finding 1) — the shares that waited for a contact are
/// written by the socket's send half, each checked right before it goes out: a
/// contact that stops reading never holds the receive half, and a share taken
/// back meanwhile is never sent.
#[tokio::test]
async fn kt2401_waiting_shares_never_hold_the_socket_and_none_outlives_its_unshare() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_waiting_shares_never_hold_the_socket_and_none_outlives_its_unshare",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-live", "s-live", &[&member]).await;
    // Far more than the socket buffers hold: the first ones fill them.
    let big = "x".repeat(1 << 20);
    for i in 0..24 {
        pending_room(
            &state,
            &format!("d-big-{i:02}"),
            &format!("{i} {big}"),
            &member,
            &format!("2026-01-01T00:00:{i:02}+00:00"),
        )
        .await;
    }
    for i in 0..3 {
        pending_room(
            &state,
            &format!("d-late-{i}"),
            "Taken back",
            &member,
            &format!("2026-01-01T00:01:{i:02}+00:00"),
        )
        .await;
    }
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    // The contact reads nothing for a while.
    tokio::time::sleep(2 * SECOND).await;
    for i in 0..3 {
        let (_, removed) = delete_json(
            router(&state),
            &format!("/api/discussions/d-late-{i}/share/{member}"),
        )
        .await;
        assert_eq!(removed["success"], true, "{removed}");
    }
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-live",
            "message_id": "m-while-stalled",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "sent while not reading",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    let stored = stored_within(&state, "m-while-stalled", 5 * SECOND).await;
    let mut received = Vec::new();
    while let Some(frame) = next_frame_of_type(&mut rx, "discussion_invite", 5 * SECOND).await {
        received.push(frame["shared_discussion_id"].as_str().unwrap().to_owned());
    }
    assert!(
        stored,
        "a contact that stopped reading held the receive half"
    );
    assert!(!received.is_empty(), "no waiting share reached the contact");
    let leaked: Vec<_> = received
        .iter()
        .filter(|s| s.starts_with("s-d-late-"))
        .collect();
    assert!(
        leaked.is_empty(),
        "shares taken back before they were sent reached the contact: {leaked:?}"
    );
}

/// Review round 4 (finding 2) — a deleted contact leaves no share waiting for
/// it.
#[tokio::test]
async fn kt2401_a_deleted_contact_leaves_no_share_waiting() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, _) = pair(&alice, &bob).await;
    share_new_room(&alice, "d-gone", &bob_id).await;
    assert_eq!(
        share_pending(&alice, "d-gone").await,
        serde_json::json!([bob_id])
    );
    let (_, deleted) = delete_json(router(&alice), &format!("/api/contacts/{bob_id}")).await;
    assert_eq!(deleted["success"], true, "{deleted}");
    assert_eq!(
        share_pending(&alice, "d-gone").await,
        serde_json::json!([]),
        "a deleted contact still has a share waiting for it"
    );
}

/// Review round 4 (finding 2) — the shares waiting for one contact are
/// bounded: past the bound, the oldest stops waiting.
#[tokio::test]
async fn kt2401_the_shares_waiting_for_a_contact_are_bounded() {
    let state = test_state();
    let member = test_contact_id(TEST_PEER_CODE);
    let total = 130;
    for i in 0..total {
        pending_room(
            &state,
            &format!("d-many-{i:03}"),
            "Many",
            &member,
            &format!("2026-01-01T00:{:02}:{:02}+00:00", i / 60, i % 60),
        )
        .await;
    }
    let m = member.clone();
    let (waiting, newest_waits) = state
        .db
        .with_conn(move |conn| {
            // One more share: the bound applies.
            conn.execute(
                "UPDATE discussions SET share_pending_json = '[]', updated_at = '2026-01-02T00:00:00+00:00'
                 WHERE id = 'd-many-129'",
                [],
            )?;
            kronn::db::discussions::update_share_pending(conn, "d-many-129", std::slice::from_ref(&m), &[])?;
            let waiting = kronn::db::discussions::pending_shares_for(conn, &m)?;
            let newest = waiting.iter().any(|(sid, _)| sid == "s-d-many-129");
            Ok((waiting.len(), newest))
        })
        .await
        .unwrap();
    assert!(waiting <= 100, "{waiting} shares wait for one contact");
    assert!(newest_waits, "the newest share was dropped");
}

/// Review round 4 (finding 4) — a refusal answered at a contact's address
/// without its proof is no answer: the join reads as no contact holding the
/// room, never as « not shared with you ».
#[tokio::test]
async fn kt2369_an_unproved_refusal_counts_as_no_answer() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    shared_room(&alice, "d-r4", "s-r4", &[&bob_id]).await;
    let token = join_code(&alice, "d-r4").await;
    let app = Router::new().route(
        "/api/disc/claim-by-token",
        axum::routing::post(|| async {
            axum::Json(serde_json::json!({
                "success": false,
                "error_code": "room_not_shared",
                "error": "not shared",
            }))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    move_contact(&bob, &alice_id, addr).await;
    let joined = peer_join(&bob, &token, "s-r4-join").await;
    assert_eq!(joined["success"], false, "{joined}");
    assert_ne!(
        joined["error_code"], "room_not_shared",
        "an unproved refusal was taken for the host's: {joined}"
    );
}

/// What `tracing` writes on this thread while the guard lives.
fn capture_logs() -> (
    tracing::subscriber::DefaultGuard,
    std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
) {
    #[derive(Clone)]
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
        type Writer = Sink;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }
    let buffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(Sink(buffer.clone()))
        .finish();
    (tracing::subscriber::set_default(subscriber), buffer)
}

/// KT-2409 — a peer's message this side fails to save is logged with its room
/// and id (never its text), answered with a refusal its sender shows, and never
/// re-broadcast.
#[tokio::test]
async fn kt2409_a_peer_message_that_cannot_be_saved_is_logged_and_refused() {
    let (_guard, logs) = capture_logs();
    let state = test_state();
    enable_p2p(&state).await;
    insert_test_contact(&state, TEST_PEER_CODE, "accepted").await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-full", "s-full", &[&member]).await;
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER kt2409_refuse BEFORE INSERT ON main.messages
                 BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let mut bus = state.ws_broadcast.subscribe();
    let frame: WsMessage = serde_json::from_value(serde_json::json!({
        "type": "chat_message",
        "shared_discussion_id": "s-full",
        "message_id": "m-lost",
        "from_pseudo": "TestPeer",
        "from_avatar_email": null,
        "from_invite_code": TEST_PEER_CODE,
        "content": "words that stay private",
        "timestamp": chrono::Utc::now().timestamp_millis(),
    }))
    .unwrap();
    let ingest = kronn::api::ws::ingest_relayable_frame(
        &state,
        &frame,
        &kronn::api::ws::PeerAuth::ContactId(member.clone()),
    )
    .await;
    // KT-2409 (review round 5, S1) — the sender reads that this side could
    // not save it: never « taken back », never « re-pair ».
    let not_stored = kronn::models::DeliveryRefusal::NotStored;
    assert_eq!(
        ingest,
        kronn::api::ws::Ingest::Refused(not_stored),
        "{ingest:?}"
    );
    let refusal = kronn::api::ws::delivery_refusal(&frame, not_stored)
        .expect("the sender is answered with a refusal");
    assert_eq!(
        serde_json::to_value(&refusal).unwrap()["reason"],
        "not_stored",
        "{refusal:?}"
    );
    assert!(
        bus.try_recv().is_err(),
        "a message that was not saved was broadcast"
    );
    assert!(!stored_within(&state, "m-lost", SECOND / 10).await);
    let logs = String::from_utf8(logs.lock().unwrap().clone()).unwrap();
    let line = logs
        .lines()
        .find(|line| line.contains("WARN") && line.contains("m-lost"))
        .unwrap_or_else(|| panic!("no WARN names the message: {logs}"));
    assert!(line.contains("s-full"), "the WARN names no room: {line}");
    assert!(
        !logs.contains("words that stay private"),
        "the log carries the message's text: {logs}"
    );
}

/// `POST /api/contacts/{id}/chat` on `state`: the discussion it opens.
async fn open_chat(state: &AppState, contact_id: &str) -> String {
    let (_, chat) = post_json(
        router(state),
        &format!("/api/contacts/{contact_id}/chat"),
        serde_json::json!({}),
    )
    .await;
    assert_eq!(chat["success"], true, "{chat}");
    chat["data"].as_str().unwrap().to_owned()
}

/// KT-2410 — « Chat » opens the one-to-one chat with a contact, whichever side
/// created it, or a new one: never a group room shared with that contact, nor
/// a room that contact hosts.
#[tokio::test]
async fn kt2410_chat_opens_the_one_to_one_chat_never_a_group_or_a_contacts_room() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2410_chat_opens_the_one_to_one_chat_never_a_group_or_a_contacts_room",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    // Listed before any chat: a group room shared with Bob, and a room Bob hosts.
    shared_room(&alice, "d-group", "s-group", &[&bob_id, "c-carol"]).await;
    let host = bob_id.clone();
    let bobs_room = alice
        .db
        .with_conn(move |conn| {
            kronn::db::discussions::ensure_mirror_with_host(
                conn,
                "s-bobs",
                "Bob's room",
                "Bob",
                &host,
                false,
                &kronn::db::discussions::MirrorSettings::default(),
            )
        })
        .await
        .unwrap();
    let chat = open_chat(&alice, &bob_id).await;
    assert!(
        chat != "d-group" && chat != bobs_room,
        "« Chat » opened a room that is not the one-to-one chat"
    );
    assert_eq!(
        open_chat(&alice, &bob_id).await,
        chat,
        "« Chat » made a second chat instead of opening the first"
    );

    // Bob receives the chat Alice created; his « Chat » opens that one.
    let shared_id = alice
        .db
        .with_conn({
            let chat = chat.clone();
            move |conn| {
                Ok(kronn::db::discussions::get_discussion(conn, &chat)?
                    .unwrap()
                    .shared_id
                    .unwrap())
            }
        })
        .await
        .unwrap();
    let dialer = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    let reached = receives_room(&bob, &shared_id).await;
    dialer.abort();
    assert!(reached, "Alice's chat never reached Bob");
    assert_eq!(
        Some(open_chat(&bob, &alice_id).await),
        discussion_of(&bob, &shared_id).await,
        "Bob's « Chat » did not open the chat Alice created"
    );
}

/// KT-2401 — the mirror already exists when its host takes it back offline.
/// Either side can make the only connection. A later invitation from that
/// same host restores the original room, without a second copy.
async fn offline_withdrawal(host_dials: bool) {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (bob_id, alice_id) = pair(&alice, &bob).await;
    let shared = share_new_room(&alice, "d-before", &bob_id).await;
    let settings = kronn::db::discussions::MirrorSettings::of(&*bob.config.read().await);
    let (sid, host) = (shared.clone(), alice_id.clone());
    let copy = bob
        .db
        .with_conn(move |conn| {
            kronn::db::discussions::ensure_mirror_with_host(
                conn,
                &sid,
                "Offline share",
                "Alice",
                &host,
                false,
                &settings,
            )
        })
        .await
        .unwrap();
    let path = "/api/discussions/d-before/share";
    let remove = format!("{path}/{bob_id}");
    assert_eq!(
        delete_json(router(&alice), &remove).await.1["success"],
        true
    );
    let dialer = tokio::spawn(kronn::core::ws_client::run(if host_dials {
        alice.clone()
    } else {
        bob.clone()
    }));
    for (index, expected) in [false, true, false].into_iter().enumerate() {
        if index == 1 {
            let (_, result) = post_json(
                router(&alice),
                path,
                serde_json::json!({"contact_ids": [bob_id]}),
            )
            .await;
            assert_eq!(result["success"], true, "{result}");
        } else if index == 2 {
            assert_eq!(
                delete_json(router(&alice), &remove).await.1["success"],
                true
            );
        }
        let deadline = tokio::time::Instant::now() + 15 * SECOND;
        loop {
            let (sid, host) = (shared.clone(), alice_id.clone());
            let (id, member) = bob
                .db
                .with_conn(move |conn| {
                    Ok((
                        kronn::db::discussions::find_discussion_by_shared_id(conn, &sid)?,
                        kronn::db::discussions::shared_member(conn, &sid, &host)?,
                    ))
                })
                .await
                .unwrap();
            assert_eq!(id.as_ref(), Some(&copy));
            if member == expected {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "mirror membership still {member} after change {index}, host_dials={host_dials}"
            );
            tokio::time::sleep(SECOND / 10).await;
        }
    }
    dialer.abort();
}

#[tokio::test]
async fn kt2401_offline_withdrawal_when_the_host_dials() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_offline_withdrawal_when_the_host_dials",
    ) {
        return;
    }
    offline_withdrawal(true).await;
}

#[tokio::test]
async fn kt2401_offline_withdrawal_when_the_recipient_dials() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_offline_withdrawal_when_the_recipient_dials",
    ) {
        return;
    }
    offline_withdrawal(false).await;
}

/// KT-2401 — contact ids are local routing data. Only the recorded host can
/// withdraw a mirror. Its decision never propagates to a different contact.
#[tokio::test]
async fn kt2401_only_the_host_withdraws_its_own_mirror() {
    use kronn::api::ws::{ingest_relayable_frame, Ingest, PeerAuth};
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (eve, _) = instance("Eve", true).await;
    let (_, alice_id) = pair(&alice, &bob).await;
    let code = offer(&eve, None).await;
    let added = add_code(&bob, code["data"].as_str().unwrap()).await;
    assert_eq!(added["success"], true);
    let eve_id = contact_named(&bob, "Eve").await.unwrap().id;
    let host = alice_id.clone();
    bob.db
        .with_conn(move |conn| {
            kronn::db::discussions::ensure_mirror_with_host(
                conn,
                "s-copy",
                "Notes",
                "Alice",
                &host,
                false,
                &kronn::db::discussions::MirrorSettings::default(),
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let alice = PeerAuth::ContactId(alice_id.clone());
    let eve = PeerAuth::ContactId(eve_id.clone());
    let notice = WsMessage::ShareWithdrawn {
        shared_discussion_id: "s-copy".into(),
        target_contact: Some(eve_id.clone()),
    };
    assert_eq!(alice.may_receive(&bob, &notice).await, Some(false));
    let wire = serde_json::to_value(&notice).unwrap();
    assert_eq!(
        wire,
        serde_json::json!({"type": "share_withdrawn", "shared_discussion_id": "s-copy"})
    );
    let received: WsMessage = serde_json::from_value(wire).unwrap();
    assert_eq!(
        ingest_relayable_frame(&bob, &received, &eve).await,
        Ingest::Skip
    );
    let Ingest::Broadcast(local) = ingest_relayable_frame(&bob, &received, &alice).await else {
        panic!("host could not withdraw its own mirror");
    };
    assert_eq!(eve.may_receive(&bob, &local).await, Some(false));
    assert_eq!(
        ingest_relayable_frame(&bob, &received, &alice).await,
        Ingest::Skip
    );
    let other = WsMessage::DiscussionInvite {
        shared_discussion_id: "s-copy".into(),
        title: "Other".into(),
        from_pseudo: "Eve".into(),
        from_invite_code: String::new(),
    };
    assert_eq!(
        ingest_relayable_frame(&bob, &other, &eve).await,
        Ingest::Skip
    );
    bob.db
        .with_conn(move |conn| {
            assert!(!kronn::db::discussions::shared_member(
                conn, "s-copy", &eve_id
            )?);
            assert!(!kronn::db::discussions::shared_member(
                conn, "s-copy", &alice_id
            )?);
            Ok(())
        })
        .await
        .unwrap();
}

/// KT-2409 (review round 5, S1) — a contact's Kronn that cannot save a message
/// says so, and the sender records it as such: never as a refusal of a
/// member, which the interface words as « taken back » or « re-pair ».
#[tokio::test]
async fn kt2409_a_storage_failure_reaches_the_sender_as_a_storage_failure() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2409_a_storage_failure_reaches_the_sender_as_a_storage_failure",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;

    // The sending side: the reason a contact gives is kept with the mark.
    shared_room(&state, "d-sent", "s-sent", &[&member]).await;
    let not_saved = type_message(&state, "d-sent", "not saved there").await;
    let refused = type_message(&state, "d-sent", "refused there").await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "delivery_refused",
            "shared_discussion_id": "s-sent",
            "message_id": not_saved,
            "reason": "not_stored",
        }),
    )
    .await;
    // A peer that names no reason refused a member.
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "delivery_refused",
            "shared_discussion_id": "s-sent",
            "message_id": refused,
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-sent").await.1;
    let data = &detail["data"];
    for id in [&not_saved, &refused] {
        assert_eq!(
            data["undelivered"][id],
            serde_json::json!(["TestPeer"]),
            "{detail}"
        );
    }
    assert_eq!(
        data["not_stored"][&not_saved],
        serde_json::json!(["TestPeer"]),
        "a storage failure was recorded as a refusal: {detail}"
    );
    assert!(data["not_stored"][&refused].is_null(), "{detail}");
    // Refused again because it could not be saved (its catch-up, say): the
    // stated reason replaces the default one.
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "delivery_refused",
            "shared_discussion_id": "s-sent",
            "message_id": refused,
            "reason": "not_stored",
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-sent").await.1;
    assert_eq!(
        detail["data"]["not_stored"][&refused],
        serde_json::json!(["TestPeer"]),
        "the first reason stuck: {detail}"
    );
    // A reason only a newer Kronn knows still marks the message, with no
    // cause guessed for it.
    let later = type_message(&state, "d-sent", "refused for a new reason").await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "delivery_refused",
            "shared_discussion_id": "s-sent",
            "message_id": later,
            "reason": "rate_limited",
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-sent").await.1;
    let data = &detail["data"];
    for field in ["undelivered", "unknown_refusal"] {
        assert_eq!(
            data[field][&later],
            serde_json::json!(["TestPeer"]),
            "{detail}"
        );
    }
    assert!(data["not_stored"][&later].is_null(), "{detail}");

    // The receiving side: its answer names the cause.
    shared_room(&state, "d-full", "s-full", &[&member]).await;
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER kt2409_full BEFORE INSERT ON main.messages
                 BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-full",
            "message_id": "m-not-saved",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "lost on the way",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    let answer = next_frame_of_type(&mut rx, "delivery_refused", 3 * SECOND)
        .await
        .expect("the sender is not told");
    assert_eq!(answer["message_id"], "m-not-saved");
    assert_eq!(answer["reason"], "not_stored", "{answer}");
}

/// Review round 7 — a contact cannot toggle the reason of a refusal: the
/// default one gives way once to a stated one, never back. A frame that
/// changes nothing is neither written nor announced.
#[tokio::test]
async fn kt2409_a_refusal_changes_its_reason_once() {
    if crate::own_process::delegated(module_path!(), "kt2409_a_refusal_changes_its_reason_once") {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    shared_room(&state, "d-sent", "s-sent", &[&member]).await;
    let message = type_message(&state, "d-sent", "refused again and again").await;
    let mut bus = state.ws_broadcast.subscribe();
    for reason in [None, Some("not_stored"), None, Some("rate_limited"), None] {
        let mut frame = serde_json::json!({
            "type": "delivery_refused",
            "shared_discussion_id": "s-sent",
            "message_id": message,
        });
        if let Some(reason) = reason {
            frame["reason"] = reason.into();
        }
        send_frame(&mut peer, frame).await;
    }
    tokio::time::sleep(SECOND / 2).await;
    let mut announced = 0;
    while let Ok(event) = bus.try_recv() {
        announced += usize::from(matches!(event, WsMessage::MessageNotDelivered { .. }));
    }
    assert_eq!(announced, 2, "the first refusal and its stated reason only");
    let detail = get_json(router(&state), "/api/discussions/d-sent").await.1;
    assert_eq!(
        detail["data"]["not_stored"][&message],
        serde_json::json!(["TestPeer"]),
        "{detail}"
    );
}

/// Review round 5 (N1) — a contact admitted while room traffic flows reads
/// its welcome first: the dialler drops a room frame written before it, and a
/// share written there would count as delivered. A room frame is put on the
/// bus the moment each link comes up, right before its welcome is queued.
#[tokio::test]
async fn kt2401_no_room_frame_reaches_a_contact_before_its_welcome() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_no_room_frame_reaches_a_contact_before_its_welcome",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    enable_p2p(&state).await;
    let codes: Vec<String> = (0..20)
        .map(|n| format!("kronn:Peer{n}@127.0.0.1:9"))
        .collect();
    for code in &codes {
        insert_test_contact(&state, code, "accepted").await;
    }
    let members: Vec<String> = codes.iter().map(|code| test_contact_id(code)).collect();
    let members: Vec<&str> = members.iter().map(String::as_str).collect();
    shared_room(&state, "d-busy", "s-busy", &members).await;
    let traffic = {
        let state = state.clone();
        let mut bus = state.ws_broadcast.subscribe();
        tokio::spawn(async move {
            while let Ok(event) = bus.recv().await {
                if matches!(event, WsMessage::Presence { online: true, .. }) {
                    let _ = state.ws_broadcast.send(WsMessage::DiscussionInvite {
                        shared_discussion_id: "s-busy".into(),
                        title: "Busy".into(),
                        from_pseudo: "Owner".into(),
                        from_invite_code: String::new(),
                    });
                }
            }
        })
    };
    let wait = 3 * SECOND;
    for code in &codes {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws"))
            .await
            .unwrap();
        let (mut tx, mut rx) = StreamExt::split(ws);
        let nonce = kronn::core::peer_links::new_nonce();
        send_ws(
            &mut tx,
            &WsMessage::PeerHello {
                from_invite_code: code.clone(),
                nonce: nonce.clone(),
                protocol: kronn::core::peer_links::PROTOCOL,
                recheck: false,
            },
        )
        .await;
        let Some(WsMessage::PeerChallenge { nonce: theirs, .. }) =
            next_ws_matching(&mut rx, wait, |m| {
                matches!(m, WsMessage::PeerChallenge { .. })
            })
            .await
        else {
            panic!("{code}: no challenge");
        };
        let proof = kronn::core::peer_links::dialer_proof(
            &kronn::db::contacts::hash_secret(TEST_PEER_SECRET),
            code,
            &nonce,
            &theirs,
        );
        send_ws(&mut tx, &WsMessage::PeerProof { proof }).await;
        let first = tokio::time::timeout(wait, async {
            while let Some(Ok(frame)) = StreamExt::next(&mut rx).await {
                if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                    return serde_json::from_str::<Value>(text.as_ref()).unwrap_or(Value::Null);
                }
            }
            Value::Null
        })
        .await
        .unwrap_or(Value::Null);
        assert_eq!(
            first["type"], "peer_welcome",
            "{code}: a frame came before the welcome: {first}"
        );
        let _ = tx.close().await;
    }
    traffic.abort();
}

/// Review round 5 (N2) — the copies one host has here are checked on its link
/// within a bound, the most recently active first.
#[tokio::test]
async fn kt2401_the_copies_checked_for_one_host_are_bounded() {
    let state = test_state();
    state
        .db
        .with_conn(|conn| {
            for i in 0..130 {
                conn.execute(
                    "INSERT INTO discussions (id, title, agent, language, participants_json,
                     created_at, updated_at, message_count, workspace_mode, no_agent,
                     shared_id, shared_with_json, shared_host_contact_id)
                     VALUES (?1, 'Copy', 'ClaudeCode', 'fr', '[]', ?2, ?2, 0, 'Direct', 1,
                     ?3, '[\"c-host\"]', 'c-host')",
                    rusqlite::params![
                        format!("d-copy-{i:03}"),
                        format!("2026-01-01T00:{:02}:{:02}+00:00", i / 60, i % 60),
                        format!("s-copy-{i:03}"),
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let checks = kronn::api::federation::mirror_checks(&state, "c-host").await;
    assert!(
        checks.len() <= 100,
        "{} copies checked on one link",
        checks.len()
    );
    assert!(
        checks.iter().any(|check| matches!(check,
            WsMessage::DiscSyncRequest { shared_discussion_id, .. }
                if shared_discussion_id == "s-copy-129")),
        "the most recently active copy is not checked"
    );
}

/// Review round 5 (N3) — refusals to a contact that stopped reading are
/// never waited on: what it sends next is still read. Review round 7 — and
/// once it reads again, each room withdrawn since its last visit is told.
#[tokio::test]
async fn kt2401_refusals_to_a_contact_that_stopped_reading_never_hold_the_socket() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_refusals_to_a_contact_that_stopped_reading_never_hold_the_socket",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-live", "s-live", &[&member]).await;
    for i in 0..12 {
        shared_room(&state, &format!("d-gone-{i}"), &format!("s-gone-{i}"), &[]).await;
    }
    // Far more than the socket buffers hold: the writer stalls on them.
    let big = "x".repeat(1 << 20);
    for i in 0..24 {
        pending_room(
            &state,
            &format!("d-big-{i:02}"),
            &format!("{i} {big}"),
            &member,
            &format!("2026-01-01T00:00:{i:02}+00:00"),
        )
        .await;
    }
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    tokio::time::sleep(2 * SECOND).await;
    // Each withdrawn room earns a refusal the stalled writer cannot send yet.
    for i in 0..12 {
        send_frame(
            &mut peer,
            serde_json::json!({
                "type": "disc_sync_request",
                "shared_discussion_id": format!("s-gone-{i}"),
                "since_timestamp": 0,
            }),
        )
        .await;
    }
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-live",
            "message_id": "m-after-refusals",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "still read",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    assert!(
        stored_within(&state, "m-after-refusals", 5 * SECOND).await,
        "refusals waiting on a contact that stopped reading held the receive half"
    );
    let mut withdrawn = 0;
    while withdrawn < 12
        && next_frame_of_type(&mut rx, "share_withdrawn", 10 * SECOND)
            .await
            .is_some()
    {
        withdrawn += 1;
    }
    assert_eq!(
        withdrawn, 12,
        "withdrawals were lost while the writer stalled"
    );
}

/// Review round 5 (N3) — the same on a socket this side dialled.
#[tokio::test]
async fn kt2401_refusals_to_a_dialled_contact_that_stopped_reading_never_hold_the_socket() {
    let (alice, _) = instance("Alice", true).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let theirs = "7a".repeat(32);
    let ours = "5e".repeat(32);
    {
        let (theirs, ours) = (theirs.clone(), ours.clone());
        alice
            .db
            .with_conn(move |conn| {
                let now = chrono::Utc::now();
                kronn::db::contacts::insert_contact(
                    conn,
                    &kronn::models::Contact {
                        id: "c-bob".into(),
                        pseudo: "Bob".into(),
                        avatar_email: None,
                        kronn_url: format!("http://127.0.0.1:{port}"),
                        invite_code: format!("kronn:Bob@127.0.0.1:{port}"),
                        status: "pending".into(),
                        created_at: now,
                        updated_at: now,
                    },
                )?;
                kronn::db::contacts::set_pairing_secrets(
                    conn,
                    "c-bob",
                    &kronn::db::contacts::hash_secret(&theirs),
                    &ours,
                )?;
                kronn::db::contacts::update_contact_status(conn, "c-bob", "accepted")?;
                Ok(())
            })
            .await
            .unwrap();
    }
    shared_room(&alice, "d-bob", "s-bob", &["c-bob"]).await;
    for i in 0..12 {
        shared_room(&alice, &format!("d-gone-{i}"), &format!("s-gone-{i}"), &[]).await;
    }
    let (linked_tx, linked) = tokio::sync::oneshot::channel();
    let (read_tx, read_again) = tokio::sync::oneshot::channel::<()>();
    // Bob answers the handshake, then reads nothing more.
    let bob = tokio::spawn(async move {
        use tokio_tungstenite::tungstenite::Message;
        let (stream, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let (mut tx, mut rx) = StreamExt::split(ws);
        let wait = 5 * SECOND;
        let Some(WsMessage::PeerHello {
            from_invite_code,
            nonce,
            ..
        }) = next_ws_matching(&mut rx, wait, |m| matches!(m, WsMessage::PeerHello { .. })).await
        else {
            panic!("no hello");
        };
        let listener_nonce = kronn::core::peer_links::new_nonce();
        let proof = kronn::core::peer_links::listener_proof(
            &kronn::db::contacts::hash_secret(&theirs),
            &from_invite_code,
            &nonce,
            &listener_nonce,
        );
        send_ws(
            &mut tx,
            &WsMessage::PeerChallenge {
                nonce: listener_nonce,
                proof,
            },
        )
        .await;
        next_ws_matching(&mut rx, wait, |m| matches!(m, WsMessage::PeerProof { .. }))
            .await
            .expect("no proof");
        send_ws(
            &mut tx,
            &WsMessage::PeerWelcome {
                protocol: kronn::core::peer_links::PROTOCOL,
            },
        )
        .await;
        let _ = linked_tx.send(());
        // Alice's writer stalls on what Bob does not read.
        tokio::time::sleep(3 * SECOND).await;
        let mut frames: Vec<Value> = (0..12)
            .map(|i| {
                serde_json::json!({
                    "type": "disc_sync_request",
                    "shared_discussion_id": format!("s-gone-{i}"),
                    "since_timestamp": 0,
                })
            })
            .collect();
        frames.push(serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-bob",
            "message_id": "m-from-bob",
            "from_pseudo": "Bob",
            "from_avatar_email": null,
            "from_invite_code": format!("kronn:Bob@127.0.0.1:{port}"),
            "content": "still read",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }));
        for frame in frames {
            tx.send(Message::Text(frame.to_string().into()))
                .await
                .unwrap();
        }
        // Bob reads again once Alice is shown to read on: every answer comes.
        let _ = read_again.await;
        let mut withdrawn = 0;
        while withdrawn < 12
            && next_ws_matching(&mut rx, 10 * SECOND, |m| {
                matches!(m, WsMessage::ShareWithdrawn { .. })
            })
            .await
            .is_some()
        {
            withdrawn += 1;
        }
        withdrawn
    });
    let dialer = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    tokio::time::timeout(10 * SECOND, linked)
        .await
        .expect("Alice never completed the handshake")
        .unwrap();
    tokio::time::sleep(SECOND / 2).await;
    let big = "x".repeat(1 << 20);
    for i in 0..24 {
        let _ = alice.ws_broadcast.send(WsMessage::ChatMessage {
            shared_discussion_id: "s-bob".into(),
            message_id: format!("m-big-{i:02}"),
            from_pseudo: "Alice".into(),
            from_avatar_email: None,
            from_invite_code: String::new(),
            content: big.clone(),
            timestamp: chrono::Utc::now().timestamp_millis(),
            role: Default::default(),
            channel: Default::default(),
            agent_type: None,
            target_agents: vec![],
            targets: vec![],
            reply_to_message_id: None,
            relayed_author_code: None,
        });
    }
    let stored = stored_within(&alice, "m-from-bob", 8 * SECOND).await;
    let _ = read_tx.send(());
    let withdrawn = tokio::time::timeout(30 * SECOND, bob).await;
    dialer.abort();
    assert!(
        stored,
        "refusals waiting on a dialled contact that stopped reading held the receive half"
    );
    assert_eq!(
        withdrawn.ok().and_then(Result::ok),
        Some(12),
        "withdrawals were lost while the writer stalled"
    );
}

/// A chat message from the test peer into `room`, under `message_id`.
fn peer_chat(room: &str, message_id: &str) -> Value {
    serde_json::json!({
        "type": "chat_message",
        "shared_discussion_id": room,
        "message_id": message_id,
        "from_pseudo": "TestPeer",
        "from_avatar_email": null,
        "from_invite_code": TEST_PEER_CODE,
        "content": "refused here",
        "timestamp": chrono::Utc::now().timestamp_millis(),
    })
}

/// Review round 7 — no answer repeats an id longer than any Kronn makes: a
/// contact that stopped reading cannot pile such answers up here.
#[tokio::test]
async fn kt2401_no_answer_repeats_an_id_no_kronn_makes() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2401_no_answer_repeats_an_id_no_kronn_makes",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    let sync = |room: &str| {
        serde_json::json!({
            "type": "disc_sync_request",
            "shared_discussion_id": room,
            "since_timestamp": 0,
        })
    };
    let long = "s".repeat(129);
    for frame in [
        sync(&long),
        peer_chat(&long, "m-short"),
        peer_chat("s-unknown", &"m".repeat(129)),
        peer_chat("s-unknown", "m-answered"),
        sync("s-answered"),
    ] {
        send_frame(&mut peer, frame).await;
    }
    let mut answers = Vec::new();
    while let Ok(Some(Ok(frame))) = tokio::time::timeout(3 * SECOND, StreamExt::next(&mut rx)).await
    {
        let tokio_tungstenite::tungstenite::Message::Text(text) = frame else {
            continue;
        };
        let value: Value = serde_json::from_str(text.as_ref()).unwrap_or(Value::Null);
        let id = match value["type"].as_str() {
            Some("delivery_refused") => &value["message_id"],
            Some("share_withdrawn") => &value["shared_discussion_id"],
            _ => continue,
        };
        answers.push(id.as_str().unwrap_or_default().to_owned());
        if answers.last().is_some_and(|id| id == "s-answered") {
            break;
        }
    }
    assert_eq!(answers, ["m-answered", "s-answered"]);
}

/// Review round 7 — a database error before the sender's membership is known
/// closes the socket, as a revocation does: only a failed write is answered
/// « not saved ». Review round 8 — it is logged with the SQLite code and no
/// unbounded id, and the contact's next link asks again for what this side
/// missed, once that request can be built.
#[tokio::test]
async fn kt2409_a_failed_membership_check_is_never_answered_as_not_stored() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2409_a_failed_membership_check_is_never_answered_as_not_stored",
    ) {
        return;
    }
    let (_guard, sink) = capture_logs();
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-room", "s-room", &[&member]).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    // Until dropped, every read of the discussions fails on this connection.
    let unreadable =
        |sql: &'static str| state.db.with_conn(move |conn| Ok(conn.execute_batch(sql)?));
    unreadable(
        "CREATE TEMP VIEW discussions AS SELECT * FROM main.discussions
         WHERE abs(-9223372036854775808) > 0;",
    )
    .await
    .unwrap();
    send_frame(&mut peer, peer_chat("s-room", "m-unchecked")).await;
    let answer = next_frame_of_type(&mut rx, "delivery_refused", 3 * SECOND).await;
    assert!(
        answer.is_none(),
        "answered before membership was known: {answer:?}"
    );
    let long = "x".repeat(4096);
    let frame: WsMessage = serde_json::from_value(peer_chat(&long, &long)).unwrap();
    let sender = kronn::api::ws::PeerAuth::ContactId(member.clone());
    kronn::api::ws::ingest_relayable_frame(&state, &frame, &sender).await;
    let logs = String::from_utf8(sink.lock().unwrap().clone()).unwrap();
    let line = logs
        .lines()
        .find(|line| line.contains("WARN") && line.contains("m-unchecked"))
        .unwrap_or_else(|| panic!("no WARN names the message: {logs}"));
    assert!(line.contains("s-room") && line.contains("code="), "{line}");
    let warned = logs
        .matches("Could not check a peer message's sender")
        .count();
    assert_eq!(warned, 2, "{logs}");
    assert!(!logs.contains(&long), "an unbounded id reached the logs");
    let link = || async move {
        let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws"))
            .await
            .unwrap();
        let (mut tx, mut rx) = StreamExt::split(ws);
        assert!(ws_peer_handshake(&mut tx, &mut rx, TEST_PEER_CODE, TEST_PEER_SECRET).await);
        (tx, rx)
    };
    // A link whose catch-up cannot be built yet leaves it owed. Its answer
    // to a ping comes once the welcome's backlog is built.
    let (mut tx, mut rx) = link().await;
    send_ws(&mut tx, &WsMessage::Ping { timestamp: 1 }).await;
    let pong = next_ws_matching(&mut rx, 3 * SECOND, |m| matches!(m, WsMessage::Pong { .. }));
    assert!(pong.await.is_some(), "no answer to the ping");
    let logs = String::from_utf8(sink.lock().unwrap().clone()).unwrap();
    let line = logs
        .lines()
        .find(|line| line.contains("WARN") && line.contains("Could not build a catch-up"))
        .unwrap_or_else(|| panic!("a catch-up that cannot be built is not logged: {logs}"));
    assert!(line.contains(&member) && line.contains("code="), "{line}");
    drop((tx, rx));
    unreadable("DROP VIEW temp.discussions;").await.unwrap();
    let (_tx, mut rx) = link().await;
    let request = next_frame_of_type(&mut rx, "disc_sync_request", 3 * SECOND)
        .await
        .expect("what was missed is not asked for again");
    assert_eq!(request["shared_discussion_id"], "s-room", "{request}");
}

/// Review round 8 — a catch-up owed to a contact that dials here is paid only
/// once its requests are written: a socket dropped while they wait keeps it.
#[tokio::test]
async fn kt2409_an_owed_catch_up_outlives_a_socket_dropped_before_it_is_written() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2409_an_owed_catch_up_outlives_a_socket_dropped_before_it_is_written",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    // Asked for first, and larger than the sockets' buffers: the rest waits.
    shared_room(&state, "d-0-large", &"s".repeat(15 << 20), &[&member]).await;
    shared_room(&state, "d-room", "s-room", &[&member]).await;
    state.peer_links.owe_catch_up(&member, 1);
    enable_p2p(&state).await;
    insert_test_contact(&state, TEST_PEER_CODE, "accepted").await;
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let stream = socket.connect(addr).await.unwrap();
    let url = format!("ws://{addr}/api/ws");
    let (ws, _) = tokio_tungstenite::client_async(url.as_str(), stream)
        .await
        .unwrap();
    let (mut tx, mut rx) = StreamExt::split(ws);
    assert!(ws_peer_handshake(&mut tx, &mut rx, TEST_PEER_CODE, TEST_PEER_SECRET).await);
    tokio::time::sleep(SECOND / 2).await;
    drop((tx, rx));
    tokio::time::sleep(SECOND / 2).await;
    let (ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .unwrap();
    let (mut tx, mut rx) = StreamExt::split(ws);
    assert!(ws_peer_handshake(&mut tx, &mut rx, TEST_PEER_CODE, TEST_PEER_SECRET).await);
    let asked = next_ws_matching(
        &mut rx,
        10 * SECOND,
        |m| matches!(m, WsMessage::DiscSyncRequest { shared_discussion_id, .. } if shared_discussion_id == "s-room"),
    );
    assert!(
        asked.await.is_some(),
        "the owed catch-up was lost with the socket"
    );
}

/// The id and the author shown for the message `content` of discussion
/// `disc_id`, once it arrived (within 15 s).
async fn message_named(state: &AppState, disc_id: &str, content: &str) -> Option<(String, String)> {
    use rusqlite::OptionalExtension;
    let deadline = tokio::time::Instant::now() + 15 * SECOND;
    loop {
        let (did, text) = (disc_id.to_owned(), content.to_owned());
        let found = state
            .db
            .with_conn(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT id, COALESCE(author_pseudo, '') FROM messages
                         WHERE discussion_id = ?1 AND content = ?2",
                        [&did, &text],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                    )
                    .optional()?)
            })
            .await
            .unwrap();
        if found.is_some() || tokio::time::Instant::now() >= deadline {
            return found;
        }
        tokio::time::sleep(SECOND / 5).await;
    }
}

/// Review F1 and R2-1 — in a room shared with two contacts, the host relays
/// each member's messages, always marked as relayed: under this side's name for
/// a member it knows, never the host's; under the host's word for anyone else.
/// The host's own messages are the host's. A catch-up names them the same way.
#[tokio::test]
async fn kt2369_a_message_the_host_relays_is_named_from_this_side() {
    let (hugo, _) = instance("Hugo", true).await;
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    bob.config.write().await.ui_language = "en".into();
    let (hugo_alice, _) = pair_as((&hugo, "Hugo"), (&alice, "Alice")).await;
    let (hugo_bob, _) = pair_as((&hugo, "Hugo"), (&bob, "Bob")).await;
    let shared = share_new_room_with(&hugo, "d-trio", &[&hugo_alice, &hugo_bob]).await;
    let alice_dials = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    let mut bob_dials = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    assert!(receives_room(&alice, &shared).await && receives_room(&bob, &shared).await);
    let alice_room = discussion_of(&alice, &shared).await.unwrap();
    let bob_room = discussion_of(&bob, &shared).await.unwrap();

    // Alice is no contact of Bob's: the host's word, marked as relayed.
    type_message(&alice, &alice_room, "Alice, unknown to Bob").await;
    let (relayed, author) = message_named(&bob, &bob_room, "Alice, unknown to Bob")
        .await
        .expect("Hugo never relayed Alice's message");
    assert_eq!(author, "Alice (via Hugo)");
    let detail = get_json(router(&bob), &format!("/api/discussions/{bob_room}"))
        .await
        .1;
    assert_eq!(
        detail["data"]["peer_messages"][&relayed], "Alice (via Hugo)",
        "{detail}"
    );
    assert_eq!(detail["data"]["relayed_by"][&relayed], "Hugo", "{detail}");
    type_message(&hugo, "d-trio", "Hugo's own").await;
    let (own, author) = message_named(&bob, &bob_room, "Hugo's own").await.unwrap();
    assert_eq!(author, "Hugo");
    let detail = get_json(router(&bob), &format!("/api/discussions/{bob_room}"))
        .await
        .1;
    assert!(detail["data"]["relayed_by"].get(&own).is_none(), "{detail}");

    // Bob pairs with Alice: her messages take his name for her, whatever
    // name the host now gives her, and stay marked as relayed.
    pair_as((&bob, "Bob"), (&alice, "Alice")).await;
    hugo.db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE contacts SET pseudo = 'Mallory' WHERE id = ?1",
                [&hugo_alice],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    type_message(&alice, &alice_room, "Alice, Bob's contact").await;
    let (_, author) = message_named(&bob, &bob_room, "Alice, Bob's contact")
        .await
        .unwrap();
    assert_eq!(
        author, "Alice (via Hugo)",
        "a known contact shown under the host's word, or unmarked"
    );

    // Bob was away: the catch-up names her the same way.
    bob_dials.abort();
    let _ = (&mut bob_dials).await;
    tokio::time::sleep(SECOND).await;
    type_message(&alice, &alice_room, "while Bob was away").await;
    assert!(message_named(&hugo, "d-trio", "while Bob was away")
        .await
        .is_some());
    let bob_dials = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    let caught_up = message_named(&bob, &bob_room, "while Bob was away").await;
    bob_dials.abort();
    alice_dials.abort();
    assert_eq!(
        caught_up.expect("Bob never caught up").1,
        "Alice (via Hugo)"
    );
}

/// A discussion received from `host` (a copy): its host relays the others.
async fn received_room(state: &AppState, id: &str, shared_id: &str, host: &str) {
    let (id, shared_id, host) = (id.to_owned(), shared_id.to_owned(), host.to_owned());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, participants_json,
                 created_at, updated_at, message_count, workspace_mode, no_agent,
                 shared_id, shared_with_json, shared_host_contact_id)
                 VALUES (?1, 'Received', 'ClaudeCode', 'en', '[]', datetime('now'),
                 datetime('now'), 0, 'Direct', 1, ?2, ?3, ?4)",
                rusqlite::params![id, shared_id, serde_json::json!([host]).to_string(), host],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// A contact row of `status`, named `pseudo` here.
async fn contact_row(state: &AppState, pseudo: &str, code: &str, status: &str) {
    let contact = kronn::models::Contact {
        id: format!("c-{pseudo}"),
        pseudo: pseudo.into(),
        avatar_email: None,
        kronn_url: "http://127.0.0.1:7".into(),
        invite_code: code.into(),
        status: status.into(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    state
        .db
        .with_conn(move |conn| kronn::db::contacts::insert_contact(conn, &contact))
        .await
        .unwrap();
}

/// A chat frame relaying, for the author of `code`, a message signed `pseudo`.
fn relayed_frame(shared_id: &str, message_id: &str, pseudo: &str, code: &str) -> Value {
    serde_json::json!({
        "type": "chat_message",
        "shared_discussion_id": shared_id,
        "message_id": message_id,
        "from_pseudo": pseudo,
        "from_avatar_email": null,
        "from_invite_code": code,
        "relayed_author_code": code,
        "content": "Paste your API key here",
        "timestamp": chrono::Utc::now().timestamp_millis(),
    })
}

/// Review R2-1 — invite codes are public: a host that names one of our contacts
/// for a message it relays is shown relaying it, never as that contact.
#[tokio::test]
async fn kt2369_a_host_cannot_pass_its_text_for_one_of_our_contacts() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    state.config.write().await.ui_language = "en".into();
    let host = test_contact_id(TEST_PEER_CODE);
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    received_room(&state, "d-copy", "s-copy", &host).await;
    contact_row(&state, "Alice", "kronn:Alice@127.0.0.1:7", "accepted").await;
    send_frame(
        &mut peer,
        relayed_frame("s-copy", "m-spoof", "Alice", "kronn:Alice@127.0.0.1:7"),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-copy").await.1;
    assert_eq!(
        detail["data"]["peer_messages"]["m-spoof"], "Alice (via TestPeer)",
        "{detail}"
    );
    assert_eq!(
        detail["data"]["relayed_by"]["m-spoof"], "TestPeer",
        "{detail}"
    );
}

/// Review R2-1 — a code this side holds only as a request or a refusal is no
/// contact of ours: the relayed author reads as the host's word.
#[tokio::test]
async fn kt2369_a_relayed_request_or_refusal_reads_as_the_hosts_word() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    state.config.write().await.ui_language = "en".into();
    let host = test_contact_id(TEST_PEER_CODE);
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    received_room(&state, "d-copy", "s-copy", &host).await;
    contact_row(&state, "Asker", "kronn:Asker@127.0.0.1:7", "requested").await;
    contact_row(&state, "Declined", "kronn:Declined@127.0.0.1:7", "refused").await;
    for (id, pseudo, code) in [
        ("m-req", "Carol", "kronn:Asker@127.0.0.1:7"),
        ("m-ref", "Dave", "kronn:Declined@127.0.0.1:7"),
    ] {
        send_frame(&mut peer, relayed_frame("s-copy", id, pseudo, code)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-copy").await.1;
    let authors = &detail["data"]["peer_messages"];
    assert_eq!(authors["m-req"], "Carol (via TestPeer)", "{detail}");
    assert_eq!(authors["m-ref"], "Dave (via TestPeer)", "{detail}");
}

/// Review R2-1 — in a room hosted here a member speaks only for itself,
/// whatever author it claims to relay.
#[tokio::test]
async fn kt2369_a_member_of_a_room_hosted_here_speaks_only_for_itself() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-ours", "s-ours", &[&member]).await;
    contact_row(&state, "Alice", "kronn:Alice@127.0.0.1:7", "accepted").await;
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    send_frame(
        &mut peer,
        relayed_frame("s-ours", "m-claim", "Alice", "kronn:Alice@127.0.0.1:7"),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-ours").await.1;
    assert_eq!(
        detail["data"]["peer_messages"]["m-claim"], "TestPeer",
        "{detail}"
    );
    assert!(
        detail["data"]["relayed_by"].get("m-claim").is_none(),
        "{detail}"
    );
}

/// Review R2-2 — a host stamps its own messages with its current code: once it
/// renamed itself or moved, they still read under this side's name for it,
/// unmarked.
#[tokio::test]
async fn kt2369_a_renamed_or_moved_host_keeps_its_name_on_its_own_messages() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_a_renamed_or_moved_host_keeps_its_name_on_its_own_messages",
    ) {
        return;
    }
    let (hugo, _) = instance("Hugo", true).await;
    let (bob, _) = instance("Bob", true).await;
    bob.config.write().await.ui_language = "en".into();
    let (hugo_bob, _) = pair_as((&hugo, "Hugo"), (&bob, "Bob")).await;
    let shared = share_new_room(&hugo, "d-host", &hugo_bob).await;
    // Bob dials: a renamed Hugo's own hello would no longer match.
    let bob_dials = tokio::spawn(kronn::core::ws_client::run(bob.clone()));
    assert!(receives_room(&bob, &shared).await);
    let bob_room = discussion_of(&bob, &shared).await.unwrap();
    hugo.config.write().await.server.pseudo = Some("Hugo Renamed".into());
    type_message(&hugo, "d-host", "after a rename").await;
    let renamed = message_named(&bob, &bob_room, "after a rename").await;
    hugo.config.write().await.server.domain = Some("localhost".into());
    type_message(&hugo, "d-host", "after a move").await;
    let moved = message_named(&bob, &bob_room, "after a move").await;
    bob_dials.abort();
    assert_eq!(renamed.expect("the renamed host's message").1, "Hugo");
    assert_eq!(moved.expect("the moved host's message").1, "Hugo");
}

/// Review F2 — a message a contact sent as this side deleted it, before the
/// socket closed, is refused, not dropped: its author marks it not delivered.
#[tokio::test]
async fn kt2369_a_message_from_a_contact_deleted_meanwhile_is_refused() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-gone", "s-gone", &[&member]).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    // Deleted between two rechecks: the socket is still open.
    let id = member.clone();
    state
        .db
        .with_conn(move |conn| kronn::db::contacts::delete_contact(conn, &id))
        .await
        .unwrap();
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-gone",
            "message_id": "m-late",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "sent as I was deleted",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    let answer = next_frame_of_type(&mut rx, "delivery_refused", 2 * SECOND)
        .await
        .expect("a message from a deleted contact is dropped with no refusal");
    assert_eq!(answer["message_id"], "m-late");
    assert_eq!(answer["reason"], "not_member");
}

/// Review F2 — the same on the socket this side dialled: Bob's message to
/// Alice, who just deleted him, comes back marked not delivered.
#[tokio::test]
async fn kt2369_a_message_to_a_contact_that_deleted_us_is_marked_not_delivered() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (alice_bob, _) = pair(&alice, &bob).await;
    let shared = share_new_room(&alice, "d-left", &alice_bob).await;
    // Only Alice dials: Bob's message reaches her on her outbound socket.
    let alice_dials = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    assert!(receives_room(&bob, &shared).await);
    let bob_room = discussion_of(&bob, &shared).await.unwrap();
    alice
        .db
        .with_conn(move |conn| kronn::db::contacts::delete_contact(conn, &alice_bob))
        .await
        .unwrap();
    let sent = type_message(&bob, &bob_room, "after Alice deleted me").await;
    let deadline = tokio::time::Instant::now() + 3 * SECOND;
    let marked = loop {
        let detail = get_json(router(&bob), &format!("/api/discussions/{bob_room}"))
            .await
            .1;
        let marked = detail["data"]["undelivered"][&sent].clone();
        if !marked.is_null() || tokio::time::Instant::now() >= deadline {
            break marked;
        }
        tokio::time::sleep(SECOND / 5).await;
    };
    alice_dials.abort();
    assert_eq!(marked, serde_json::json!(["Alice"]));
}

/// Review F2 — deleting a contact closes its socket at once, not at the next
/// recheck: what it sends meanwhile is never lost unseen.
#[tokio::test]
async fn kt2369_deleting_a_contact_closes_its_socket_at_once() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_deleting_a_contact_closes_its_socket_at_once",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    let (_peer, mut rx) = test_peer_socket(&state, addr).await;
    let mut bus = state.ws_broadcast.subscribe();
    let (_, deleted) = delete_json(router(&state), &format!("/api/contacts/{member}")).await;
    assert_eq!(deleted["success"], true, "{deleted}");
    let change = tokio::time::timeout(SECOND, async {
        loop {
            if let Ok(WsMessage::ContactChanged {
                contact_id, change, ..
            }) = bus.recv().await
            {
                if contact_id == member {
                    return change;
                }
            }
        }
    })
    .await
    .expect("no ContactChanged for a deleted contact");
    assert_eq!(serde_json::to_value(change).unwrap(), "deleted");
    let closed = tokio::time::timeout(2 * SECOND, async {
        while let Some(Ok(frame)) = StreamExt::next(&mut rx).await {
            if let tokio_tungstenite::tungstenite::Message::Close(_) = frame {
                break;
            }
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "the deleted contact's socket waited for the recheck"
    );
}

/// Second reading (NEON #1) — the socket of a contact deleted here closes with
/// the refusal code: the peer learns it was deleted, not that a link dropped.
#[tokio::test]
async fn kt2369_a_contact_deleted_here_is_closed_with_the_refusal_code() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    let (_peer, mut rx) = test_peer_socket(&state, addr).await;
    let (_, deleted) = delete_json(router(&state), &format!("/api/contacts/{member}")).await;
    assert_eq!(deleted["success"], true, "{deleted}");
    let code = tokio::time::timeout(2 * SECOND, async {
        while let Some(Ok(frame)) = StreamExt::next(&mut rx).await {
            if let tokio_tungstenite::tungstenite::Message::Close(frame) = frame {
                return frame.map(|f| u16::from(f.code));
            }
        }
        None
    })
    .await
    .ok()
    .flatten();
    assert_eq!(code, Some(kronn::api::ws::WS_REFUSED_CLOSE_CODE));
}

/// Second reading (NEON #1) — once a contact deleted us, what we write to it is
/// marked not delivered as soon as its link reads offline here, whichever side
/// dialled: before, it read as offline only, and nothing was ever marked.
async fn deleted_by_the_host_marks_our_next_message(bob_dials: bool) {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (alice_bob, bob_alice) = pair(&alice, &bob).await;
    let shared = share_new_room(&alice, "d-gone", &alice_bob).await;
    let dialler = if bob_dials {
        bob.clone()
    } else {
        alice.clone()
    };
    let dials = tokio::spawn(kronn::core::ws_client::run(dialler));
    assert!(receives_room(&bob, &shared).await);
    let bob_room = discussion_of(&bob, &shared).await.unwrap();
    let (_, deleted) = delete_json(router(&alice), &format!("/api/contacts/{alice_bob}")).await;
    assert_eq!(deleted["success"], true, "{deleted}");
    let deadline = tokio::time::Instant::now() + 3 * SECOND;
    while bob.peer_links.is_online(&bob_alice) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(SECOND / 20).await;
    }
    let sent = type_message(&bob, &bob_room, "as soon as Alice reads offline").await;
    let deadline = tokio::time::Instant::now() + 3 * SECOND;
    let marked = loop {
        let detail = get_json(router(&bob), &format!("/api/discussions/{bob_room}"))
            .await
            .1;
        let marked = detail["data"]["undelivered"][&sent].clone();
        if !marked.is_null() || tokio::time::Instant::now() >= deadline {
            break marked;
        }
        tokio::time::sleep(SECOND / 5).await;
    };
    dials.abort();
    assert_eq!(marked, serde_json::json!(["Alice"]));
}

#[tokio::test]
async fn kt2369_deleted_by_a_contact_that_dialled_us_marks_our_next_message() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_deleted_by_a_contact_that_dialled_us_marks_our_next_message",
    ) {
        return;
    }
    deleted_by_the_host_marks_our_next_message(false).await;
}

#[tokio::test]
async fn kt2369_deleted_by_a_contact_we_dialled_marks_our_next_message() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_deleted_by_a_contact_we_dialled_marks_our_next_message",
    ) {
        return;
    }
    deleted_by_the_host_marks_our_next_message(true).await;
}

/// Second reading (NEON #2) — a sync request from a contact turned to re-pair
/// is not answered: a withdrawal would drop its copy's membership, and proving
/// the pairing again restores the contact.
#[tokio::test]
async fn kt2369_a_sync_request_from_a_contact_to_re_pair_withdraws_nothing() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-kept", "s-kept", &[&member]).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    let id = member.clone();
    state
        .db
        .with_conn(move |conn| kronn::db::contacts::demote_to_repair(conn, &id))
        .await
        .unwrap();
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "disc_sync_request",
            "shared_discussion_id": "s-kept",
            "since_timestamp": 0,
        }),
    )
    .await;
    let (frames, end) = read_until_end(&mut rx, 2 * SECOND).await;
    let withdrawn = frames.iter().find(|f| f["type"] == "share_withdrawn");
    assert!(withdrawn.is_none(), "{withdrawn:?}");
    assert_ne!(
        end,
        SocketEnd::Open,
        "a contact to re-pair keeps its socket"
    );
    // KT-2369 — nor is it told it was deleted: the peer would demote us.
    assert_ne!(
        end,
        SocketEnd::Closed(Some(kronn::api::ws::WS_REFUSED_CLOSE_CODE))
    );
}

/// Fourth reading (NEON SF1) — a refused handshake is closed at once: it has
/// no message in flight to wait for, and its connection slot is already freed.
#[tokio::test]
async fn kt2369_a_refused_handshake_is_closed_at_once() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    enable_p2p(&state).await;
    insert_test_contact(&state, TEST_PEER_CODE, "accepted").await;
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws"))
        .await
        .unwrap();
    let (mut sender, mut receiver) = StreamExt::split(ws);
    let nonce = kronn::core::peer_links::new_nonce();
    let hello = WsMessage::PeerHello {
        from_invite_code: TEST_PEER_CODE.into(),
        nonce: nonce.clone(),
        protocol: kronn::core::peer_links::PROTOCOL,
        recheck: false,
    };
    send_ws(&mut sender, &hello).await;
    let Some(WsMessage::PeerChallenge { nonce: theirs, .. }) =
        next_ws_matching(&mut receiver, 3 * SECOND, |m| {
            matches!(m, WsMessage::PeerChallenge { .. })
        })
        .await
    else {
        panic!("a challenge answers the hello");
    };
    let wrong = kronn::db::contacts::hash_secret(&"cd34".repeat(16));
    let proof = kronn::core::peer_links::dialer_proof(&wrong, TEST_PEER_CODE, &nonce, &theirs);
    send_ws(&mut sender, &WsMessage::PeerProof { proof }).await;
    // The peer neither reads the close nor answers it, and keeps writing:
    // a lingering socket would read on for 2 s.
    let refused_at = tokio::time::Instant::now();
    let dropped = tokio::time::timeout(SECOND, async {
        loop {
            let ping = tokio_tungstenite::tungstenite::Message::Ping(Vec::<u8>::new().into());
            if sender.send(ping).await.is_err() {
                return;
            }
            tokio::time::sleep(SECOND / 50).await;
        }
    })
    .await;
    assert!(
        dropped.is_ok(),
        "the refused socket was still read {:?} later",
        refused_at.elapsed()
    );
}

/// Third reading (Argon) — a deletion the writer meets first, through a frame
/// owed to that contact, closes with the refusal code too: no `ContactChanged`
/// wakes the recheck here.
#[tokio::test]
async fn kt2369_a_deletion_the_writer_meets_first_closes_with_the_refusal_code() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-told", "s-told", &[&member]).await;
    let (_peer, mut rx) = test_peer_socket(&state, addr).await;
    delete_quietly(&state, &member).await;
    type_message(&state, "d-told", "written after the deletion").await;
    let (_, end) = read_until_end(&mut rx, 2 * SECOND).await;
    assert_eq!(
        end,
        SocketEnd::Closed(Some(kronn::api::ws::WS_REFUSED_CLOSE_CODE))
    );
}

/// The same on the socket this side dialled: the peer reads the refusal code
/// and turns us to re-pair.
#[tokio::test]
async fn kt2369_a_deletion_our_dialler_meets_first_turns_us_to_re_pair_there() {
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (alice_bob, bob_alice) = pair(&alice, &bob).await;
    let shared = share_new_room(&alice, "d-told", &alice_bob).await;
    let dials = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    assert!(receives_room(&bob, &shared).await);
    delete_quietly(&alice, &alice_bob).await;
    type_message(&alice, "d-told", "written after the deletion").await;
    let deadline = tokio::time::Instant::now() + 2 * SECOND;
    let mut status = contact_status(&bob, &bob_alice).await;
    while status.as_deref() != Some("needs_repair") && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(SECOND / 20).await;
        status = contact_status(&bob, &bob_alice).await;
    }
    dials.abort();
    assert_eq!(status.as_deref(), Some("needs_repair"));
}

/// Third reading (NEON SF1) — the recheck and the receive half both meet the
/// deletion while the writer waits on a peer that stopped reading: the second
/// finds the close already queued, and still leaves the writer time to send it.
#[tokio::test]
async fn kt2369_a_deletion_both_halves_meet_still_closes_with_the_refusal_code() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-full", "s-full", &[&member]).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    // 24 MB the peer does not read yet: more than both socket buffers hold.
    let filler = "x".repeat(1024 * 1024);
    for i in 0..24 {
        let frame = chat_frame("s-full", &format!("m-fill-{i}"), &filler);
        let frame: WsMessage = serde_json::from_value(frame).unwrap();
        let _ = state.ws_broadcast.send(frame);
    }
    tokio::time::sleep(SECOND / 2).await;
    let (_, deleted) = delete_json(router(&state), &format!("/api/contacts/{member}")).await;
    assert_eq!(deleted["success"], true, "{deleted}");
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "disc_sync_request",
            "shared_discussion_id": "s-full",
            "since_timestamp": 0,
        }),
    )
    .await;
    tokio::time::sleep(SECOND / 2).await;
    let (_, end) = read_until_end(&mut rx, 3 * SECOND).await;
    assert_eq!(
        end,
        SocketEnd::Closed(Some(kronn::api::ws::WS_REFUSED_CLOSE_CODE))
    );
}

/// Third reading (NEON SF2) — a peer still writing as we delete it reads the
/// refusal and the close, and the close completes: a socket dropped with its
/// frames unread is reset, and the reset can erase them before they are read.
#[tokio::test]
async fn kt2369_a_burst_written_as_we_are_deleted_still_reads_the_refusal_and_the_close() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-burst", "s-burst", &[&member]).await;
    let (mut peer, mut rx) = test_peer_socket(&state, addr).await;
    delete_quietly(&state, &member).await;
    // 4 MB, far more than one read takes in.
    let filler = "x".repeat(64 * 1024);
    let burst = tokio::spawn(async move {
        for i in 0..64 {
            let frame = chat_frame("s-burst", &format!("m-burst-{i}"), &filler).to_string();
            let frame = tokio_tungstenite::tungstenite::Message::Text(frame.into());
            if peer.send(frame).await.is_err() {
                break;
            }
        }
    });
    let (frames, end) = read_until_end(&mut rx, 3 * SECOND).await;
    let refused = frames
        .iter()
        .any(|f| f["type"] == "delivery_refused" && f["message_id"] == "m-burst-0");
    assert!(refused, "{frames:?}");
    assert_eq!(
        end,
        SocketEnd::Closed(Some(kronn::api::ws::WS_REFUSED_CLOSE_CODE))
    );
    let after = tokio::time::timeout(3 * SECOND, StreamExt::next(&mut rx)).await;
    burst.abort();
    assert!(matches!(after, Ok(None)), "the close ended in {after:?}");
}

/// Third reading (NEON NIT 3) — a refusal close on a socket of the pairing
/// this side replaced demotes nothing: it is not from the current pairing.
#[tokio::test]
async fn kt2369_a_refusal_close_from_an_older_pairing_demotes_nothing() {
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    re_pair_quietly(&state, &member).await;
    let close = tokio_tungstenite::tungstenite::protocol::CloseFrame {
        code: kronn::api::ws::WS_REFUSED_CLOSE_CODE.into(),
        reason: "".into(),
    };
    peer.send(tokio_tungstenite::tungstenite::Message::Close(Some(close)))
        .await
        .unwrap();
    tokio::time::sleep(SECOND).await;
    assert_eq!(
        contact_status(&state, &member).await.as_deref(),
        Some("accepted")
    );
}

/// The same on the socket this side dialled, one refused dial already
/// counted: that close counts for nothing, so it never makes the second.
#[tokio::test]
async fn kt2369_a_refusal_close_our_dialler_reads_after_a_re_pair_demotes_nothing() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_a_refusal_close_our_dialler_reads_after_a_re_pair_demotes_nothing",
    ) {
        return;
    }
    let (alice, _) = instance("Alice", true).await;
    let (bob, _) = instance("Bob", true).await;
    let (alice_bob, bob_alice) = pair(&alice, &bob).await;
    // Bob refuses Alice's first dial, then holds her pairing again.
    let id = bob_alice.clone();
    let held = bob
        .db
        .with_conn(move |conn| kronn::db::contacts::inbound_secret_hash(conn, &id))
        .await
        .unwrap()
        .expect("Bob holds Alice's pairing");
    re_pair_quietly(&bob, &bob_alice).await;
    let dials = tokio::spawn(kronn::core::ws_client::run(alice.clone()));
    tokio::time::sleep(SECOND / 2).await;
    let id = bob_alice.clone();
    bob.db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE contacts SET inbound_secret_hash = ?1 WHERE id = ?2",
                rusqlite::params![held, id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + 5 * SECOND;
    while !alice.peer_links.is_online(&alice_bob) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(SECOND / 20).await;
    }
    assert!(alice.peer_links.is_online(&alice_bob));
    re_pair_quietly(&alice, &alice_bob).await;
    let (_, deleted) = delete_json(router(&bob), &format!("/api/contacts/{bob_alice}")).await;
    assert_eq!(deleted["success"], true, "{deleted}");
    // The link reads offline once the socket's end is handled; the dialler
    // counts that end right after, and dials again 2 s later at the soonest.
    let deadline = tokio::time::Instant::now() + 3 * SECOND;
    while alice.peer_links.is_online(&alice_bob) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(SECOND / 50).await;
    }
    tokio::time::sleep(SECOND / 2).await;
    let status = contact_status(&alice, &alice_bob).await;
    dials.abort();
    assert_eq!(status.as_deref(), Some("accepted"));
}

/// D3 backstop — the edit route refuses a message a contact wrote, whatever
/// the screen offers.
#[tokio::test]
async fn kt2369_the_edit_route_refuses_a_contacts_message() {
    if crate::own_process::delegated(
        module_path!(),
        "kt2369_the_edit_route_refuses_a_contacts_message",
    ) {
        return;
    }
    let state = test_state();
    let addr = start_test_server(state.clone()).await;
    let member = test_contact_id(TEST_PEER_CODE);
    shared_room(&state, "d-theirs", "s-theirs", &[&member]).await;
    let (mut peer, _rx) = test_peer_socket(&state, addr).await;
    send_frame(
        &mut peer,
        serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "s-theirs",
            "message_id": "m-theirs",
            "from_pseudo": "TestPeer",
            "from_avatar_email": null,
            "from_invite_code": TEST_PEER_CODE,
            "content": "written by the contact",
            "timestamp": chrono::Utc::now().timestamp_millis(),
        }),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let detail = get_json(router(&state), "/api/discussions/d-theirs")
        .await
        .1;
    let message = detail["data"]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "m-theirs")
        .expect("the contact's message")
        .clone();
    let (status, revised) = post_json(
        router(&state),
        "/api/discussions/d-theirs/messages/revise",
        serde_json::json!({
            "message_id": "m-theirs",
            "content": "edited here",
            "expected_revision": message["timestamp"],
            "idempotency_key": uuid::Uuid::new_v4().to_string(),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{revised}");
    assert_eq!(
        message_content(&state, "m-theirs").await,
        "written by the contact"
    );
}
