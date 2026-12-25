//! WS Client Manager — maintains outbound WebSocket connections to contacts.
//!
//! Spawned as a background task at startup. For each contact in the DB,
//! it opens a persistent WS connection to their `/api/ws` endpoint and
//! relays messages through the broadcast channel. Reconnects with
//! exponential backoff on disconnection.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite;

use crate::models::WsMessage;
use crate::AppState;

/// Background task that manages outbound WS connections to all contacts.
pub async fn run(state: AppState) {
    // contact_id → active connection task
    let mut connections: HashMap<String, JoinHandle<()>> = HashMap::new();

    loop {
        // P2P off: no contact is dialled, and live connections end (aborting
        // a connection task drops both of its socket halves).
        if !state.p2p.enabled() {
            for (_, handle) in connections.drain() {
                handle.abort();
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
            continue;
        }
        // Load current contacts
        let contacts = state
            .db
            .with_conn(|conn| {
                let mut dialled = Vec::new();
                for contact in crate::db::contacts::list_contacts(conn)? {
                    if crate::db::contacts::dialled(conn, &contact)? {
                        dialled.push(contact);
                    }
                }
                Ok(dialled)
            })
            .await
            .unwrap_or_default();

        let active_ids: std::collections::HashSet<String> =
            contacts.iter().map(|c| c.id.clone()).collect();

        // Remove tasks for contacts that no longer exist
        connections.retain(|id, handle| {
            if !active_ids.contains(id) {
                handle.abort();
                false
            } else {
                true
            }
        });

        // Spawn connection task for each contact without an active (running) task
        for contact in &contacts {
            let should_spawn = match connections.get(&contact.id) {
                Some(handle) => handle.is_finished(),
                None => true,
            };

            if should_spawn {
                let s = state.clone();
                let c = contact.clone();
                let handle = tokio::spawn(async move {
                    connect_to_peer(s, c).await;
                });
                connections.insert(contact.id.clone(), handle);
            }
        }

        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

/// The contact as stored now, if this instance may still dial it.
async fn dialable_contact(state: &AppState, id: &str) -> Option<crate::models::Contact> {
    if !state.p2p.enabled() {
        return None;
    }
    let id = id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            Ok(match crate::db::contacts::get_contact(conn, &id)? {
                Some(contact) if crate::db::contacts::dialled(conn, &contact)? => Some(contact),
                _ => None,
            })
        })
        .await
        .ok()
        .flatten()
}

/// `ws(s)://host:port/api/ws` for a stored contact URL, or None when the URL
/// is not a bare host and port.
pub(crate) fn peer_ws_url(kronn_url: &str) -> Option<String> {
    let base = crate::db::contacts::contact_base_url(kronn_url)?;
    Some(format!(
        "{}/api/ws",
        base.replacen("http://", "ws://", 1)
            .replacen("https://", "wss://", 1)
    ))
}

/// KT-2369 — consecutive refusals by a peer that turn its contact to re-pair:
/// one may be a restart race, two in a row mean it no longer admits us.
const REFUSALS_BEFORE_REPAIR: u32 = 2;

/// KT-2369 — how often a contact to re-pair that holds its secrets is dialled:
/// the pairing comes back by itself if the refusal came from something else
/// at the peer's address.
const REPAIR_RECHECK: Duration = Duration::from_secs(300);

/// KT-2369 — the longest wait between two rechecks: each dial announces this
/// side's invite code, so a contact that stays refused is dialled less and less.
const REPAIR_RECHECK_MAX: Duration = Duration::from_secs(3600);

/// The wait after `rechecks` rechecks that changed nothing: 300 s, doubling,
/// at most an hour.
fn repair_recheck_after(rechecks: u32) -> Duration {
    REPAIR_RECHECK
        .saturating_mul(1u32.checked_shl(rechecks.min(16)).unwrap_or(u32::MAX))
        .min(REPAIR_RECHECK_MAX)
}

/// How often that wait checks whether a re-pair accepted the contact again.
const REPAIR_POLL: Duration = Duration::from_secs(5);

/// Whether a contact is still dialled as to re-pair (not deleted, P2P on).
async fn still_to_repair(state: &AppState, id: &str) -> bool {
    dialable_contact(state, id)
        .await
        .is_some_and(|c| c.status == crate::db::contacts::STATUS_NEEDS_REPAIR)
}

/// How a peer connection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PeerEnd {
    /// The peer closed it with the refusal code: it does not admit us.
    Refused,
    Other,
}

/// KT-2363 — use the same OS trust policy as the HTTPS pairing request.
/// Loading a system certificate store can block. A failure to load it must
/// fail the handshake, never switch to a different trust policy.
async fn peer_connector(url: &str) -> tungstenite::Result<Option<tokio_tungstenite::Connector>> {
    use rustls_platform_verifier::BuilderVerifierExt;
    if !url.starts_with("wss://") {
        return Ok(None);
    }
    let config = tokio::task::spawn_blocking(|| {
        // The desktop dependency graph can include more than one provider.
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        rustls::ClientConfig::builder_with_provider(provider.into())
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()
            .map(|builder| builder.with_no_client_auth())
    })
    .await
    .map_err(std::io::Error::other)?
    .map_err(std::io::Error::other)?;
    Ok(Some(tokio_tungstenite::Connector::Rustls(config.into())))
}

/// Connect to a single peer and maintain the connection with exponential backoff.
async fn connect_to_peer(state: AppState, contact: crate::models::Contact) {
    let mut backoff = Duration::from_secs(1);
    let max_backoff = Duration::from_secs(60);
    let mut refusals = 0u32;
    let mut rechecks = 0u32;

    loop {
        let Some(contact) = dialable_contact(&state, &contact.id).await else {
            return;
        };
        let mut to_repair = contact.status == crate::db::contacts::STATUS_NEEDS_REPAIR;
        if !to_repair {
            rechecks = 0;
        }
        let Some(ws_url) = peer_ws_url(&contact.kronn_url) else {
            tracing::warn!(
                "WS client: contact {} has an address this side does not dial (invalid, or \
                 plain kronn: on the network without KRONN_ALLOW_PLAIN_CONTACTS)",
                contact.pseudo
            );
            return;
        };

        tracing::debug!("WS client: connecting to {} ({})", contact.pseudo, ws_url);

        // Bound the handshake: a peer that accepts TCP but never completes the
        // WS upgrade (NAT/relay half-open) would otherwise pin this task inside
        // connect_async forever — and the manager loop only respawns FINISHED
        // tasks, so that contact would stay silently unreachable until restart.
        let connect = crate::api::federation::unless_p2p_off(
            &state,
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                let connector = peer_connector(&ws_url).await?;
                tokio_tungstenite::connect_async_tls_with_config(&ws_url, None, false, connector)
                    .await
            }),
        )
        .await;
        let Some(connect) = connect else {
            return;
        };
        let connect = connect.unwrap_or_else(|_| {
            Err(tokio_tungstenite::tungstenite::Error::Io(
                std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "WS handshake timed out after 30s",
                ),
            ))
        });
        match connect {
            Ok((ws_stream, _)) => {
                // The upgrade may have been held until P2P was turned off or
                // the contact refused: nothing is sent then.
                if dialable_contact(&state, &contact.id).await.is_none() {
                    return;
                }
                let session_start = Instant::now();
                tracing::info!("WS client: connected to {}", contact.pseudo);

                // KT-2369 — the contact shows online only once the peer has
                // acknowledged the pairing (see `handle_peer_connection`).
                let end = handle_peer_connection(ws_stream, &state, &contact).await;
                tracing::info!("WS client: disconnected from {}", contact.pseudo);
                if end == PeerEnd::Refused {
                    refusals += 1;
                    if refusals >= REFUSALS_BEFORE_REPAIR && !to_repair {
                        demote_to_repair(&state, &contact.id).await;
                        to_repair = true;
                    }
                } else {
                    refusals = 0;
                }

                // Only treat the connection as "good" (reset backoff to 1s) if it
                // actually stayed up. A peer that drops us during the presence
                // handshake (bad/malformed invite code, ban, auth) returns almost
                // instantly — resetting on the mere TCP upgrade would retry every
                // ~1s forever, flooding the frontend with online/offline churn.
                // Gating on session lifetime degrades any persistent rejection
                // gracefully (backoff grows to the 60s cap) instead of flapping.
                if session_start.elapsed() >= HEALTHY_SESSION {
                    backoff = Duration::from_secs(1);
                }
            }
            Err(e) => {
                tracing::debug!("WS client: failed to connect to {}: {}", contact.pseudo, e);
            }
        }

        // A session may have restored it meanwhile; a re-pair or a proof
        // accepting it during the wait ends the wait.
        if to_repair && still_to_repair(&state, &contact.id).await {
            let recheck_at = Instant::now() + repair_recheck_after(rechecks);
            rechecks = rechecks.saturating_add(1);
            while Instant::now() < recheck_at && still_to_repair(&state, &contact.id).await {
                tokio::time::sleep(REPAIR_POLL).await;
            }
            continue;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(max_backoff);
    }
}

/// Minimum time a peer connection must stay open to count as "healthy" and
/// reset the reconnect backoff. Below this, the session is treated as a failed
/// handshake and the backoff keeps growing (anti-flap guard).
const HEALTHY_SESSION: Duration = Duration::from_secs(20);

/// How often each side of a peer WS sends a keepalive Ping.
///
/// Must be shorter than the most aggressive middlebox idle-timeout on the
/// path. A cross-machine P2P socket is otherwise nearly silent (after the
/// echo-storm fix, Presence/heartbeats are no longer relayed), and WSL2's
/// virtual-switch NAT silently drops a fully-idle TCP flow in ~5 s (observed:
/// the socket dies with no Close frame, neither side errors → zombie that
/// never reconnects). Both directions ping independently, so each ~6-byte
/// frame also refreshes the NAT entry for its direction. Cost is negligible.
pub const WS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(3);

/// If no frame (Text, Ping, or Pong) arrives from the peer within this window,
/// the connection is treated as dead and torn down so the manager reconnects.
/// Turns a silently half-dead socket ("zombie") into a detected disconnect.
///
/// Deliberately MANY keepalive intervals wide. Liveness/NAT survival is the
/// keepalive's job (`WS_KEEPALIVE_INTERVAL`); this timeout only catches a truly
/// dead socket, so it can be generous. It MUST stay well above any peer's
/// keepalive cadence — a version-skewed peer still pinging at the old 20 s
/// would otherwise be dropped every cycle (reconnect loop → presence flicker
/// and repeated notifications). 45 s tolerates a 20 s-era peer with margin
/// while still surfacing a dead link reasonably fast.
pub const WS_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

/// How long the answering side has to answer each step of the handshake.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);

/// KT-2369 — the dialer's half of the handshake. It sends its code and a fresh
/// nonce, nothing else, and reads nothing but the answer: the answering side
/// must prove it holds the pairing over that nonce before this side proves
/// itself over the other's nonce. No secret crosses the wire. Ok with the hash
/// the answering side proved, once it admitted us.
async fn dial_handshake<S, R>(
    ws_sender: &mut S,
    ws_receiver: &mut R,
    state: &AppState,
    contact: &crate::models::Contact,
) -> Result<String, PeerEnd>
where
    S: futures::Sink<tungstenite::Message> + Unpin,
    R: futures::Stream<Item = Result<tungstenite::Message, tungstenite::Error>> + Unpin,
{
    // Use the SAME canonical builder as the /api/contacts/invite-code endpoint
    // so the code we send matches the code a peer stored.
    let config = state.config.read().await;
    let our_invite_code = crate::api::contacts::try_build_invite_code(&config.server).await;
    drop(config);
    // KT-1596 — a declared proxy with no public origin has no safe code to send:
    // end this connection (retried with backoff) rather than present a plain one.
    let our_code = match our_invite_code {
        Ok(code) => code,
        Err(reason) => {
            tracing::warn!("WS client: not announcing ourselves to a peer: {reason}");
            return Err(PeerEnd::Other);
        }
    };
    let id = contact.id.clone();
    let keys = state
        .db
        .with_conn(move |conn| crate::db::contacts::peer_keys_by_id(conn, &id))
        .await
        .ok()
        .flatten();
    let Some((their_key, our_secret)) =
        keys.and_then(|keys| Some((keys.inbound_hash?, keys.outbound_secret?)))
    else {
        tracing::warn!(
            "WS client: contact {} has no pairing secret, not announcing. {}",
            contact.pseudo,
            crate::db::contacts::REPAIR_HINT
        );
        return Err(PeerEnd::Other);
    };
    let our_nonce = crate::core::peer_links::new_nonce();
    let hello = WsMessage::PeerHello {
        from_invite_code: our_code.clone(),
        nonce: our_nonce.clone(),
        protocol: crate::core::peer_links::PROTOCOL,
        recheck: contact.status == crate::db::contacts::STATUS_NEEDS_REPAIR,
    };
    if !send_frame(ws_sender, &hello).await {
        return Err(PeerEnd::Other);
    }
    let WsMessage::PeerChallenge { nonce, proof } =
        next_handshake_frame(ws_receiver, &contact.pseudo).await?
    else {
        return Err(PeerEnd::Other);
    };
    let expected =
        crate::core::peer_links::listener_proof(&their_key, &our_code, &our_nonce, &nonce);
    if !crate::db::contacts::is_well_formed_secret(&nonce)
        || !crate::core::peer_links::proofs_equal(&expected, &proof)
    {
        // Whoever answers there does not hold our pairing: the contact lost it,
        // or something else listens at its address. Nothing was sent.
        tracing::warn!(
            "WS client: {} did not prove our pairing, nothing sent ({})",
            contact.pseudo,
            crate::db::contacts::REPAIR_HINT
        );
        return Err(PeerEnd::Refused);
    }
    let ours = crate::core::peer_links::dialer_proof(
        &crate::db::contacts::hash_secret(&our_secret),
        &our_code,
        &our_nonce,
        &nonce,
    );
    if !send_frame(ws_sender, &WsMessage::PeerProof { proof: ours }).await {
        return Err(PeerEnd::Other);
    }
    let WsMessage::PeerWelcome { .. } = next_handshake_frame(ws_receiver, &contact.pseudo).await?
    else {
        return Err(PeerEnd::Other);
    };
    // A contact still pending becomes accepted once the peer admitted us, and
    // one a refusal turned to re-pair is restored: the peer proved the pairing.
    let (id, gate) = (contact.id.clone(), state.p2p.clone());
    let (on, restored) = state
        .db
        .with_conn(move |conn| {
            let on = gate.read();
            let mut restored = false;
            if *on {
                crate::db::contacts::promote_pending(conn, &id)?;
                restored = crate::db::contacts::restore_repaired(conn, &id)?;
            }
            Ok((*on, restored))
        })
        .await
        .unwrap_or((false, false));
    if restored {
        tracing::info!(
            "WS client: {} proved our pairing again, restored",
            contact.pseudo
        );
        let _ = state.ws_broadcast.send(WsMessage::ContactChanged {
            contact_id: contact.id.clone(),
            pseudo: contact.pseudo.clone(),
            change: crate::models::ContactChange::Restored,
        });
    }
    if on {
        Ok(their_key)
    } else {
        Err(PeerEnd::Other)
    }
}

/// KT-2369 — the next item of `stream`, or None once `deadline` has passed,
/// even when an item is ready: a peer that keeps frames coming cannot hold a
/// handshake open past it.
pub(crate) async fn next_before<S>(
    stream: &mut S,
    deadline: tokio::time::Instant,
) -> Option<Option<S::Item>>
where
    S: futures::Stream + Unpin,
{
    let wait = deadline.saturating_duration_since(tokio::time::Instant::now());
    if wait.is_zero() {
        return None;
    }
    tokio::time::timeout(wait, stream.next()).await.ok()
}

/// The next handshake frame from the answering side. Anything else it sends
/// meanwhile is dropped unread; a close with the refusal code is a refusal.
async fn next_handshake_frame<R>(ws_receiver: &mut R, pseudo: &str) -> Result<WsMessage, PeerEnd>
where
    R: futures::Stream<Item = Result<tungstenite::Message, tungstenite::Error>> + Unpin,
{
    handshake_frame_before(
        ws_receiver,
        pseudo,
        tokio::time::Instant::now() + HANDSHAKE_DEADLINE,
    )
    .await
}

async fn handshake_frame_before<R>(
    ws_receiver: &mut R,
    pseudo: &str,
    deadline: tokio::time::Instant,
) -> Result<WsMessage, PeerEnd>
where
    R: futures::Stream<Item = Result<tungstenite::Message, tungstenite::Error>> + Unpin,
{
    loop {
        let frame = match next_before(ws_receiver, deadline).await {
            Some(Some(Ok(frame))) => frame,
            None => {
                tracing::warn!(
                    "WS client: {pseudo} did not answer the handshake: both Kronn need 0.15.4 or later"
                );
                return Err(PeerEnd::Other);
            }
            Some(_) => return Err(PeerEnd::Other),
        };
        match frame {
            tungstenite::Message::Text(text) => match serde_json::from_str::<WsMessage>(&text) {
                Ok(msg @ (WsMessage::PeerChallenge { .. } | WsMessage::PeerWelcome { .. })) => {
                    return Ok(msg)
                }
                _ => continue,
            },
            tungstenite::Message::Close(frame) => return Err(closed_by_peer(frame)),
            _ => continue,
        }
    }
}

/// How a close frame from the peer ends the connection: its reason is shown to
/// the operator instead of retrying in silence.
fn closed_by_peer(frame: Option<tungstenite::protocol::CloseFrame>) -> PeerEnd {
    let Some(frame) = frame else {
        return PeerEnd::Other;
    };
    if !frame.reason.is_empty() {
        tracing::warn!("WS client: peer closed the connection: {}", frame.reason);
    }
    if u16::from(frame.code) == crate::api::ws::WS_REFUSED_CLOSE_CODE {
        PeerEnd::Refused
    } else {
        PeerEnd::Other
    }
}

async fn send_frame<S>(ws_sender: &mut S, msg: &WsMessage) -> bool
where
    S: futures::Sink<tungstenite::Message> + Unpin,
{
    let Ok(json) = serde_json::to_string(msg) else {
        return false;
    };
    ws_sender
        .send(tungstenite::Message::Text(json.into()))
        .await
        .is_ok()
}

/// One request per shared discussion this contact belongs to. A known
/// missed frame takes precedence even if it predates the replay window.
pub(crate) async fn catch_up_requests(
    state: &AppState,
    contact_id: &str,
    owed_since: Option<i64>,
) -> Option<Vec<WsMessage>> {
    let member_id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            let mut requests = Vec::new();
            for (shared_discussion_id, since) in
                crate::db::discussions::list_shared_sync_points(conn, &member_id)?
            {
                requests.push(WsMessage::DiscSyncRequest {
                    shared_discussion_id,
                    since_timestamp: owed_since.map_or(since, |owed| since.min(owed)),
                });
            }
            Ok(requests)
        })
        .await
        .inspect_err(|error| {
            tracing::warn!(contact = %contact_id, code = ?crate::api::ws::sqlite_code(error),
                "Could not build a catch-up");
        })
        .ok()
}

/// The F4 catch-up: ask this peer to re-send what we missed in each shared
/// discussion while either side was offline (the answers dedup on message_id).
/// Only the shares this contact belongs to: a sync request names its shared id.
/// False when the peer lost its authorization or the socket failed.
async fn request_catch_up<S>(
    ws_sender: &mut S,
    state: &AppState,
    peer: &crate::api::ws::PeerAuth,
    contact_id: &str,
) -> bool
where
    S: futures::Sink<tungstenite::Message> + Unpin,
{
    let debt = state.peer_links.catch_up_debt(contact_id);
    let requests = catch_up_requests(state, contact_id, debt.as_ref().map(|d| d.since())).await;
    for request in requests.iter().flatten() {
        // A room may have been withdrawn while earlier requests drained.
        match peer.may_receive(state, request).await {
            None => return false,
            Some(false) => continue,
            Some(true) => {}
        }
        if !send_if_authorized(ws_sender, state, peer, request).await {
            return false;
        }
    }
    // KT-2409 — written: what a failed check owed this contact is paid.
    if let (Some(_), Some(debt)) = (requests, debt) {
        state.peer_links.settle_catch_up(contact_id, debt);
    }
    // KT-2401 — what was shared with this contact while it was offline.
    for invite in crate::api::federation::pending_share_invites(state, contact_id).await {
        match peer.may_receive(state, &invite).await {
            None => return false,
            Some(false) => continue,
            Some(true) => {}
        }
        if !send_if_authorized(ws_sender, state, peer, &invite).await {
            return false;
        }
        crate::api::federation::share_delivered(state, &invite, contact_id).await;
    }
    true
}

async fn send_if_authorized<S>(
    ws_sender: &mut S,
    state: &AppState,
    peer: &crate::api::ws::PeerAuth,
    msg: &WsMessage,
) -> bool
where
    S: futures::Sink<tungstenite::Message> + Unpin,
{
    if !peer.check(state).await {
        return false;
    }
    let Ok(json) = serde_json::to_string(msg) else {
        return true;
    };
    ws_sender
        .send(tungstenite::Message::Text(json.into()))
        .await
        .is_ok()
}

/// KT-2370 — the handshake this side dialled holds the pairing at the
/// contact's own address, what a give-back is anchored on. The contact is
/// online while the returned link lives; a new proof is announced even when the
/// contact's own socket came first, so the screen reads the offer without a reload.
fn dialled_link_up(
    state: &AppState,
    contact: &crate::models::Contact,
    pin: &str,
) -> crate::api::ws::LiveLink {
    let newly_proven = state.peer_links.prove_outbound(&contact.id, pin);
    crate::api::ws::LiveLink::up_announcing(
        state,
        &contact.id,
        crate::core::peer_links::Side::Outbound,
        &contact.pseudo,
        &contact.invite_code,
        newly_proven,
    )
}

/// Handle messages on an established peer WS connection. Both halves and
/// the authorization re-check are futures of the caller's task, so aborting
/// that task, or revoking the contact, ends the whole connection.
async fn handle_peer_connection(
    ws_stream: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    state: &AppState,
    contact: &crate::models::Contact,
) -> PeerEnd {
    let contact_id = contact.id.as_str();
    let (mut ws_sender, mut ws_receiver) = ws_stream.split();
    // KT-2369 — nothing is sent but the hello, and nothing is read but the
    // handshake, until the answering side has proven the pairing.
    let handshake = dial_handshake(&mut ws_sender, &mut ws_receiver, state, contact);
    let pin = match crate::api::federation::unless_p2p_off(state, handshake).await {
        Some(Ok(pin)) => pin,
        Some(Err(end)) => return end,
        None => return PeerEnd::Other,
    };
    let mut broadcast_rx = state.ws_broadcast.subscribe();
    let peer = crate::api::ws::PeerAuth::ContactId(contact_id.to_owned());
    let _live_link = dialled_link_up(state, contact, &pin);
    // Each catch-up request is authorized right before it is sent.
    let catch_up = request_catch_up(&mut ws_sender, state, &peer, contact_id);
    if crate::api::federation::unless_p2p_off(state, catch_up).await != Some(true) {
        return PeerEnd::Other;
    }
    // KT-2369 — answers to the peer (a refused message) go out on the send half.
    let (reply_tx, mut reply_rx) =
        tokio::sync::mpsc::channel::<WsMessage>(crate::api::ws::PEER_ANSWERS_QUEUED);
    // KT-2369 — a contact deleted here is told so by the send half.
    let (close_tx, mut close_rx) = tokio::sync::mpsc::channel::<()>(1);
    let refused = std::sync::atomic::AtomicBool::new(false);
    // KT-2369 — this side wrote the close: the peer's own close is awaited.
    let mut wrote_close = false;

    // Keys of chat/invite frames received FROM this peer, never echoed back
    // (they would bounce forever between the two instances).
    let echo_guard = Mutex::new(PeerEchoGuard::default());

    // Only peer-relayable frames cross the wire; relaying Presence or local UI
    // signals bounced the channel into overflow (~2 s cross-machine flap).
    let send = async {
        // A periodic ping keeps NAT/Tailscale idle-timeouts from silently
        // killing the socket, and surfaces a dead one as a failed send.
        let mut keepalive = tokio::time::interval(WS_KEEPALIVE_INTERVAL);
        keepalive.tick().await;
        let mut revoked = false;
        loop {
            tokio::select! {
                _ = keepalive.tick() => {
                    if ws_sender
                        .send(tungstenite::Message::Ping(Vec::<u8>::new().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Some(()) = close_rx.recv() => {
                    close_refused(&mut ws_sender, &mut reply_rx).await;
                    wrote_close = true;
                    break;
                }
                Some(reply) = reply_rx.recv() => {
                    let Ok(json) = serde_json::to_string(&reply) else {
                        continue;
                    };
                    if ws_sender.send(tungstenite::Message::Text(json.into())).await.is_err() {
                        break;
                    }
                }
                recv = broadcast_rx.recv() => match recv {
                    Ok(msg) => {
                        if !msg.is_peer_relayable() {
                            continue;
                        }
                        if let Some(key) = msg.relay_dedup_key() {
                            if echo_guard.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
                                continue;
                            }
                        }
                        // Only a member of that shared discussion gets it.
                        match peer.may_receive(state, &msg).await {
                            None => {
                                revoked = true;
                                break;
                            }
                            Some(false) => continue,
                            Some(true) => {}
                        }
                        if let Ok(json) = serde_json::to_string(&msg) {
                            if ws_sender
                                .send(tungstenite::Message::Text(json.into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                            // KT-2401 — a share written to the contact no longer waits.
                            crate::api::federation::share_delivered(state, &msg, contact_id).await;
                        }
                    }
                    // Fell behind the bus: skip the gap, keep the socket.
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        }
        if revoked && crate::api::ws::deleted_here(state, contact_id).await {
            close_refused(&mut ws_sender, &mut reply_rx).await;
            wrote_close = true;
        }
    };

    // Relayable frames are persisted through the inbound handler's ingest path
    // (stored once whichever socket carries them) and re-broadcast only if new.
    // Any frame resets the idle timer; silence past WS_IDLE_TIMEOUT means a
    // dead socket, and `connect_to_peer` reconnects.
    let recv = async {
        loop {
            let msg = match tokio::time::timeout(WS_IDLE_TIMEOUT, ws_receiver.next()).await {
                Err(_) | Ok(None) | Ok(Some(Err(_))) => break,
                Ok(Some(Ok(msg))) => msg,
            };
            let text = match msg {
                tungstenite::Message::Text(text) => text,
                tungstenite::Message::Close(frame) => {
                    if closed_by_peer(frame) == PeerEnd::Refused {
                        refused.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    break;
                }
                _ => continue,
            };
            let Ok(ws_msg) = serde_json::from_str::<WsMessage>(&text) else {
                continue;
            };
            if let WsMessage::DeliveryRefused {
                shared_discussion_id,
                message_id,
                reason,
            } = &ws_msg
            {
                crate::api::federation::record_refused_delivery(
                    state,
                    contact_id,
                    shared_discussion_id,
                    message_id,
                    *reason,
                )
                .await;
                continue;
            }
            // A dialled peer feeds shared discussions only.
            if !ws_msg.is_peer_relayable() {
                continue;
            }
            match crate::api::ws::ingest_relayable_frame(state, &ws_msg, &peer).await {
                crate::api::ws::Ingest::Revoked => {
                    let refusal = crate::api::ws::revoked_refusal(state, &ws_msg, &peer).await;
                    let answered = refusal.is_some_and(|r| reply_tx.try_send(r).is_ok());
                    let told = crate::api::ws::deleted_here(state, contact_id).await
                        && crate::api::ws::close_queued(close_tx.try_send(()));
                    if answered || told {
                        tokio::time::sleep(crate::api::ws::REFUSAL_GRACE).await;
                    }
                    break;
                }
                crate::api::ws::Ingest::Skip => {}
                crate::api::ws::Ingest::Refused(reason) => {
                    // Dropped only past `PEER_ANSWERS_QUEUED`, when the peer
                    // stopped reading: the receive half never waits on it.
                    if let Some(refusal) = crate::api::ws::delivery_refusal(&ws_msg, reason) {
                        let _ = reply_tx.try_send(refusal);
                    }
                }
                crate::api::ws::Ingest::Broadcast(frame) => {
                    if let Some(key) = frame.relay_dedup_key() {
                        echo_guard
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .record(key);
                    }
                    let _ = state.ws_broadcast.send(*frame);
                }
            }
        }
    };

    // KT-2370 — a re-pair (its ContactChanged) or a revocation ends this socket
    // at once; the interval catches the rest.
    let recheck = async {
        let mut every = tokio::time::interval(crate::api::ws::PEER_RECHECK_INTERVAL);
        let mut changes = state.ws_broadcast.subscribe();
        every.tick().await;
        loop {
            tokio::select! {
                _ = every.tick() => {}
                change = changes.recv() => match change {
                    Ok(WsMessage::ContactChanged { .. }) | Err(RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(RecvError::Closed) => std::future::pending::<()>().await,
                },
            }
            if !peer.check(state).await
                || !crate::api::ws::pin_holds(state, contact_id, Some(&pin)).await
            {
                if crate::api::ws::deleted_here(state, contact_id).await
                    && crate::api::ws::close_queued(close_tx.try_send(()))
                {
                    tokio::time::sleep(crate::api::ws::REFUSAL_GRACE).await;
                }
                break;
            }
        }
    };

    tokio::select! {
        _ = send => {}
        _ = recv => {}
        _ = recheck => {}
        _ = crate::api::federation::until_p2p_off(state) => {}
    }
    if wrote_close {
        crate::api::ws::linger_after_close(&mut ws_receiver).await;
    }
    // KT-2369 — the peer proved the pairing, then refused this socket: it
    // deleted us. A refusal on a pairing this side has since replaced counts
    // for nothing. To re-pair before the link reads offline, so what is sent
    // next is marked not delivered.
    let refused = refused.load(std::sync::atomic::Ordering::Relaxed)
        && crate::api::ws::pin_holds(state, contact_id, Some(&pin)).await;
    if refused {
        demote_to_repair(state, contact_id).await;
        PeerEnd::Refused
    } else {
        PeerEnd::Other
    }
}

/// KT-2369 — the peer refuses our socket again and again, or closed a socket it
/// had proven with the refusal code (it deleted us): the contact is to
/// re-pair, and the interface says so.
pub(crate) async fn demote_to_repair(state: &AppState, contact_id: &str) {
    let id = contact_id.to_owned();
    let demoted = state
        .db
        .with_conn(move |conn| {
            let Some(contact) = crate::db::contacts::get_contact(conn, &id)? else {
                return Ok(None);
            };
            Ok(crate::db::contacts::demote_to_repair(conn, &id)?.then_some(contact.pseudo))
        })
        .await
        .ok()
        .flatten();
    if let Some(pseudo) = demoted {
        tracing::warn!("WS client: {pseudo} refuses our connection, the contact is to re-pair");
        let _ = state.ws_broadcast.send(WsMessage::ContactChanged {
            contact_id: contact_id.to_owned(),
            pseudo,
            change: crate::models::ContactChange::NeedsRepair,
        });
    }
}

/// KT-2369 — the answers queued for the peer go out before the refusal close
/// that tells a contact deleted here so.
async fn close_refused<S>(ws_sender: &mut S, reply_rx: &mut tokio::sync::mpsc::Receiver<WsMessage>)
where
    S: futures::Sink<tungstenite::Message> + Unpin,
{
    while let Ok(reply) = reply_rx.try_recv() {
        let Ok(json) = serde_json::to_string(&reply) else {
            continue;
        };
        if ws_sender
            .send(tungstenite::Message::Text(json.into()))
            .await
            .is_err()
        {
            return;
        }
    }
    let frame = tungstenite::protocol::CloseFrame {
        code: crate::api::ws::WS_REFUSED_CLOSE_CODE.into(),
        reason: crate::db::contacts::WS_REFUSED_REASON.into(),
    };
    let _ = ws_sender
        .send(tungstenite::Message::Close(Some(frame)))
        .await;
}

/// Bounded set of relay dedup-keys recently received **from** a peer, so a
/// connection never echoes a peer's own chat/invite frame straight back to it.
/// FIFO eviction keeps it O(1) and memory-bounded under sustained traffic.
#[derive(Default)]
pub struct PeerEchoGuard {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl PeerEchoGuard {
    const CAP: usize = 4096;

    pub fn record(&mut self, key: String) {
        if self.set.insert(key.clone()) {
            self.order.push_back(key);
            if self.order.len() > Self::CAP {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }

    pub fn contains(&self, key: &str) -> bool {
        self.set.contains(key)
    }
}

/// Compute exponential backoff duration (exposed for testing).
pub fn compute_backoff(current: Duration, max: Duration) -> Duration {
    (current * 2).min(max)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_secure_peer_uses_an_explicit_tls_connector_for_the_platform_store() {
        let url = peer_ws_url("https://127.0.0.1:443").unwrap();
        assert!(matches!(
            peer_connector(&url).await.unwrap(),
            Some(tokio_tungstenite::Connector::Rustls(_))
        ));
        let local = peer_ws_url("http://127.0.0.1:3141").unwrap();
        assert!(peer_connector(&local).await.unwrap().is_none());
    }

    #[test]
    fn backoff_doubles() {
        let d = compute_backoff(Duration::from_secs(1), Duration::from_secs(60));
        assert_eq!(d, Duration::from_secs(2));
    }

    #[test]
    fn backoff_caps_at_max() {
        let d = compute_backoff(Duration::from_secs(32), Duration::from_secs(60));
        assert_eq!(d, Duration::from_secs(60));
    }

    #[test]
    fn ws_url_construction() {
        let kronn_url = "http://100.64.1.5:3456";
        let ws_url = format!(
            "{}/api/ws",
            kronn_url
                .replace("http://", "ws://")
                .replace("https://", "wss://")
        );
        assert_eq!(ws_url, "ws://100.64.1.5:3456/api/ws");
    }

    #[test]
    fn ws_url_construction_https() {
        let kronn_url = "https://peer.example.com:3456";
        let ws_url = format!(
            "{}/api/ws",
            kronn_url
                .replace("http://", "ws://")
                .replace("https://", "wss://")
        );
        assert_eq!(ws_url, "wss://peer.example.com:3456/api/ws");
    }

    fn test_state() -> AppState {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let mut config = crate::core::config::default_config();
        config.server.p2p_enabled = true;
        AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(config)),
            db,
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        )
    }

    async fn insert(state: &AppState, url: &str) -> crate::models::Contact {
        let contact = crate::models::Contact {
            id: uuid::Uuid::new_v4().to_string(),
            pseudo: "Peer".into(),
            avatar_email: None,
            kronn_url: url.into(),
            invite_code: format!("kronn:Peer@{}", url.trim_start_matches("http://")),
            status: "accepted".into(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let c = contact.clone();
        state
            .db
            .with_conn(move |conn| crate::db::contacts::insert_contact(conn, &c))
            .await
            .unwrap();
        contact
    }

    /// KT-2370 — the contact's own socket shows it online first; the dialled
    /// handshake then proves a new pairing, which is announced once, so the
    /// screen reads the give-back offer live. The same pairing again is no news.
    #[tokio::test]
    async fn a_dialled_handshake_announces_a_new_pairing_once() {
        let state = test_state();
        let contact = insert(&state, "http://10.0.0.52:3456").await;
        let mut bus = state.ws_broadcast.subscribe();
        let mut online = || {
            let mut count = 0;
            while let Ok(event) = bus.try_recv() {
                count += usize::from(matches!(event, WsMessage::Presence { online: true, .. }));
            }
            count
        };
        let inbound = crate::api::ws::LiveLink::up(
            &state,
            &contact.id,
            crate::core::peer_links::Side::Inbound,
            &contact.pseudo,
            &contact.invite_code,
        );
        assert_eq!(online(), 1, "the contact came online");
        let first = dialled_link_up(&state, &contact, "pin-1");
        assert_eq!(online(), 1, "the new pairing is announced");
        drop(first);
        let again = dialled_link_up(&state, &contact, "pin-1");
        assert_eq!(online(), 0, "the same pairing again is no news");
        drop((inbound, again));
    }

    /// KT-2409 (review round 8) — the catch-up a dialler writes pays what a
    /// failed check owed the contact; one the DB could not build does not.
    #[tokio::test]
    async fn a_written_catch_up_pays_what_was_owed() {
        let state = test_state();
        let id = insert(&state, "http://127.0.0.1:9").await.id;
        let (member, peer) = (id.clone(), crate::api::ws::PeerAuth::ContactId(id.clone()));
        let sql = |sql: &'static str| state.db.with_conn(move |conn| Ok(conn.execute_batch(sql)?));
        state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "INSERT INTO discussions (id, title, agent, language, participants_json,
                     created_at, updated_at, message_count, workspace_mode, no_agent,
                     shared_id, shared_with_json)
                     VALUES ('d-room', 'Shared', 'ClaudeCode', 'fr', '[]', datetime('now'),
                     datetime('now'), 0, 'Direct', 1, 's-room', json_array(?1))",
                    [member],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        state.peer_links.owe_catch_up(&id, 1);
        let mut sent: Vec<tungstenite::Message> = Vec::new();
        for unreadable in [
            "CREATE TEMP VIEW discussions AS SELECT * FROM main.discussions
             WHERE abs(-9223372036854775808) > 0;",
            // The rooms are listed, but no membership can be read.
            "CREATE TEMP VIEW discussions AS SELECT id, shared_id,
             CASE WHEN abs(-9223372036854775808) > 0 THEN shared_with_json END
             AS shared_with_json FROM main.discussions;",
        ] {
            sql(unreadable).await.unwrap();
            assert!(request_catch_up(&mut sent, &state, &peer, &id).await);
            sql("DROP VIEW temp.discussions;").await.unwrap();
            assert!(sent.is_empty(), "{sent:?}");
            assert!(
                state.peer_links.catch_up_debt(&id).is_some(),
                "paid by nothing written"
            );
        }
        // KT-2445 — a legacy row whose id or membership cannot decode
        // must neither expose that room nor prevent the healthy request.
        sql("CREATE TEMP VIEW discussions AS
             SELECT id, shared_id, shared_with_json FROM main.discussions
             UNION ALL SELECT 'bad-id', CAST(x'ff' AS TEXT), '[]'
             UNION ALL SELECT 'bad-members', 's-bad', CAST(x'ff' AS TEXT);")
        .await
        .unwrap();
        assert!(request_catch_up(&mut sent, &state, &peer, &id).await);
        sql("DROP VIEW temp.discussions;").await.unwrap();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].to_string().contains("s-room"));
        assert!(
            state.peer_links.catch_up_debt(&id).is_none(),
            "still owed once written"
        );

        // A known miss can be older than the ordinary reconnect window.
        sql(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 80)
             INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order, channel)
             SELECT 'm' || i, 'd-room', 'User', 'held', '2020-01-01T00:00:00Z', i, 'main' FROM n;",
        )
        .await
        .unwrap();
        state.peer_links.owe_catch_up(&id, 123);
        sent.clear();
        assert!(request_catch_up(&mut sent, &state, &peer, &id).await);
        assert_eq!(sent.len(), 1);
        let frame: WsMessage = serde_json::from_str(sent[0].to_text().unwrap()).unwrap();
        assert!(matches!(
            frame,
            WsMessage::DiscSyncRequest {
                since_timestamp: 122,
                ..
            }
        ));
    }

    /// Accept one WS connection and report when its stream ends.
    async fn peer_server() -> (String, tokio::sync::oneshot::Receiver<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            while let Some(Ok(frame)) = ws.next().await {
                if frame.is_close() {
                    break;
                }
            }
            let _ = closed_tx.send(());
        });
        (url, closed_rx)
    }

    #[tokio::test]
    async fn deleting_a_dialled_contact_ends_the_connection() {
        let state = test_state();
        let (url, closed) = peer_server().await;
        let contact = insert(&state, &url).await;
        let (stream, _) = tokio_tungstenite::connect_async(peer_ws_url(&url).unwrap())
            .await
            .unwrap();
        let peer = contact.clone();
        let task_state = state.clone();
        let connection =
            tokio::spawn(async move { handle_peer_connection(stream, &task_state, &peer).await });
        let id = contact.id.clone();
        state
            .db
            .with_conn(move |conn| crate::db::contacts::delete_contact(conn, &id))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(12), connection)
            .await
            .expect("the connection ends after revocation")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), closed)
            .await
            .expect("the peer sees the socket close")
            .unwrap();
    }

    #[tokio::test]
    async fn a_bootstrap_queued_behind_a_busy_db_sends_nothing_once_p2p_is_off() {
        let state = test_state();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let received = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let recorder = received.clone();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            while let Some(Ok(frame)) = ws.next().await {
                if let tungstenite::Message::Text(text) = frame {
                    recorder.lock().unwrap().push(text.to_string());
                }
            }
        });
        let contact = insert(&state, &url).await;
        let (stream, _) = tokio_tungstenite::connect_async(peer_ws_url(&url).unwrap())
            .await
            .unwrap();
        let db = state.db.clone();
        let busy = tokio::spawn(async move {
            let _ = db
                .with_conn(|_| {
                    std::thread::sleep(Duration::from_millis(600));
                    Ok(())
                })
                .await;
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let connection = {
            let state = state.clone();
            let peer = contact.clone();
            tokio::spawn(async move { handle_peer_connection(stream, &state, &peer).await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        state.p2p.set(false);
        busy.await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), connection)
            .await
            .expect("the connection ends")
            .unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(
            received.lock().unwrap().is_empty(),
            "no Presence nor sync request once P2P is off: {:?}",
            received.lock().unwrap()
        );
    }

    #[tokio::test]
    async fn aborting_a_peer_task_closes_its_socket() {
        let state = test_state();
        let (url, closed) = peer_server().await;
        let contact = insert(&state, &url).await;
        let task = tokio::spawn(connect_to_peer(state.clone(), contact));
        tokio::time::sleep(Duration::from_millis(500)).await;
        task.abort();
        tokio::time::timeout(Duration::from_secs(2), closed)
            .await
            .expect("no half of the socket outlives the aborted task")
            .unwrap();
    }

    /// Review round 3c (NIT) — a contact that stays refused is rechecked less
    /// and less: 300 s, doubling, never more than an hour apart.
    #[test]
    fn rechecks_back_off_to_an_hour() {
        let waits: Vec<u64> = (0..8).map(|n| repair_recheck_after(n).as_secs()).collect();
        assert_eq!(waits, [300, 600, 1200, 2400, 3600, 3600, 3600, 3600]);
        assert_eq!(repair_recheck_after(u32::MAX), REPAIR_RECHECK_MAX);
    }

    /// Review round 3b (item 7a) — a peer that keeps frames coming is still cut
    /// at the handshake deadline. Run on a thread of its own: a loop that never
    /// yields would hang the test instead of failing it.
    #[test]
    fn a_peer_that_keeps_frames_coming_is_cut_at_the_deadline() {
        let (done, cut) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let ended = runtime.block_on(async {
                let mut garbage = futures::stream::repeat_with(|| {
                    Ok::<_, tungstenite::Error>(tungstenite::Message::Text("{}".into()))
                });
                let now = tokio::time::Instant::now();
                let passed = next_before(&mut garbage, now).await.is_none();
                let deadline = tokio::time::Instant::now() + Duration::from_millis(50);
                passed
                    && matches!(
                        handshake_frame_before(&mut garbage, "Garbage", deadline).await,
                        Err(PeerEnd::Other)
                    )
            });
            let _ = done.send(ended);
        });
        assert_eq!(
            cut.recv_timeout(Duration::from_secs(10)),
            Ok(true),
            "a handshake outlived its deadline while frames kept coming"
        );
    }

    #[tokio::test]
    async fn p2p_off_or_an_invalid_url_dials_nothing() {
        let state = test_state();
        let contact = insert(&state, "http://127.0.0.1:9/admin#").await;
        assert!(dialable_contact(&state, &contact.id).await.is_some());
        assert!(peer_ws_url(&contact.kronn_url).is_none());
        state.p2p.set(false);
        assert!(dialable_contact(&state, &contact.id).await.is_none());
    }
}
