use axum::{
    extract::{
        connect_info::ConnectInfo,
        ws::{CloseFrame, Message, WebSocket},
        Query, State, WebSocketUpgrade,
    },
    http::HeaderMap,
    response::IntoResponse,
    Extension,
};
use chrono::Utc;
use futures::{SinkExt, StreamExt};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

use crate::core::peer_links::Side;
use crate::{core::ws_client::PeerEchoGuard, models::WsMessage, AppState};

// ── Invite-code brute-force protection ─────────────────────────────────────
//
// A peer that wants to talk to this Kronn instance must send a Presence
// message with a valid invite code as its first WS payload. Without rate
// limiting, an attacker could open many WebSocket connections and brute-force
// invite codes by spraying random values until one matches a contact in the
// local DB.
//
// We track failed invite-code attempts per remote IP in a process-local map
// (no DB, no shared state between restarts — fine for a desktop app where the
// process lives a few hours at most). After `MAX_FAILED_ATTEMPTS` failures
// inside `WINDOW`, the IP is rejected for `BAN_DURATION`.
mod rate_limit {
    use std::collections::HashMap;
    use std::net::IpAddr;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    /// How many failed invite-code attempts an IP can make before being banned.
    const MAX_FAILED_ATTEMPTS: u32 = 10;
    /// Sliding window over which failed attempts are counted.
    const WINDOW: Duration = Duration::from_secs(60);
    /// How long an IP stays banned after exceeding the threshold.
    const BAN_DURATION: Duration = Duration::from_secs(300);

    #[derive(Debug, Default)]
    struct AttemptState {
        first_failure: Option<Instant>,
        failure_count: u32,
        banned_until: Option<Instant>,
    }

    fn state() -> &'static Mutex<HashMap<IpAddr, AttemptState>> {
        static STATE: OnceLock<Mutex<HashMap<IpAddr, AttemptState>>> = OnceLock::new();
        STATE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    /// Returns true if `ip` is currently banned.
    pub(crate) fn is_banned(ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut map = match state().lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        // Opportunistic GC: drop entries that are neither banned nor in-window
        map.retain(|_, s| {
            s.banned_until.is_some_and(|until| until > now)
                || s.first_failure
                    .is_some_and(|t| now.duration_since(t) < WINDOW)
        });
        map.get(&ip)
            .and_then(|s| s.banned_until)
            .is_some_and(|until| until > now)
    }

    /// Record one failed invite-code attempt from `ip`. Returns true when the
    /// IP has just crossed the ban threshold (caller should log).
    pub fn record_failure(ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut map = match state().lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        let entry = map.entry(ip).or_default();

        // Reset window if it has elapsed since the first counted failure
        if let Some(first) = entry.first_failure {
            if now.duration_since(first) >= WINDOW {
                entry.first_failure = Some(now);
                entry.failure_count = 0;
            }
        } else {
            entry.first_failure = Some(now);
        }

        entry.failure_count += 1;
        if entry.failure_count >= MAX_FAILED_ATTEMPTS && entry.banned_until.is_none() {
            entry.banned_until = Some(now + BAN_DURATION);
            return true;
        }
        false
    }

    /// Count one refused admission before any side effect, and say whether
    /// the IP may still proceed (it is not banned once this one is counted).
    pub fn charge(ip: IpAddr) -> bool {
        if is_banned(ip) {
            return false;
        }
        if record_failure(ip) {
            tracing::warn!("WS: peer {ip} hit invite-code failure threshold and is now banned");
            return false;
        }
        true
    }

    /// KT-2369 — take back the charge of a hello that ended in an admission.
    /// A ban already set stays.
    pub fn release(ip: IpAddr) {
        let mut map = match state().lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if let Some(entry) = map.get_mut(&ip) {
            entry.failure_count = entry.failure_count.saturating_sub(1);
        }
    }

    /// Clear bookkeeping for a specific IP (used by tests).
    #[cfg(any(test, feature = "test-support"))]
    pub fn reset(ip: IpAddr) {
        if let Ok(mut map) = state().lock() {
            map.remove(&ip);
        }
    }

    #[cfg(all(test, feature = "full-tests"))]
    mod tests {
        use super::*;
        use std::net::Ipv4Addr;

        #[test]
        fn ban_after_threshold() {
            let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
            reset(ip);
            assert!(!is_banned(ip));
            for i in 0..MAX_FAILED_ATTEMPTS - 1 {
                let crossed = record_failure(ip);
                assert!(!crossed, "should not ban before threshold (iter {})", i);
                assert!(!is_banned(ip));
            }
            let crossed = record_failure(ip);
            assert!(crossed, "the threshold-crossing call must signal ban");
            assert!(is_banned(ip), "ip must be banned after threshold");
            reset(ip);
        }

        #[test]
        fn other_ip_not_affected_by_ban() {
            let bad = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2));
            let good = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 3));
            reset(bad);
            reset(good);
            for _ in 0..MAX_FAILED_ATTEMPTS {
                record_failure(bad);
            }
            assert!(is_banned(bad));
            assert!(!is_banned(good), "ban must be per-IP");
            reset(bad);
            reset(good);
        }
    }
}

/// What the recv-task should do with a single inbound frame, before
/// the peer has sent its `Presence`. Pure decision — no side-effect —
/// so we can unit-test the handshake policy without standing up a
/// full WebSocket harness. Mirrors the in-line logic in `handle_socket`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrePresenceAction {
    /// Heartbeat — answer Pong, stay unverified.
    Heartbeat,
    /// Caller can run the Presence verification path.
    Presence,
    /// Anything else: drop silently (debug-log), wait for Presence.
    Drop,
}

pub(crate) fn classify_pre_presence(msg: &WsMessage) -> PrePresenceAction {
    match msg {
        WsMessage::Ping { .. } => PrePresenceAction::Heartbeat,
        WsMessage::Presence { .. } => PrePresenceAction::Presence,
        _ => PrePresenceAction::Drop,
    }
}

/// Whether to reject a `Presence` frame *before* the contact lookup.
///
/// Empty `from_invite_code` is reserved for the local frontend, which
/// connects on the loopback interface and never carries a user-facing
/// invite code. Any non-loopback peer that sends an empty code is
/// trying to slip past the contact-lookup + rate-limit gate (which
/// only fires for non-empty codes) — the post-Presence verified
/// state would then let them broadcast `ChatMessage` /
/// `DiscussionInvite` into the local shared discussions.
///
/// Pure decision so we can unit-test the policy without mounting a
/// full WebSocket harness.
pub(crate) fn should_reject_empty_invite(invite_code: &str, is_local: bool) -> bool {
    invite_code.is_empty() && !is_local
}

/// Query string of the WS upgrade. `?token=` is what frontends before 0.14.3
/// sent; current ones offer the token as a subprotocol instead.
#[derive(Default, serde::Deserialize)]
pub struct WsAuthQuery {
    #[serde(default)]
    token: Option<String>,
}
crate::debug_without_secrets!(WsAuthQuery { ; masked: token });

/// GET /api/ws — WebSocket upgrade handler.
///
/// Accepts connections from:
/// - The local frontend: an allowed `Origin` plus the frontend credential
///   (token, or the loopback rule of `ws_client_is_local`). Full event bus.
/// - Federation peers, only when P2P is enabled: no browser origin, admitted
///   by an accepted contact's invite code. Peer-relayable frames only.
///
/// `ConnectInfo` is wrapped in `Option` so the handler also works in tests
/// that build the router without `into_make_service_with_connect_info`. A
/// missing one is never this machine (the production servers in `main.rs` and
/// `desktop/src-tauri/src/main.rs` always wire it); it only keys the rate
/// limits as loopback.
pub async fn ws_handler(
    ws: WebSocketUpgrade,
    // axum 0.8 dropped `OptionalFromRequestParts` for `ConnectInfo`; the
    // underlying request extension still lives behind `Extension<…>`, which
    // does implement it, so we extract that instead.
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    // Behind the nginx gateway (Docker) the socket peer is the gateway, and
    // `X-Real-IP` carries the real client. See `resolve_client_ip`.
    headers: HeaderMap,
    Query(query): Query<WsAuthQuery>,
    State(state): State<AppState>,
) -> axum::response::Response {
    use axum::http::StatusCode;
    let socket_ip = connect_info.map(|ext| ext.0 .0.ip());
    let in_docker = crate::core::env::is_docker();
    let peer_ip = resolve_client_ip(
        &headers,
        socket_ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)),
        in_docker,
    );
    // The HTTP rule of who is this machine (KT-2332).
    let peer_is_local = crate::core::net_expose::caller_is_local(
        in_docker,
        in_docker && crate::core::net_expose::docker_publish_is_loopback(),
        crate::core::net_expose::real_ip_header(&headers),
        socket_ip,
    );
    let dev_ui = crate::core::child_env::var("KRONN_DEV_UI_URL").ok();

    let config = state.config.read().await;
    // A browser always sends `Origin`: a foreign one is a page the operator
    // visits trying to reach the bus (cross-site WebSocket hijacking).
    let origin = classify_ws_origin(
        headers
            .get(axum::http::header::ORIGIN)
            .map(|value| value.to_str().unwrap_or("null")),
        &allowed_ws_origins(&config.server, dev_ui.as_deref(), in_docker),
    );
    if origin == WsOrigin::Foreign {
        drop(config);
        tracing::warn!("WS: refusing upgrade from a foreign Origin (client {peer_ip})");
        return StatusCode::FORBIDDEN.into_response();
    }
    let auth_required = config.server.auth_enabled && config.server.auth_token.is_some();
    // Locked auth (token not decryptable): no connection is the trusted frontend.
    let auth_locked = config.server.auth_locked
        && config.server.auth_enabled
        && config.server.auth_token.is_none();
    let strict_localhost = config.server.auth_strict_localhost;
    // KT-1596 — behind a TLS proxy on this machine every network peer arrives
    // from loopback: that address no longer says "the owner's own browser".
    let proxy_fronted = !crate::core::net_expose::loopback_peer_is_owner(
        crate::core::net_expose::proxy_declared_for(&config.server),
    );
    let p2p_enabled = state.p2p.enabled();
    let has_valid_token =
        {
            let expected = config.server.auth_token.as_deref();
            let bearer = crate::http_transport::bearer_credential(&headers);
            bearer.is_some_and(|bearer| {
                crate::core::bridge_token::operator_token_matches(expected, bearer)
            }) || query.token.as_deref().is_some_and(|token| {
                crate::core::bridge_token::operator_token_matches(expected, token)
            }) || subprotocol_credential(&headers).is_some_and(|token| {
                crate::core::bridge_token::operator_token_matches(expected, &token)
            })
        };
    drop(config);

    // No Origin means a non-browser client (a peer, a CLI): never the frontend.
    let is_local = origin == WsOrigin::Allowed
        && !auth_locked
        && ws_client_is_local(WsTrust {
            peer_is_local,
            auth_required,
            strict_localhost,
            proxy_fronted,
            has_valid_token,
        });
    if !is_local {
        // Peers carry no secret yet: federation stays off unless enabled.
        if !p2p_enabled || origin == WsOrigin::Allowed {
            tracing::warn!(
                "WS: refusing a non-frontend client {peer_ip} (P2P off or no frontend credential)"
            );
            return StatusCode::FORBIDDEN.into_response();
        }
        if rate_limit::is_banned(peer_ip) {
            tracing::warn!("WS: rejecting banned peer {peer_ip}");
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
    }
    // Every connection holds a slot until its Presence is admitted.
    let Some(slot) = pending::acquire(peer_ip) else {
        tracing::warn!("WS: too many unadmitted connections from {peer_ip}");
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.protocols([WS_PROTOCOL])
        .on_upgrade(move |socket| handle_socket(socket, state, peer_ip, is_local, slot))
        .into_response()
}

/// Subprotocol the server selects; the credential rides beside it.
pub const WS_PROTOCOL: &str = "kronn";
/// Prefix of the subprotocol that carries the operator token, base64url
/// encoded: a browser cannot set headers on a WebSocket, and a URL query
/// ends up in proxy logs.
pub const WS_AUTH_PROTOCOL_PREFIX: &str = "kronn.auth.";

/// The operator token offered as a `kronn.auth.<base64url>` subprotocol.
pub fn subprotocol_credential(headers: &HeaderMap) -> Option<String> {
    use base64::Engine as _;
    headers
        .get_all(axum::http::header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .find_map(|item| item.trim().strip_prefix(WS_AUTH_PROTOCOL_PREFIX))
        .and_then(|encoded| {
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(encoded)
                .ok()
        })
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

/// Where a WS upgrade comes from, judged by its `Origin` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsOrigin {
    /// No header: not a browser (a federation peer, a CLI, a test client).
    Absent,
    /// An exact origin of this Kronn's frontend.
    Allowed,
    /// Any other page, including the opaque `null` origin.
    Foreign,
}

/// Exact frontend origins: the CORS list for the listening port (the desktop
/// webview included), the gateway ports under Docker only, the configured domain, the Tauri
/// webview, the dev UI when `kronn start-dev` exported it, and the operator's
/// own list (LAN or Tailscale aliases).
pub(crate) fn allowed_ws_origins(
    server: &crate::models::ServerConfig,
    dev_ui: Option<&str>,
    in_docker: bool,
) -> Vec<String> {
    let port = server.listening_port();
    let mut origins = crate::http_transport::frontend_origins(&None, port, in_docker);
    if server.domain.is_some() {
        origins.extend(crate::http_transport::frontend_origins(
            &server.domain,
            port,
            in_docker,
        ));
    }
    origins.extend(
        [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
        ]
        .map(String::from),
    );
    if let Some(dev) = dev_ui.and_then(normalize_origin) {
        for alias in [
            ("://localhost:", "://127.0.0.1:"),
            ("://127.0.0.1:", "://localhost:"),
        ] {
            if dev.contains(alias.0) {
                origins.push(dev.replacen(alias.0, alias.1, 1));
            }
        }
        origins.push(dev);
    }
    origins.extend(server.frontend_origins.iter().cloned());
    // KT-1596 — the UI a declared TLS proxy serves: exactly its public origin.
    origins.extend(crate::core::net_expose::declared_origin(server));
    origins.iter().filter_map(|o| normalize_origin(o)).collect()
}

/// Classify the upgrade's `Origin` against the exact allowed list.
pub(crate) fn classify_ws_origin(origin: Option<&str>, allowed: &[String]) -> WsOrigin {
    let Some(origin) = origin else {
        return WsOrigin::Absent;
    };
    match normalize_origin(origin) {
        Some(origin) if allowed.contains(&origin) => WsOrigin::Allowed,
        _ => WsOrigin::Foreign,
    }
}

/// Canonical `scheme://host[:port]` (lowercase, default port dropped, a
/// trailing slash allowed), or None for anything else: paths, queries,
/// credentials, `null`, or an authority the URL parser does not read whole.
pub fn normalize_origin(origin: &str) -> Option<String> {
    let origin = origin.trim();
    if origin.contains(['\\', ' ', '\t']) {
        return None;
    }
    if origin.eq_ignore_ascii_case("tauri://localhost") {
        return Some("tauri://localhost".into());
    }
    let url = reqwest::Url::parse(origin).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || url.host().is_none()
    {
        return None;
    }
    // The parser forgives trailing garbage after an IPv6 literal or a port in
    // some forms: the serialization must give back what was written.
    let canonical = url.origin().ascii_serialization();
    let written = origin
        .strip_suffix('/')
        .unwrap_or(origin)
        .to_ascii_lowercase();
    let explicit_default = match url.scheme() {
        "http" => format!("{canonical}:80"),
        _ => format!("{canonical}:443"),
    };
    (written == canonical || written == explicit_default).then_some(canonical)
}

/// Unadmitted connections per client IP. The slot is released when the
/// Presence is admitted or the socket ends, whichever comes first.
mod pending {
    use std::collections::HashMap;
    use std::net::IpAddr;
    use std::sync::{Mutex, OnceLock};

    /// Most sockets one IP may hold open before its Presence is admitted.
    pub const MAX_PER_IP: u32 = 16;

    fn counts() -> &'static Mutex<HashMap<IpAddr, u32>> {
        static COUNTS: OnceLock<Mutex<HashMap<IpAddr, u32>>> = OnceLock::new();
        COUNTS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub struct Slot(IpAddr);

    pub fn acquire(ip: IpAddr) -> Option<Slot> {
        let mut map = counts().lock().unwrap_or_else(|p| p.into_inner());
        let count = map.entry(ip).or_insert(0);
        if *count >= MAX_PER_IP {
            return None;
        }
        *count += 1;
        Some(Slot(ip))
    }

    impl Drop for Slot {
        fn drop(&mut self) {
            let mut map = counts().lock().unwrap_or_else(|p| p.into_inner());
            if let Some(count) = map.get_mut(&self.0) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    map.remove(&self.0);
                }
            }
        }
    }
}

/// Resolve the client IP that keys rate limits, bans and logs. It grants no
/// trust: who is this machine is `net_expose::caller_is_local` (KT-2332).
///
/// `X-Real-IP` is honoured only under Docker AND when the TCP peer is itself
/// on a private network (the bundled nginx overwrites the header with
/// `$remote_addr`). Natively axum talks to clients directly, so the header is
/// attacker-controlled and ignored. `X-Forwarded-For` is never read: the
/// gateway does not set it, so it would pass through from the client as is.
pub(crate) fn resolve_client_ip(headers: &HeaderMap, socket_ip: IpAddr, in_docker: bool) -> IpAddr {
    if !in_docker || !is_trusted_client_ip(socket_ip) {
        return socket_ip;
    }
    // A doubled header names no one: the socket keys the limits then.
    crate::core::net_expose::real_ip_header(headers)
        .and_then(|s| s.trim().parse::<IpAddr>().ok())
        .unwrap_or(socket_ip)
}

/// Inputs of the "is this the local frontend" decision for one WS upgrade.
#[derive(Debug, Clone, Copy)]
pub struct WsTrust {
    /// `net_expose::caller_is_local`: the HTTP bypass's own answer.
    pub peer_is_local: bool,
    /// `auth_enabled` and a token configured, as in `auth_middleware`.
    pub auth_required: bool,
    pub strict_localhost: bool,
    /// A TLS proxy on this machine forwards the network's traffic (KT-1596):
    /// a loopback peer is the proxy, not the owner, so only a token qualifies.
    pub proxy_fronted: bool,
    pub has_valid_token: bool,
}

/// Whether the connection is the local frontend: it receives the full event
/// bus and may use the empty-invite Presence shortcut.
///
/// A valid token always qualifies. Otherwise only a caller the HTTP bypass
/// calls local qualifies (`peer_is_local`, which already reads the Docker
/// publish), auth on or off; with auth required, strict-localhost withdraws
/// even that (KT-2332). Not with auth off: every HTTP read is then open to any
/// caller, and this receive-only bus carries no more, so the owner's UI keeps
/// its live updates without the token.
pub(crate) fn ws_client_is_local(t: WsTrust) -> bool {
    if t.has_valid_token {
        return true;
    }
    if t.proxy_fronted {
        return false;
    }
    if t.auth_required && t.strict_localhost {
        return false;
    }
    t.peer_is_local
}

/// Loopback OR private-range (RFC1918 / IPv6 ULA / link-local): the socket
/// peers whose `X-Real-IP` keys the rate limits. Never a grant of trust.
pub(crate) fn is_trusted_client_ip(ip: IpAddr) -> bool {
    crate::core::net_expose::is_private_or_loopback_ip(ip)
}

/// Who a connection was admitted as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Frontend,
    /// An accepted contact, by its id: its invite code and secret were
    /// checked at Presence, and only the id is trusted from then on.
    Peer(String),
}

/// WebSocket close code of a refused peer (the 4000 range is for applications).
pub const WS_REFUSED_CLOSE_CODE: u16 = 4401;
/// KT-2369 — close code of a peer older than the handshake (0.15.4): it is not
/// refused, it must update.
pub const WS_OUTDATED_CLOSE_CODE: u16 = 4426;
/// What that peer reads (123 bytes at most on the wire).
pub const WS_OUTDATED_REASON: &str =
    "Both Kronn need 0.15.4 or later for contacts: update this Kronn to reconnect";
/// How long a refused peer's socket may take to deliver its close reason.
pub(crate) const REFUSAL_GRACE: Duration = Duration::from_secs(3);
/// How long a socket we closed waits for the peer's own close.
const CLOSE_LINGER: Duration = Duration::from_secs(2);
/// What it reads meanwhile at most: far above a burst in flight.
const CLOSE_LINGER_BYTES: usize = 16 * 1024 * 1024;
/// A client must present itself within this window.
const PRESENCE_DEADLINE: Duration = Duration::from_secs(10);
/// How often a quiet peer's authorization is read again.
pub const PEER_RECHECK_INTERVAL: Duration = Duration::from_secs(5);
/// Minimum spacing between two answered heartbeats.
const HEARTBEAT_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// The send half, the receive half and the peer re-check run as futures of
/// this one task: when any ends, the others are dropped with the socket, so
/// nothing outlives a revoked contact.
async fn handle_socket(
    socket: WebSocket,
    state: AppState,
    peer_ip: IpAddr,
    is_local: bool,
    slot: pending::Slot,
) {
    let (mut ws_sender, mut ws_receiver) = socket.split();
    let mut broadcast_rx = state.ws_broadcast.subscribe();
    let (admission_tx, admission_rx) = tokio::sync::watch::channel::<Option<Admission>>(None);
    let watch_rx = admission_rx.clone();
    // KT-2370 — the inbound hash a peer proved at admission: a re-pair changes
    // it, and the socket opened with the old secret is closed.
    let (pin_tx, pin_rx) = tokio::sync::watch::channel::<Option<String>>(None);
    // Heartbeat answers and refusals go to this socket only, never onto the bus.
    let (direct_tx, mut direct_rx) = tokio::sync::mpsc::channel::<WsMessage>(PEER_ANSWERS_QUEUED);
    // A refused peer is told how to re-pair: the send half writes the close frame.
    let (refuse_tx, mut refuse_rx) = tokio::sync::mpsc::channel::<(u16, &'static str)>(1);
    // Keys of relayable frames received from this peer, never echoed back.
    let echo_guard = Mutex::new(PeerEchoGuard::default());
    // KT-2369 — this side wrote the close: the peer's own close is awaited.
    let mut wrote_close = false;

    let send = async {
        // A peer's socket is nearly silent; pinging keeps middleboxes (WSL2's
        // NAT drops idle TCP in ~5 s) from killing it without a Close frame.
        // The frontend pings on its own every 30 s.
        let keepalive_every = if is_local {
            Duration::from_secs(86_400)
        } else {
            crate::core::ws_client::WS_KEEPALIVE_INTERVAL
        };
        let mut keepalive = tokio::time::interval(keepalive_every);
        keepalive.tick().await;
        // Only the writer drains the offline backlog. A stalled peer must
        // still be able to send messages, including while its welcome drains.
        let mut pending = std::collections::VecDeque::new();
        // A dialler drops room traffic that precedes the welcome. The backlog
        // loaded after the welcome and the dialler's catch-up cover it.
        let mut welcomed = false;
        // The contact a catch-up is owed to, once its requests are queued.
        let mut owed: Option<(String, crate::core::peer_links::CatchUpDebt)> = None;
        let mut revoked = false;
        loop {
            if pending.is_empty() {
                // Every queued request is written: the debt is paid.
                if let Some((id, debt)) = owed.take() {
                    state.peer_links.settle_catch_up(&id, debt);
                }
            }
            let msg = tokio::select! {
                _ = std::future::ready(()), if !pending.is_empty() => {
                    let Some(invite) = pending.pop_front() else { continue };
                    let Some(Admission::Peer(id)) = admission_rx.borrow().clone() else { break };
                    match PeerAuth::ContactId(id).may_receive(&state, &invite).await {
                        None => {
                            revoked = true;
                            break;
                        }
                        Some(false) => continue,
                        Some(true) => invite,
                    }
                }
                _ = keepalive.tick() => {
                    if ws_sender.send(Message::Ping(Vec::<u8>::new().into())).await.is_err() {
                        break;
                    }
                    continue;
                }
                Some(direct) = direct_rx.recv() => direct,
                Some((code, reason)) = refuse_rx.recv() => {
                    close_after_answers(&mut ws_sender, &mut direct_rx, code, reason).await;
                    wrote_close = true;
                    break;
                }
                recv = broadcast_rx.recv() => match recv {
                    Ok(msg) => {
                        let admission = admission_rx.borrow().clone();
                        match admission {
                            None => continue,
                            Some(Admission::Frontend) => {}
                            Some(Admission::Peer(contact_id)) => {
                                // A peer only gets relayable frames, never its own echo.
                                if !welcomed || !msg.is_peer_relayable() {
                                    continue;
                                }
                                if let Some(key) = msg.relay_dedup_key() {
                                    if echo_guard.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
                                        continue;
                                    }
                                }
                                // Only a member of that shared discussion gets it.
                                match PeerAuth::ContactId(contact_id).may_receive(&state, &msg).await {
                                    None => {
                                        revoked = true;
                                        break;
                                    }
                                    Some(false) => continue,
                                    Some(true) => {}
                                }
                            }
                        }
                        msg
                    }
                    // Fell behind a burst: skip the gap, keep the socket.
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            };
            if let Ok(json) = serde_json::to_string(&msg) {
                if ws_sender.send(Message::Text(json.into())).await.is_err() {
                    break;
                }
                // KT-2401 — a share written to a contact no longer waits for it.
                let admitted = admission_rx.borrow().clone();
                if let Some(Admission::Peer(contact_id)) = admitted {
                    if matches!(msg, WsMessage::PeerWelcome { .. }) {
                        welcomed = true;
                        pending =
                            crate::api::federation::pending_share_invites(&state, &contact_id)
                                .await
                                .into();
                        // The host may be the only dialler. Ask it to confirm
                        // our existing mirrors even on the inbound socket.
                        pending.extend(
                            crate::api::federation::mirror_checks(&state, &contact_id).await,
                        );
                        // A message this side could not check is asked for
                        // again, as a dialler's catch-up does.
                        if let Some(debt) = state.peer_links.catch_up_debt(&contact_id) {
                            let requests = crate::core::ws_client::catch_up_requests(
                                &state,
                                &contact_id,
                                Some(debt.since()),
                            );
                            if let Some(requests) = requests.await {
                                pending.extend(requests);
                                owed = Some((contact_id.clone(), debt));
                            }
                        }
                    }
                    crate::api::federation::share_delivered(&state, &msg, &contact_id).await;
                }
            }
        }
        // KT-2369 — a contact deleted here is told so, after its answers.
        let admitted = admission_rx.borrow().clone();
        if let (true, Some(Admission::Peer(id))) = (revoked, admitted) {
            if deleted_here(&state, &id).await {
                let reason = crate::db::contacts::WS_REFUSED_REASON;
                close_after_answers(
                    &mut ws_sender,
                    &mut direct_rx,
                    WS_REFUSED_CLOSE_CODE,
                    reason,
                )
                .await;
                wrote_close = true;
            }
        }
    };

    let recv = async {
        let mut slot = Some(slot);
        let mut peer_contact: Option<String> = None;
        let mut handshake: Option<PendingHandshake> = None;
        let mut _live_link: Option<LiveLink> = None;
        let mut last_heartbeat: Option<tokio::time::Instant> = None;
        let presence_deadline = tokio::time::Instant::now() + PRESENCE_DEADLINE;
        // The frontend may stay quiet for long; a peer must send something
        // (its keepalive counts) within WS_IDLE_TIMEOUT.
        let idle = if is_local {
            Duration::from_secs(86_400)
        } else {
            crate::core::ws_client::WS_IDLE_TIMEOUT
        };
        loop {
            let next = if slot.is_none() {
                tokio::time::timeout(idle, ws_receiver.next()).await.ok()
            } else {
                // A socket that keeps frames ready is still closed at the deadline.
                crate::core::ws_client::next_before(&mut ws_receiver, presence_deadline).await
            };
            let frame = match next {
                None | Some(None) | Some(Some(Err(_))) => break,
                Some(Some(Ok(frame))) => frame,
            };
            let text = match frame {
                Message::Text(text) => text,
                Message::Close(frame) => {
                    // KT-2369 — a contact that proved the pairing, then closes
                    // with the refusal code, deleted us: to re-pair at once,
                    // unless this side paired it again since the socket opened.
                    let refused = frame.is_some_and(|f| f.code == WS_REFUSED_CLOSE_CODE);
                    if let (true, Some(id)) = (refused, peer_contact.as_deref()) {
                        let pin = pin_rx.borrow().clone();
                        if pin_holds(&state, id, pin.as_deref()).await {
                            crate::core::ws_client::demote_to_repair(&state, id).await;
                        }
                    }
                    break;
                }
                _ => continue,
            };
            let Ok(ws_msg) = serde_json::from_str::<WsMessage>(&text) else {
                continue;
            };

            // Heartbeats are answered before admission (a peer resuming from
            // suspend races its Presence, TD-20260504), on this socket only.
            if classify_pre_presence(&ws_msg) == PrePresenceAction::Heartbeat {
                if let WsMessage::Ping { timestamp } = ws_msg {
                    if last_heartbeat.is_none_or(|at| at.elapsed() >= HEARTBEAT_MIN_INTERVAL) {
                        last_heartbeat = Some(tokio::time::Instant::now());
                        let _ = direct_tx.try_send(WsMessage::Pong { timestamp });
                    }
                }
                continue;
            }

            if slot.is_some() {
                // KT-2369 — a peer proves the pairing over this socket's nonces
                // before anything it sends is read; the frontend presents itself.
                let step = match &ws_msg {
                    WsMessage::Presence {
                        from_invite_code, ..
                    } if from_invite_code.is_empty() => admit_presence("", peer_ip, is_local)
                        .map(Handshake::Admitted)
                        .unwrap_or(Handshake::Refused(WS_REFUSED_CLOSE_CODE)),
                    // A peer older than the handshake: it sends its secret, which
                    // is never read. It is told to update.
                    WsMessage::Presence { .. } => {
                        rate_limit::charge(peer_ip);
                        Handshake::Refused(WS_OUTDATED_CLOSE_CODE)
                    }
                    WsMessage::PeerHello {
                        from_invite_code,
                        nonce,
                        protocol,
                        recheck,
                    } if handshake.is_none() => {
                        if *protocol < crate::core::peer_links::PROTOCOL {
                            rate_limit::charge(peer_ip);
                            Handshake::Refused(WS_OUTDATED_CLOSE_CODE)
                        } else {
                            match peer_challenge(&state, from_invite_code, nonce, *recheck, peer_ip)
                                .await
                            {
                                Some((challenge, pending)) => {
                                    handshake = Some(pending);
                                    let _ = direct_tx.send(challenge).await;
                                    Handshake::Pending
                                }
                                None => Handshake::Refused(WS_REFUSED_CLOSE_CODE),
                            }
                        }
                    }
                    WsMessage::PeerProof { proof } => match handshake.take() {
                        Some(pending) => admit_peer_proof(&state, &pending, proof, peer_ip)
                            .await
                            .map(|(contact, pin)| {
                                pin_tx.send_replace(Some(pin));
                                Handshake::AdmittedContact(
                                    Admission::Peer(contact.id.clone()),
                                    contact,
                                )
                            })
                            .unwrap_or(Handshake::Refused(WS_REFUSED_CLOSE_CODE)),
                        // A proof with no hello before it is charged like a hello.
                        None => {
                            rate_limit::charge(peer_ip);
                            Handshake::Refused(WS_REFUSED_CLOSE_CODE)
                        }
                    },
                    _ => {
                        tracing::debug!("WS: ignoring pre-admission frame from {peer_ip}");
                        Handshake::Pending
                    }
                };
                let (admission, contact) = match step {
                    Handshake::Pending => continue,
                    Handshake::Refused(code) => {
                        if !is_local || code == WS_OUTDATED_CLOSE_CODE {
                            // Same words whatever the reason: the peer learns how to
                            // re-pair (or to update), not which check failed.
                            let reason = if code == WS_OUTDATED_CLOSE_CODE {
                                WS_OUTDATED_REASON
                            } else {
                                crate::db::contacts::WS_REFUSED_REASON
                            };
                            let _ = refuse_tx.send((code, reason)).await;
                            tokio::time::sleep(REFUSAL_GRACE).await;
                        }
                        break;
                    }
                    Handshake::Admitted(admission) => (admission, None),
                    Handshake::AdmittedContact(admission, contact) => (admission, Some(contact)),
                };
                slot = None;
                if let (Admission::Peer(contact_id), Some(contact)) = (&admission, contact) {
                    peer_contact = Some(contact_id.clone());
                    // The contact is online while this authenticated socket lives.
                    _live_link = Some(LiveLink::up(
                        &state,
                        contact_id,
                        Side::Inbound,
                        &contact.pseudo,
                        &contact.invite_code,
                    ));
                    // Publish admission before the writer can take the welcome.
                    admission_tx.send_replace(Some(admission.clone()));
                    let _ = direct_tx
                        .send(WsMessage::PeerWelcome {
                            protocol: crate::core::peer_links::PROTOCOL,
                        })
                        .await;
                } else {
                    admission_tx.send_replace(Some(admission));
                }
                continue;
            }

            // Only an accepted contact feeds shared discussions; the frontend
            // writes through the HTTP API and sends nothing else here.
            let Some(contact_id) = peer_contact.as_deref() else {
                continue;
            };
            if let WsMessage::DeliveryRefused {
                shared_discussion_id,
                message_id,
                reason,
            } = &ws_msg
            {
                crate::api::federation::record_refused_delivery(
                    &state,
                    contact_id,
                    shared_discussion_id,
                    message_id,
                    *reason,
                )
                .await;
                continue;
            }
            if !ws_msg.is_peer_relayable() {
                continue;
            }
            match ingest_relayable_frame(
                &state,
                &ws_msg,
                &PeerAuth::ContactId(contact_id.to_owned()),
            )
            .await
            {
                Ingest::Revoked => {
                    tracing::warn!("WS: peer {peer_ip} is no longer authorized, closing");
                    let peer = PeerAuth::ContactId(contact_id.to_owned());
                    let refusal = revoked_refusal(&state, &ws_msg, &peer).await;
                    let answered = refusal.is_some_and(|r| direct_tx.try_send(r).is_ok());
                    let told = deleted_here(&state, contact_id).await
                        && close_queued(refuse_tx.try_send((
                            WS_REFUSED_CLOSE_CODE,
                            crate::db::contacts::WS_REFUSED_REASON,
                        )));
                    if answered || told {
                        tokio::time::sleep(REFUSAL_GRACE).await;
                    }
                    break;
                }
                Ingest::Skip => {}
                Ingest::Refused(reason) => {
                    // Dropped only past `PEER_ANSWERS_QUEUED`, when this peer
                    // stopped reading: the receive half never waits on it.
                    if let Some(refusal) = delivery_refusal(&ws_msg, reason) {
                        let _ = direct_tx.try_send(refusal);
                    }
                }
                Ingest::Broadcast(frame) => {
                    // Recorded before broadcasting so the send half never
                    // echoes it straight back.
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

    // Revocation also ends a peer that only sends keepalives; a change to a
    // contact (a re-pair) is checked at once.
    let recheck = async {
        let mut every = tokio::time::interval(PEER_RECHECK_INTERVAL);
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
            let admission = watch_rx.borrow().clone();
            if let Some(Admission::Peer(contact_id)) = admission {
                let pin = pin_rx.borrow().clone();
                if !peer_authorized(&state, &contact_id).await
                    || !pin_holds(&state, &contact_id, pin.as_deref()).await
                {
                    tracing::warn!("WS: peer {peer_ip} was revoked or re-paired, closing");
                    // KT-2369 — the send half tells a deleted contact so.
                    let reason = crate::db::contacts::WS_REFUSED_REASON;
                    if deleted_here(&state, &contact_id).await
                        && close_queued(refuse_tx.try_send((WS_REFUSED_CLOSE_CODE, reason)))
                    {
                        tokio::time::sleep(REFUSAL_GRACE).await;
                    }
                    break;
                }
            }
        }
    };

    // The shared federation cancellation: a peer ends as soon as P2P is off.
    let p2p_off = async {
        if is_local {
            std::future::pending::<()>().await;
        }
        crate::api::federation::until_p2p_off(&state).await;
    };

    tokio::select! {
        _ = send => {}
        _ = recv => {}
        _ = recheck => {}
        _ = p2p_off => {}
    }
    // KT-2369 — only an admitted peer can have frames in flight: a refused
    // handshake is closed at once, as its connection slot is already freed.
    let admitted = matches!(*admission_rx.borrow(), Some(Admission::Peer(_)));
    if wrote_close && admitted {
        linger_after_close(&mut ws_receiver).await;
    }
}

/// KT-2370 — the contact still holds the pairing a socket proved when it was
/// opened (`pin`, the inbound hash): false once it was re-paired or unpaired.
pub(crate) async fn pin_holds(state: &AppState, contact_id: &str, pin: Option<&str>) -> bool {
    let Some(pin) = pin.map(str::to_owned) else {
        return false;
    };
    let id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| crate::db::contacts::inbound_secret_hash(conn, &id))
        .await
        .ok()
        .flatten()
        .is_some_and(|held| held == pin)
}

/// P2P is enabled and `contact_id` is still an accepted contact.
pub(crate) async fn peer_authorized(state: &AppState, contact_id: &str) -> bool {
    PeerAuth::ContactId(contact_id.to_owned())
        .check(state)
        .await
}

/// KT-2369 — one authenticated socket to a contact. The contact shows online
/// while any of them lives: the first announces it online, the last one dropped
/// (an aborted task included) announces it offline.
pub struct LiveLink {
    state: AppState,
    contact_id: String,
    side: Side,
    pseudo: String,
    invite_code: String,
}

impl LiveLink {
    pub fn up(
        state: &AppState,
        contact_id: &str,
        side: Side,
        pseudo: &str,
        invite_code: &str,
    ) -> Self {
        Self::up_announcing(state, contact_id, side, pseudo, invite_code, false)
    }

    /// As [`LiveLink::up`], and announced online even when another socket
    /// already shows the contact online, when `announce` says the link brought
    /// news: KT-2370, a dialled handshake that newly proved the pairing opens
    /// the give-back offer the screen reads on that event.
    pub(crate) fn up_announcing(
        state: &AppState,
        contact_id: &str,
        side: Side,
        pseudo: &str,
        invite_code: &str,
        announce: bool,
    ) -> Self {
        let link = Self {
            state: state.clone(),
            contact_id: contact_id.to_owned(),
            side,
            pseudo: pseudo.to_owned(),
            invite_code: invite_code.to_owned(),
        };
        if state.peer_links.up(contact_id, side) || announce {
            link.announce(true);
        }
        link
    }

    fn announce(&self, online: bool) {
        let _ = self.state.ws_broadcast.send(WsMessage::Presence {
            from_pseudo: self.pseudo.clone(),
            from_invite_code: self.invite_code.clone(),
            from_secret: Default::default(),
            online,
        });
    }
}

impl Drop for LiveLink {
    fn drop(&mut self) {
        if self.state.peer_links.down(&self.contact_id, self.side) {
            self.announce(false);
        }
    }
}

/// One step of a socket's admission.
enum Handshake {
    Pending,
    Refused(u16),
    Admitted(Admission),
    AdmittedContact(Admission, crate::models::Contact),
}

/// KT-2369 — a hello answered with a challenge, waiting for the dialer's proof.
pub struct PendingHandshake {
    dialer_code: String,
    dialer_nonce: String,
    listener_nonce: String,
}

/// KT-2369 — answer a dialer's hello: this side's nonce and its proof over the
/// dialer's nonce, keyed by the secret this side presents to that contact. A
/// code this side cannot answer for (unknown, or never paired) gets a challenge
/// that looks the same and admits nobody, so the hello is no oracle: every
/// hello is charged to the IP, known code or not, and only an admission takes
/// the charge back. An unknown well-formed code is recorded as a contact
/// request, within the quota and off this answer's path, unless it only
/// rechecks a pairing (a deleted contact would ask again after each decline).
/// None for a malformed hello, or with P2P off.
pub(crate) async fn peer_challenge(
    state: &AppState,
    invite_code: &str,
    dialer_nonce: &str,
    recheck: bool,
    peer_ip: IpAddr,
) -> Option<(WsMessage, PendingHandshake)> {
    if invite_code.is_empty()
        || invite_code.len() > crate::db::contacts::MAX_INVITE_CODE_LEN
        || !crate::db::contacts::is_well_formed_secret(dialer_nonce)
    {
        rate_limit::charge(peer_ip);
        return None;
    }
    // Charged before any other answer, P2P turned off since the upgrade included.
    let within_quota = rate_limit::charge(peer_ip);
    if !state.p2p.enabled() {
        return None;
    }
    let code = invite_code.to_owned();
    let keys = state
        .db
        .with_conn(move |conn| crate::db::contacts::peer_keys_by_code(conn, &code))
        .await;
    let listener_nonce = crate::core::peer_links::new_nonce();
    let key = match keys {
        Ok(Some(keys)) => keys
            .outbound_secret
            .map(|secret| crate::db::contacts::hash_secret(&secret)),
        Ok(None) => {
            if within_quota && !recheck {
                let (state, code) = (state.clone(), invite_code.to_owned());
                tokio::spawn(async move { record_contact_request(&state, &code, peer_ip).await });
            }
            None
        }
        Err(error) => {
            tracing::warn!("WS: contact lookup failed for {peer_ip}: {error}");
            None
        }
    };
    let proof = match key {
        Some(key) => crate::core::peer_links::listener_proof(
            &key,
            invite_code,
            dialer_nonce,
            &listener_nonce,
        ),
        None => crate::core::peer_links::new_nonce(),
    };
    Some((
        WsMessage::PeerChallenge {
            nonce: listener_nonce.clone(),
            proof,
        },
        PendingHandshake {
            dialer_code: invite_code.to_owned(),
            dialer_nonce: dialer_nonce.to_owned(),
            listener_nonce,
        },
    ))
}

/// KT-2369 — admit a dialer whose proof over this socket's nonces answers the
/// secret its contact was paired with: an accepted contact (and the hash it was
/// admitted with) or None, worded the same whatever failed. The hello's charge
/// stands for a refusal and is taken back for an admission.
pub(crate) async fn admit_peer_proof(
    state: &AppState,
    pending: &PendingHandshake,
    proof: &str,
    peer_ip: IpAddr,
) -> Option<(crate::models::Contact, String)> {
    if !state.p2p.enabled() {
        return None;
    }
    let (code, dialer_nonce, listener_nonce, proof) = (
        pending.dialer_code.clone(),
        pending.dialer_nonce.clone(),
        pending.listener_nonce.clone(),
        proof.to_owned(),
    );
    let verdict = state
        .db
        .with_conn(move |conn| {
            let mut pin = None;
            let mut auth = crate::db::contacts::authenticate_peer_by(conn, &code, |stored| {
                pin = Some(stored.to_owned());
                crate::core::peer_links::proofs_equal(
                    &crate::core::peer_links::dialer_proof(
                        stored,
                        &code,
                        &dialer_nonce,
                        &listener_nonce,
                    ),
                    &proof,
                )
            })?;
            // The proof holds for a contact to re-pair: a refusal turned it so,
            // and a refusal proves nothing (see `db::contacts::dialled`).
            let mut restored = false;
            if matches!(&auth, crate::db::contacts::InviteAuth::NotAccepted { status, .. }
                if status == crate::db::contacts::STATUS_NEEDS_REPAIR)
            {
                if let Some(mut contact) =
                    crate::db::contacts::find_contact_by_invite_code(conn, &code)?
                {
                    if crate::db::contacts::restore_repaired(conn, &contact.id)? {
                        contact.status = "accepted".into();
                        auth = crate::db::contacts::InviteAuth::Accepted(contact);
                        restored = true;
                    }
                }
            }
            Ok((auth, pin, restored))
        })
        .await;
    match verdict {
        Ok((crate::db::contacts::InviteAuth::Accepted(contact), Some(pin), restored)) => {
            if restored {
                tracing::info!("WS: {} proved the pairing again, restored", contact.pseudo);
                let _ = state.ws_broadcast.send(WsMessage::ContactChanged {
                    contact_id: contact.id.clone(),
                    pseudo: contact.pseudo.clone(),
                    change: crate::models::ContactChange::Restored,
                });
            }
            rate_limit::release(peer_ip);
            return Some((contact, pin));
        }
        Ok((crate::db::contacts::InviteAuth::NotAccepted { pseudo, status }, _, _)) => {
            tracing::warn!("WS: refusing contact {pseudo} from {peer_ip}: status {status}");
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("WS: contact lookup failed for {peer_ip}: {error}"),
    }
    None
}

/// KT-2401 — answers queued for one peer's socket: a reconnect's mirror
/// checks, each answered, fit twice over. Past that a peer that stopped
/// reading gets no more, and the receive half never waits on it.
pub const PEER_ANSWERS_QUEUED: usize = 2 * crate::api::federation::MAX_MIRROR_CHECKS as usize;

/// The longest shared id an answer repeats: Kronn makes far shorter ones, and
/// a queued answer stays small.
const MAX_ECHOED_ID: usize = 128;

/// KT-2369 — the answer to a chat message this side refused, and why (KT-2409).
pub fn delivery_refusal(
    msg: &WsMessage,
    reason: crate::models::DeliveryRefusal,
) -> Option<WsMessage> {
    match msg {
        WsMessage::ChatMessage {
            shared_discussion_id,
            message_id,
            ..
        } if shared_discussion_id.len() <= MAX_ECHOED_ID && peer_message_id_valid(message_id) => {
            Some(WsMessage::DeliveryRefused {
                shared_discussion_id: shared_discussion_id.clone(),
                message_id: message_id.clone(),
                reason,
            })
        }
        WsMessage::DiscSyncRequest {
            shared_discussion_id,
            ..
        } if shared_discussion_id.len() <= MAX_ECHOED_ID => Some(WsMessage::ShareWithdrawn {
            shared_discussion_id: shared_discussion_id.clone(),
            target_contact: None,
        }),
        _ => None,
    }
}

/// KT-2369 — the answer to a chat message from a contact deleted or turned to
/// re-pair here, so its author marks it not delivered. Nothing else is
/// answered: a sync request answered so would read as a withdrawn share. None
/// when P2P is off or the check failed: the next link's catch-up delivers it.
pub(crate) async fn revoked_refusal(
    state: &AppState,
    msg: &WsMessage,
    peer: &PeerAuth,
) -> Option<WsMessage> {
    if !matches!(msg, WsMessage::ChatMessage { .. }) || !state.p2p.enabled() {
        return None;
    }
    let check = peer.clone();
    match state
        .db
        .with_conn(move |conn| check.accepted_contact_id(conn))
        .await
    {
        Ok(None) => delivery_refusal(msg, crate::models::DeliveryRefusal::NotMember),
        _ => None,
    }
}

/// KT-2369 — the contact was deleted here (P2P on, the check held): its socket
/// closes with the refusal code, so the peer turns it to re-pair at once and
/// marks what it sends next as not delivered. A contact to re-pair is not told
/// so: proving the pairing again restores it.
pub(crate) async fn deleted_here(state: &AppState, contact_id: &str) -> bool {
    if !state.p2p.enabled() {
        return false;
    }
    let id = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| Ok(crate::db::contacts::get_contact(conn, &id)?.is_none()))
        .await
        .unwrap_or(false)
}

/// KT-2369 — a close already queued counts as told: the send half writes it.
pub(crate) fn close_queued<T>(sent: Result<(), tokio::sync::mpsc::error::TrySendError<T>>) -> bool {
    !matches!(sent, Err(tokio::sync::mpsc::error::TrySendError::Closed(_)))
}

/// KT-2369 — after our close frame, what the peer still sends is read until
/// its own close, this long and this much at most: a socket dropped with
/// frames unread is reset, and the reset can erase our close before the peer
/// reads it.
pub(crate) async fn linger_after_close<S, T, E>(receiver: &mut S)
where
    S: futures::Stream<Item = Result<T, E>> + Unpin,
    T: LingerFrame,
{
    let drain = async {
        let mut read = 0usize;
        while let Some(Ok(frame)) = receiver.next().await {
            let Some(size) = frame.lingering_size() else {
                break;
            };
            read = read.saturating_add(size);
            if read > CLOSE_LINGER_BYTES {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(CLOSE_LINGER, drain).await;
}

/// KT-2369 — a frame read while lingering: its size, None for the peer's close.
pub(crate) trait LingerFrame {
    fn lingering_size(&self) -> Option<usize>;
}

impl LingerFrame for Message {
    fn lingering_size(&self) -> Option<usize> {
        match self {
            Message::Close(_) => None,
            Message::Text(text) => Some(text.as_str().len()),
            Message::Binary(bytes) | Message::Ping(bytes) | Message::Pong(bytes) => {
                Some(bytes.len())
            }
        }
    }
}

impl LingerFrame for tokio_tungstenite::tungstenite::Message {
    fn lingering_size(&self) -> Option<usize> {
        (!self.is_close()).then_some(self.len())
    }
}

/// KT-2369 — the answers queued for a socket go out before its close frame.
async fn close_after_answers<S>(
    ws_sender: &mut S,
    direct_rx: &mut tokio::sync::mpsc::Receiver<WsMessage>,
    code: u16,
    reason: &'static str,
) where
    S: futures::Sink<Message> + Unpin,
{
    while let Ok(answer) = direct_rx.try_recv() {
        let Ok(json) = serde_json::to_string(&answer) else {
            continue;
        };
        if ws_sender.send(Message::Text(json.into())).await.is_err() {
            return;
        }
    }
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    let _ = ws_sender.send(Message::Close(Some(frame))).await;
}

/// Decide a connection's Presence: only the frontend presents itself this way,
/// with the empty code, on a connection already trusted as the frontend at
/// upgrade. A peer proves its pairing through the handshake (KT-2369).
pub(crate) fn admit_presence(
    invite_code: &str,
    peer_ip: IpAddr,
    is_local: bool,
) -> Option<Admission> {
    if should_reject_empty_invite(invite_code, is_local) {
        tracing::warn!("WS: rejecting empty invite_code from non-frontend client {peer_ip}");
        rate_limit::charge(peer_ip);
        return None;
    }
    invite_code.is_empty().then_some(Admission::Frontend)
}

/// Insert a remote chat message into the local discussion.
/// If no discussion exists for this shared_id, the message is silently dropped
/// (the DiscussionInvite should have created it first).
///
/// Returns `true` when a NEW message was inserted (caller should re-broadcast
/// it to the local frontend), `false` for a duplicate or a drop (caller must
/// NOT re-broadcast — re-broadcasting a frame already applied is what bounces
/// it back out to peers and loops, producing duplicate notifications).
#[allow(clippy::too_many_arguments)]
fn handle_incoming_chat_message(
    conn: &rusqlite::Connection,
    shared_discussion_id: &str,
    message_id: &str,
    from_pseudo: &str,
    from_avatar_email: Option<&str>,
    content: &str,
    timestamp: i64,
    role: crate::models::MessageRole,
    channel: crate::models::MessageChannel,
    agent_type: Option<crate::models::AgentType>,
    targets: Vec<crate::models::MessageTarget>,
    reply_to_message_id: Option<&str>,
    origin_contact_id: &str,
) -> anyhow::Result<bool> {
    // Find local discussion by shared_id
    let Some(disc_id) =
        crate::db::discussions::find_discussion_by_shared_id(conn, shared_discussion_id)?
    else {
        tracing::warn!(
            "WS: ChatMessage for unknown shared_id {}, dropping",
            shared_discussion_id
        );
        return Ok(false);
    };

    // KT-2369 — a peer's id names a new message: never one this side holds or
    // deleted (idempotent for a duplicate), never one of Kronn's own ids.
    if !peer_message_id_valid(message_id) {
        tracing::warn!(
            "WS: refusing a peer message id of {} bytes",
            message_id.len()
        );
        return Ok(false);
    }
    if crate::db::discussions::message_id_known(conn, message_id)? {
        return Ok(false);
    }
    // KT-2353 — `kronn-` ids name the cards Kronn posts itself: a peer never does.
    if message_id.starts_with("kronn-") {
        tracing::warn!(message_id, "WS: ChatMessage with a reserved id, dropping");
        return Ok(false);
    }

    let ts = chrono::DateTime::from_timestamp_millis(timestamp).unwrap_or_else(Utc::now);
    // role + agent_type come from the wire (F2): a federated AGENT reply lands
    // as an Agent message carrying its CLI name, not a generic User. Frames
    // from an older peer carry no fields → serde defaults (User / None), i.e.
    // the historical behaviour.
    // KT-2369 — but a peer never writes a system notice here, and its agent's
    // name is kept only when it cannot pass for this discussion's own agent.
    let role = match role {
        crate::models::MessageRole::System => crate::models::MessageRole::User,
        other => other,
    };
    let local_agent = conn
        .query_row(
            "SELECT agent FROM discussions WHERE id = ?1",
            rusqlite::params![disc_id],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|agent| crate::db::discussions::parse_agent_type(&agent).ok());
    let agent_type = agent_type.filter(|agent| {
        role == crate::models::MessageRole::Agent && Some(agent) != local_agent.as_ref()
    });
    let reply_to_message_id = reply_to_message_id.and_then(|target_id| {
        let target_exists = conn
            .query_row(
                "SELECT COUNT(*) > 0
                 FROM messages
                 WHERE id = ?1 AND discussion_id = ?2",
                rusqlite::params![target_id, disc_id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false);
        if target_exists {
            Some(target_id.to_string())
        } else {
            tracing::warn!(
                "WS: reply target {} is unavailable in shared disc {}, preserving message without relation",
                target_id,
                shared_discussion_id
            );
            None
        }
    });
    let msg = crate::models::DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: message_id.to_string(),
        role,
        channel,
        content: content.to_string(),
        agent_type,
        timestamp: ts,
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: Some(from_pseudo.to_string()),
        author_avatar_email: from_avatar_email.map(|s| s.to_string()),
        source_msg_id: None,
        duration_ms: None,
        target_agent: targets.first().map(|target| target.agent_type.clone()),
        reply_to_message_id,
    };

    crate::db::discussions::insert_peer_message(conn, &disc_id, &msg)?;
    crate::db::discussions::replace_message_targets(conn, message_id, &targets)?;
    // KT-2369 — only the contact that delivered it may revise it.
    crate::db::discussions::set_message_origin(conn, message_id, origin_contact_id)?;
    tracing::info!(
        "WS: inserted remote message from {} in shared disc {}",
        from_pseudo,
        shared_discussion_id
    );
    Ok(true)
}

/// KT-2369 — the ids a peer may give its messages: the shapes Kronn makes
/// (UUIDs, `step-…`, `orch-…:…`), bounded, plain characters, never Kronn's
/// reserved `kronn-` prefix.
pub(crate) fn peer_message_id_valid(message_id: &str) -> bool {
    (1..=128).contains(&message_id.len())
        && message_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
        && !message_id.to_ascii_lowercase().starts_with("kronn-")
}

/// Create a local discussion from a remote invitation.
///
/// Returns `true` when a NEW local copy was created (caller should re-broadcast
/// so the frontend refreshes + toasts), `false` when the shared disc is already
/// known (caller must NOT re-broadcast — avoids duplicate toasts and a relay
/// loop between two instances).
fn handle_discussion_invite(
    conn: &rusqlite::Connection,
    shared_discussion_id: &str,
    title: &str,
    from_pseudo: &str,
    inviter_contact_id: &str,
    settings: &crate::db::discussions::MirrorSettings,
) -> anyhow::Result<bool> {
    // Check if we already have this shared discussion — if so, NOT new, don't
    // re-broadcast (loop guard). Otherwise create the mirror via the shared
    // helper so this path and the HTTP `claim-by-token` join path converge on
    // an identical local representation (same title format, same defaults).
    if let Some(known) =
        crate::db::discussions::find_discussion_by_shared_id(conn, shared_discussion_id)?
    {
        tracing::debug!(
            "WS: DiscussionInvite for already-known shared_id {} ({})",
            shared_discussion_id,
            known
        );
        // KT-2370 — a copy whose host this side deleted is never given back by
        // the host's word: this side gives it back, with its code.
        // Only a new invitation from the recorded host can reopen its
        // withdrawn copy. Deletion markers and unknown hosts stay untouched.
        if crate::db::discussions::shared_host(conn, &known)?.as_deref() == Some(inviter_contact_id)
            && crate::db::discussions::get_discussion(conn, &known)?
                .is_some_and(|d| d.shared_with.is_empty())
        {
            crate::db::discussions::update_discussion_sharing(
                conn,
                &known,
                shared_discussion_id,
                &[inviter_contact_id.to_owned()],
            )?;
            return Ok(true);
        }
        return Ok(false);
    }

    crate::db::discussions::ensure_mirror_with_host(
        conn,
        shared_discussion_id,
        title,
        from_pseudo,
        inviter_contact_id,
        false,
        settings,
    )?;
    tracing::info!(
        "WS: created shared discussion '{}' from invite by {}",
        title,
        from_pseudo
    );
    Ok(true)
}

/// The peer a relayable frame comes from, authorized again at each write. It
/// is always a contact id: the id was settled by the pairing secret (inbound) or
/// by dialling the contact (outbound), never by a public invite code.
#[derive(Debug, Clone)]
pub enum PeerAuth {
    ContactId(String),
}

impl PeerAuth {
    /// The id of the accepted contact behind this peer, or None once it is
    /// no longer accepted.
    pub(crate) fn accepted_contact_id(
        &self,
        conn: &rusqlite::Connection,
    ) -> anyhow::Result<Option<String>> {
        match self {
            Self::ContactId(id) => {
                Ok(crate::db::contacts::contact_id_is_accepted(conn, id)?.then(|| id.clone()))
            }
        }
    }

    /// Still an accepted contact (P2P being on is checked by the callers).
    pub fn authorized(&self, conn: &rusqlite::Connection) -> anyhow::Result<bool> {
        Ok(self.accepted_contact_id(conn)?.is_some())
    }

    /// None once the peer is no longer accepted; otherwise whether it is a
    /// member of the shared discussion `shared_id`.
    pub fn membership(
        &self,
        conn: &rusqlite::Connection,
        shared_id: &str,
    ) -> anyhow::Result<Option<bool>> {
        let Some(contact_id) = self.accepted_contact_id(conn)? else {
            return Ok(None);
        };
        let member = crate::db::discussions::shared_member(conn, shared_id, &contact_id)?;
        if !member {
            tracing::warn!(
                "federation: contact {contact_id} is not a member of shared discussion {shared_id}"
            );
        }
        Ok(Some(member))
    }

    /// `membership` with P2P on; None when P2P is off or the DB fails.
    pub(crate) async fn check_member(&self, state: &AppState, shared_id: &str) -> Option<bool> {
        if !state.p2p.enabled() {
            return None;
        }
        let (peer, sid, gate) = (self.clone(), shared_id.to_owned(), state.p2p.clone());
        let member = state
            .db
            .with_conn(move |conn| {
                let on = gate.read();
                if !*on {
                    return Ok(None);
                }
                peer.membership(conn, &sid)
            })
            .await
            .ok()
            .flatten();
        if !state.p2p.enabled() {
            return None;
        }
        member
    }

    /// Whether `msg` may go to this peer: None to close the connection.
    pub async fn may_receive(&self, state: &AppState, msg: &WsMessage) -> Option<bool> {
        // A withdrawal goes solely to the previous member. Re-check the
        // membership in case another grant overtook this queued event.
        if let WsMessage::ShareWithdrawn {
            shared_discussion_id,
            target_contact,
        } = msg
        {
            let Self::ContactId(id) = self;
            if target_contact.as_ref() != Some(id) {
                return Some(false);
            }
            return self
                .check_member(state, shared_discussion_id)
                .await
                .map(|member| !member);
        }
        match relay_shared_id(msg) {
            Some(shared_id) => self.check_member(state, shared_id).await,
            None => Some(false),
        }
    }

    /// P2P on and still an accepted contact (DB errors deny).
    pub async fn check(&self, state: &AppState) -> bool {
        if !state.p2p.enabled() {
            return false;
        }
        let (peer, gate) = (self.clone(), state.p2p.clone());
        let authorized = state
            .db
            .with_conn(move |conn| {
                let on = gate.read();
                Ok(*on && peer.authorized(conn)?)
            })
            .await
            .unwrap_or(false);
        // The DB may have been busy while P2P was turned off.
        authorized && state.p2p.enabled()
    }
}

/// The shared discussion a relayable frame belongs to.
pub(crate) fn relay_shared_id(msg: &WsMessage) -> Option<&str> {
    match msg {
        WsMessage::ChatMessage {
            shared_discussion_id,
            ..
        }
        | WsMessage::MessageRevised {
            shared_discussion_id,
            ..
        }
        | WsMessage::DiscussionInvite {
            shared_discussion_id,
            ..
        }
        | WsMessage::DiscSyncRequest {
            shared_discussion_id,
            ..
        }
        | WsMessage::FileAttached {
            shared_discussion_id,
            ..
        } => Some(shared_discussion_id),
        _ => None,
    }
}

/// What to do with an ingested relayable frame.
#[derive(Debug, Clone)]
pub enum Ingest {
    /// New: broadcast this frame on the local bus. KT-2369 — built from what
    /// was stored here, never the frame the peer sent: the screen and the
    /// other members see what a reload shows.
    Broadcast(Box<WsMessage>),
    /// Duplicate, dropped or consumed: do not broadcast.
    Skip,
    /// The peer lost its authorization: close the connection.
    Revoked,
    /// KT-2369 — a chat message from a peer that is not a member of that
    /// discussion here, or that this side could not save (KT-2409): answered
    /// with `DeliveryRefused` and the reason, so its author knows.
    Refused(crate::models::DeliveryRefusal),
}

/// Persist an inbound peer frame (chat message / discussion invite) and report
/// whether it was **new** — i.e. whether the caller should re-broadcast it onto
/// the local bus so the frontend updates.
///
/// Returning `false` for duplicates is the single guard that breaks the
/// cross-connection relay loop: between two instances there are two directional
/// sockets, so a per-connection echo guard can't stop a frame bouncing
/// A→B→A→B…; gating the re-broadcast on novelty (the DB already has this
/// message_id / shared_id) stops it dead while still delivering the first copy.
/// Shared by the inbound `handle_socket` and the outbound `ws_client` receive
/// halves so a frame is persisted exactly once regardless of which socket it
/// arrives on.
pub async fn ingest_relayable_frame(state: &AppState, msg: &WsMessage, peer: &PeerAuth) -> Ingest {
    let refused = std::sync::OnceLock::new();
    match ingest_authorized(state, msg, peer, &refused).await {
        Some(Some(frame)) => Ingest::Broadcast(Box::new(frame)),
        Some(None) => refused.get().copied().map_or(Ingest::Skip, Ingest::Refused),
        None => Ingest::Revoked,
    }
}

impl PartialEq for Ingest {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Ingest::Broadcast(a), Ingest::Broadcast(b)) => {
                serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
            }
            (Ingest::Refused(a), Ingest::Refused(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

/// A peer message's room and id as a log repeats them: only those an answer
/// would (`delivery_refusal`).
fn logged_ids<'a>(room: &'a str, message_id: &'a str) -> (Option<&'a str>, Option<&'a str>) {
    (
        (room.len() <= MAX_ECHOED_ID).then_some(room),
        peer_message_id_valid(message_id).then_some(message_id),
    )
}

/// The SQLite code of `error`: neither the message nor an error containing its
/// text belongs in logs.
pub(crate) fn sqlite_code(error: &anyhow::Error) -> Option<rusqlite::ErrorCode> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<rusqlite::Error>())
        .and_then(rusqlite::Error::sqlite_error_code)
}

/// KT-2369 — the name a message `origin` delivered is shown under: its own name
/// for its own messages. What the host of a copy relays for another member is
/// always marked as relayed, under this side's name for that author when it is
/// a contact, else under the host's word. A member of a room hosted here
/// speaks only for itself.
fn relayed_author_name(
    conn: &rusqlite::Connection,
    shared_discussion_id: &str,
    origin: &str,
    (origin_code, origin_pseudo): (&str, &str),
    relayed: Option<(&str, &str)>,
    ui_language: &str,
) -> anyhow::Result<String> {
    let Some((claimed_code, claimed_pseudo)) = relayed.filter(|(code, _)| *code != origin_code)
    else {
        return Ok(origin_pseudo.to_owned());
    };
    let host =
        match crate::db::discussions::find_discussion_by_shared_id(conn, shared_discussion_id)? {
            Some(disc) => crate::db::discussions::shared_host(conn, &disc)?,
            None => None,
        };
    if host.as_deref() != Some(origin) {
        return Ok(origin_pseudo.to_owned());
    }
    let known = match claimed_code {
        "" => None,
        code => crate::db::contacts::find_contact_by_invite_code(conn, code)?,
    };
    // A request or a refused entry came from someone else's code: not a contact.
    let author = match known {
        Some(author)
            if !matches!(
                author.status.as_str(),
                crate::db::contacts::STATUS_REQUESTED | "refused"
            ) =>
        {
            author.pseudo
        }
        _ => claimed_pseudo.to_owned(),
    };
    // Codes are public: the host may name any of our contacts, so never unmarked.
    Ok(crate::db::discussions::relayed_author(
        ui_language,
        &author,
        origin_pseudo,
    ))
}

/// KT-2369 — the chat frame re-broadcast for a peer's message, built from the
/// row stored here and the contact as stored here.
fn stored_chat_frame(
    conn: &rusqlite::Connection,
    shared_discussion_id: &str,
    message_id: &str,
    from_invite_code: &str,
    targets: Vec<crate::models::MessageTarget>,
) -> anyhow::Result<Option<WsMessage>> {
    let Some(stored) = crate::db::discussions::stored_message(conn, message_id)? else {
        return Ok(None);
    };
    Ok(Some(WsMessage::ChatMessage {
        shared_discussion_id: shared_discussion_id.to_owned(),
        message_id: message_id.to_owned(),
        from_pseudo: stored.author_pseudo.unwrap_or_default(),
        from_avatar_email: stored.author_avatar_email,
        from_invite_code: from_invite_code.to_owned(),
        content: stored.content,
        timestamp: stored.timestamp_ms,
        role: stored.role,
        channel: stored.channel,
        agent_type: stored.agent_type,
        target_agents: vec![],
        targets,
        reply_to_message_id: stored.reply_to_message_id,
        relayed_author_code: Some(from_invite_code.to_owned()),
    }))
}

/// `None` when the peer is no longer authorized; `Some(None)` when nothing is
/// to be broadcast; otherwise the frame to broadcast. Each write checks the
/// peer inside the same DB call, so a revocation cannot slip between the two.
async fn ingest_authorized(
    state: &AppState,
    msg: &WsMessage,
    peer: &PeerAuth,
    refused: &std::sync::OnceLock<crate::models::DeliveryRefusal>,
) -> Option<Option<WsMessage>> {
    if !state.p2p.enabled() {
        return None;
    }
    let peer = peer.clone();
    let gate = state.p2p.clone();
    match msg {
        WsMessage::ChatMessage {
            shared_discussion_id,
            message_id,
            from_pseudo,
            from_avatar_email,
            content,
            timestamp,
            role,
            channel,
            agent_type,
            target_agents,
            targets,
            reply_to_message_id,
            relayed_author_code,
            ..
        } => {
            let resolved_targets = if targets.is_empty() {
                target_agents
                    .iter()
                    .cloned()
                    .map(crate::models::MessageTarget::agent)
                    .collect()
            } else {
                targets.clone()
            };
            let (sid, mid, avatar, text, ts, r, channel, at, targets, reply_to) = (
                shared_discussion_id.clone(),
                message_id.clone(),
                from_avatar_email.clone(),
                content.clone(),
                *timestamp,
                role.clone(),
                *channel,
                agent_type.clone(),
                resolved_targets,
                reply_to_message_id.clone(),
            );
            let relayed = relayed_author_code
                .clone()
                .map(|code| (code, from_pseudo.clone()));
            let ui_language = state.config.read().await.ui_language.clone();
            let PeerAuth::ContactId(sender) = &peer;
            let sender = sender.clone();
            let (room, id) = logged_ids(shared_discussion_id, message_id);
            let written = state
                .db
                .with_conn(move |conn| {
                    // Held through the write: P2P cannot turn off mid-way.
                    let on = gate.read();
                    if !*on {
                        return Ok(None);
                    }
                    match peer.membership(conn, &sid)? {
                        None => return Ok(None),
                        Some(false) => return Ok(Some(None)),
                        Some(true) => {}
                    }
                    let PeerAuth::ContactId(origin) = &peer;
                    // KT-2369 — shown under the name stored for the contact
                    // that delivered it, never the one the frame claims.
                    let (pseudo, code) = crate::db::contacts::get_contact(conn, origin)?
                        .map(|contact| (contact.pseudo, contact.invite_code))
                        .unwrap_or_default();
                    let pseudo = relayed_author_name(
                        conn,
                        &sid,
                        origin,
                        (&code, &pseudo),
                        relayed
                            .as_ref()
                            .map(|(code, name)| (code.as_str(), name.as_str())),
                        &ui_language,
                    )?;
                    // KT-2409 — only the write is answered as not stored: an
                    // error before it closes the socket, like a revocation.
                    let write = || -> anyhow::Result<Option<WsMessage>> {
                        let tx = conn.unchecked_transaction()?;
                        let new = handle_incoming_chat_message(
                            &tx,
                            &sid,
                            &mid,
                            &pseudo,
                            avatar.as_deref(),
                            &text,
                            ts,
                            r,
                            channel,
                            at,
                            targets.clone(),
                            reply_to.as_deref(),
                            origin,
                        )?;
                        if !new {
                            return Ok(None);
                        }
                        let frame = stored_chat_frame(&tx, &sid, &mid, &code, targets)?;
                        tx.commit()?;
                        Ok(frame)
                    };
                    Ok(Some(Some(write())))
                })
                .await;
            let written = match written {
                Ok(written) => written?,
                Err(error) => {
                    // The check failed, not the sender: the socket closes, and
                    // the next link asks again for what this side missed.
                    tracing::warn!(room = ?room, message_id = ?id,
                        code = ?sqlite_code(&error), "Could not check a peer message's sender");
                    state.peer_links.owe_catch_up(&sender, *timestamp);
                    return None;
                }
            };
            let written = match written {
                None => Err(crate::models::DeliveryRefusal::NotMember),
                Some(Ok(frame)) => Ok(frame),
                Some(Err(error)) => {
                    tracing::warn!(room = ?room, message_id = ?id,
                        code = ?sqlite_code(&error), "Could not store peer message");
                    Err(crate::models::DeliveryRefusal::NotStored)
                }
            };
            match written {
                Ok(frame) => Some(frame),
                Err(reason) => {
                    let _ = refused.set(reason);
                    Some(None)
                }
            }
        }
        WsMessage::MessageRevised {
            shared_discussion_id,
            event_id,
            target_message_id,
            previous_content_hash,
            expected_revision,
            revision,
            content,
            target_agent,
            target_agents,
            targets,
            idempotency_key,
            ..
        } => {
            let sid = shared_discussion_id.clone();
            let eid = event_id.clone();
            let mid = target_message_id.clone();
            let previous_hash = previous_content_hash.clone();
            let expected = expected_revision.clone();
            let revision_value = revision.clone();
            let revised_content = content.clone();
            let agent = target_agent.clone();
            let targets = if !targets.is_empty() {
                targets.clone()
            } else if target_agents.is_empty() {
                target_agent
                    .iter()
                    .cloned()
                    .map(crate::models::MessageTarget::agent)
                    .collect()
            } else {
                target_agents
                    .iter()
                    .cloned()
                    .map(crate::models::MessageTarget::agent)
                    .collect()
            };
            let key = idempotency_key.clone();
            state
                .db
                .with_conn(move |conn| {
                    // Held through the write: P2P cannot turn off mid-way.
                    let on = gate.read();
                    if !*on {
                        return Ok(None);
                    }
                    match peer.membership(conn, &sid)? {
                        None => return Ok(None),
                        Some(false) => return Ok(Some(None)),
                        Some(true) => {}
                    }
                    let Some(discussion_id) =
                        crate::db::discussions::find_discussion_by_shared_id(conn, &sid)?
                    else {
                        return Ok(Some(None));
                    };
                    // KT-2369 — a peer revises only the messages it delivered,
                    // never one written here (a revision also drops the replies
                    // that follow it).
                    let PeerAuth::ContactId(contact_id) = &peer;
                    let origin =
                        crate::db::discussions::message_origin(conn, &discussion_id, &mid)?;
                    if origin.flatten().as_deref() != Some(contact_id.as_str()) {
                        tracing::warn!(
                            "federation: contact {contact_id} may not revise message {mid} of shared discussion {sid}"
                        );
                        return Ok(Some(None));
                    }
                    let revised_id = mid.clone();
                    let created_at = chrono::DateTime::parse_from_rfc3339(&revision_value)
                        .map(|value| value.with_timezone(&Utc))
                        .unwrap_or_else(|_| Utc::now());
                    let applied = crate::db::discussions::apply_remote_message_revision_with_targets(
                        conn,
                        &crate::models::MessageRevisionEvent {
                            id: eid,
                            discussion_id,
                            target_message_id: mid,
                            previous_content_hash: previous_hash,
                            expected_revision: expected,
                            revision: revision_value,
                            content: revised_content,
                            target_agent: agent,
                            idempotency_key: key,
                            sort_order: 0,
                            dispatch_job_id: None,
                            created_at,
                        },
                        &targets,
                        contact_id,
                    )?;
                    if !applied {
                        return Ok(Some(None));
                    }
                    // KT-2369 — re-broadcast as stored here, under the contact
                    // as stored here.
                    let (pseudo, code) = crate::db::contacts::get_contact(conn, contact_id)?
                        .map(|contact| (contact.pseudo, contact.invite_code))
                        .unwrap_or_default();
                    let stored = crate::db::discussions::stored_message(conn, &revised_id)?
                        .map(|message| message.content)
                        .unwrap_or_default();
                    Ok(Some(Some((pseudo, code, stored))))
                })
                .await
                .unwrap_or(Some(None))
                .map(|revised| {
                    revised.map(|(pseudo, code, stored)| {
                        let mut frame = msg.clone();
                        if let WsMessage::MessageRevised {
                            from_pseudo,
                            from_invite_code,
                            content,
                            ..
                        } = &mut frame
                        {
                            *from_pseudo = pseudo;
                            *from_invite_code = code;
                            *content = stored;
                        }
                        frame
                    })
                })
        }
        WsMessage::DiscussionInvite {
            shared_discussion_id,
            title,
            ..
        } => {
            let (sid, t) = (shared_discussion_id.clone(), title.clone());
            let settings = crate::db::discussions::MirrorSettings::of(&*state.config.read().await);
            state
                .db
                .with_conn(move |conn| {
                    // Any accepted contact may invite: the mirror records it
                    // as the host, its only member.
                    // Held through the write: P2P cannot turn off mid-way.
                    let on = gate.read();
                    if !*on {
                        return Ok(None);
                    }
                    let Some(inviter) = peer.accepted_contact_id(conn)? else {
                        return Ok(None);
                    };
                    // KT-2369 — the sharer as stored here, never as the frame names it.
                    let (pseudo, code) = crate::db::contacts::get_contact(conn, &inviter)?
                        .map(|contact| (contact.pseudo, contact.invite_code))
                        .unwrap_or_default();
                    if !handle_discussion_invite(conn, &sid, &t, &pseudo, &inviter, &settings)? {
                        return Ok(Some(None));
                    }
                    // KT-2369 — announced on as stored here: the capped title,
                    // the sharer as this side knows it.
                    Ok(Some(Some(WsMessage::DiscussionInvite {
                        shared_discussion_id: sid,
                        title: crate::db::discussions::peer_text(
                            &t,
                            crate::db::discussions::MIRROR_TITLE_MAX_CHARS,
                        ),
                        from_pseudo: pseudo,
                        from_invite_code: code,
                    })))
                })
                .await
                .unwrap_or(Some(None))
        }
        WsMessage::ShareWithdrawn {
            shared_discussion_id,
            ..
        } => {
            let sid = shared_discussion_id.clone();
            state
                .db
                .with_conn(move |conn| {
                    let on = gate.read();
                    if !*on {
                        return Ok(None);
                    }
                    let Some(host) = peer.accepted_contact_id(conn)? else {
                        return Ok(None);
                    };
                    let Some(id) =
                        crate::db::discussions::find_discussion_by_shared_id(conn, &sid)?
                    else {
                        return Ok(Some(None));
                    };
                    // A contact can only withdraw the mirror it hosts. Preserve
                    // the host and the transcript, dropping just its membership.
                    if crate::db::discussions::shared_host(conn, &id)?.as_ref() != Some(&host)
                        || !crate::db::discussions::shared_member(conn, &sid, &host)?
                    {
                        return Ok(Some(None));
                    }
                    crate::db::discussions::update_discussion_sharing(conn, &id, &sid, &[])?;
                    Ok(Some(Some(WsMessage::ShareWithdrawn {
                        shared_discussion_id: sid,
                        target_contact: None,
                    })))
                })
                .await
                .unwrap_or(Some(None))
        }
        WsMessage::DiscSyncRequest {
            shared_discussion_id,
            since_timestamp,
        } => {
            // Answer with the missing messages (broadcast → relayed back to the
            // requester). The request itself is NEVER re-broadcast (return
            // false) — it is consumed here, so it can't bounce between peers.
            match peer.check_member(state, shared_discussion_id).await {
                None => return None,
                Some(false) => {
                    // Same direct response for an unknown or no-longer-shared id.
                    let _ = refused.set(crate::models::DeliveryRefusal::NotMember);
                    return Some(None);
                }
                Some(true) => {}
            }
            // Membership-only probe: skip reading and replaying the transcript.
            if *since_timestamp == i64::MAX {
                return Some(None);
            }
            crate::api::federation::respond_to_sync_request(
                state,
                shared_discussion_id,
                *since_timestamp,
            )
            .await;
            Some(None)
        }
        WsMessage::FileAttached {
            shared_discussion_id,
            message_id,
            file_id,
            filename,
            mime_type,
            size,
            from_invite_code,
            ..
        } => {
            let host_peer = peer.clone();
            // Already have this file? Do nothing. This is the idempotency guard
            // AND it breaks the pending/ready re-broadcast ping-pong: the origin
            // peer (which holds the file) receives our local emits below, finds
            // the file present, and stops — so the frames don't bounce.
            let exists = {
                let (fid, sid, mid) = (
                    file_id.clone(),
                    shared_discussion_id.clone(),
                    message_id.clone(),
                );
                state
                    .db
                    .with_conn(move |conn| {
                        let on = gate.read();
                        if !*on {
                            return Ok(None);
                        }
                        match peer.membership(conn, &sid)? {
                            None => return Ok(None),
                            // Not a member: handled like a file already held.
                            Some(false) => return Ok(Some(true)),
                            Some(true) => {}
                        }
                        // A message of that same discussion, delivered by this contact.
                        let PeerAuth::ContactId(sender) = &peer;
                        let may_attach =
                            match crate::db::discussions::find_discussion_by_shared_id(conn, &sid)? {
                                Some(did) => {
                                    crate::db::discussions::peer_may_attach(conn, &did, &mid, sender)?
                                }
                                None => false,
                            };
                        if !may_attach {
                            tracing::warn!("F8: FileAttached names a message of shared discussion {sid} its sender did not deliver");
                            return Ok(Some(true));
                        }
                        crate::db::discussions::context_file_exists(conn, &fid)
                            .map(Some)
                            .map_err(|e| anyhow::anyhow!(e))
                    })
                    .await
                    .unwrap_or(Some(true))
            };
            match exists {
                None => return None,
                Some(true) => return Some(None),
                Some(false) => {}
            }

            // F15+ — announce the incoming file to the LOCAL UI immediately
            // (pending:true) so it shows a "downloading…" placeholder before the
            // binary lands. fetch_and_store_attachment emits pending:false once
            // stored.
            let _ = state.ws_broadcast.send(WsMessage::FileAttached {
                shared_discussion_id: shared_discussion_id.clone(),
                message_id: message_id.clone(),
                file_id: file_id.clone(),
                filename: filename.clone(),
                mime_type: mime_type.clone(),
                size: *size,
                from_invite_code: from_invite_code.clone(),
                pending: true,
            });

            // Fetch the binary in the background — a network round-trip we must
            // NOT block the recv loop on.
            let st = state.clone();
            // The host is the peer this frame arrived from, already authenticated
            // by its pairing secret: the public `from_invite_code` it carries
            // never picks which contact we download from.
            let (sid, mid, fid, fname, mime, host) = (
                shared_discussion_id.clone(),
                message_id.clone(),
                file_id.clone(),
                filename.clone(),
                mime_type.clone(),
                host_peer,
            );
            let sz = *size;
            // Turning P2P off cancels the transfer.
            tokio::spawn(async move {
                tokio::select! {
                    _ = crate::api::federation::fetch_and_store_attachment(
                        &st, &sid, &mid, &fid, &fname, &mime, sz, &host,
                    ) => {}
                    _ = crate::api::federation::until_p2p_off(&st) => {
                        tracing::info!("F8: P2P turned off, attachment {fid} transfer cancelled");
                    }
                }
            });
            Some(None)
        }
        _ => Some(None),
    }
}

/// Record an incoming contact request (`requested`) from an unknown invite
/// code, unless the code is malformed or the request quota is full.
async fn record_contact_request(state: &AppState, invite_code: &str, peer_ip: IpAddr) {
    let Some((pseudo, kronn_url)) = crate::db::contacts::parse_invite_code(invite_code) else {
        tracing::warn!("WS: rejected invalid invite code from {peer_ip}");
        return;
    };
    let now = Utc::now();
    let contact = crate::models::Contact {
        id: uuid::Uuid::new_v4().to_string(),
        pseudo,
        avatar_email: None,
        kronn_url,
        invite_code: invite_code.trim().to_string(),
        status: crate::db::contacts::STATUS_REQUESTED.into(),
        created_at: now,
        updated_at: now,
    };
    let pseudo = contact.pseudo.clone();
    let gate = state.p2p.clone();
    match state
        .db
        .with_conn(move |conn| {
            let on = gate.read();
            if !*on {
                return Ok(false);
            }
            crate::db::contacts::insert_contact_request(conn, &contact)
        })
        .await
    {
        Ok(true) => tracing::info!("WS: recorded a contact request from {pseudo} ({peer_ip})"),
        Ok(false) => {
            tracing::warn!("WS: contact request quota full, dropping {pseudo} ({peer_ip})")
        }
        Err(error) => tracing::warn!("WS: could not record a contact request: {error}"),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod handshake_tests {
    use super::*;

    #[test]
    fn ping_is_heartbeat_pre_presence() {
        let m = WsMessage::Ping { timestamp: 1 };
        assert_eq!(classify_pre_presence(&m), PrePresenceAction::Heartbeat);
    }

    #[test]
    fn presence_is_presence_pre_presence() {
        let m = WsMessage::Presence {
            from_pseudo: "x".into(),
            from_invite_code: "".into(),
            from_secret: Default::default(),
            online: true,
        };
        assert_eq!(classify_pre_presence(&m), PrePresenceAction::Presence);
    }

    #[test]
    fn pong_is_dropped_pre_presence() {
        // Pong is a server-→-client frame; if a client sends one,
        // either bug or noise — drop, don't verify.
        let m = WsMessage::Pong { timestamp: 1 };
        assert_eq!(classify_pre_presence(&m), PrePresenceAction::Drop);
    }

    #[test]
    fn chat_message_is_dropped_pre_presence() {
        // Pre-0.7.2 this would have closed the channel. Now drop
        // silently and wait for Presence — fixes TD-20260504.
        let m = WsMessage::ChatMessage {
            shared_discussion_id: "d".into(),
            message_id: "m".into(),
            from_pseudo: "p".into(),
            from_avatar_email: None,
            from_invite_code: "i".into(),
            content: "hello".into(),
            timestamp: 1,
            role: crate::models::MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            agent_type: None,
            target_agents: vec![],
            targets: vec![],
            reply_to_message_id: None,
            relayed_author_code: None,
        };
        assert_eq!(classify_pre_presence(&m), PrePresenceAction::Drop);
    }

    #[test]
    fn invite_is_dropped_pre_presence() {
        let m = WsMessage::DiscussionInvite {
            shared_discussion_id: "d".into(),
            title: "t".into(),
            from_pseudo: "p".into(),
            from_invite_code: "i".into(),
        };
        assert_eq!(classify_pre_presence(&m), PrePresenceAction::Drop);
    }

    // ─── Empty-invite-code rejection (security regression test) ───────────
    //
    // Pre-fix, a remote peer could bypass the contact lookup + rate-limit
    // gate by sending `Presence { from_invite_code: "" }` — the empty
    // shortcut was meant ONLY for the loopback-frontend connection but
    // had no `is_local` guard, leaving the channel verified=true and
    // open for `ChatMessage` / `DiscussionInvite` injection into local
    // shared discussions.

    #[test]
    fn empty_invite_from_loopback_is_accepted() {
        // The local frontend connects on 127.0.0.1 with an empty
        // invite_code — must continue to work.
        assert!(!should_reject_empty_invite("", true));
    }

    #[test]
    fn empty_invite_from_remote_is_rejected() {
        // Non-loopback + empty invite_code = the bypass attempt that
        // pre-fix slipped through.
        assert!(should_reject_empty_invite("", false));
    }

    #[test]
    fn nonempty_invite_is_not_short_circuit_rejected() {
        // The empty-code rejection must not fire for real codes —
        // those go through the normal contact-lookup path, regardless
        // of where the peer connects from.
        assert!(!should_reject_empty_invite("kronn:peer@host:9090", false));
        assert!(!should_reject_empty_invite("kronn:peer@host:9090", true));
    }

    mod resolve_client_ip {
        use super::super::resolve_client_ip;
        use axum::http::{HeaderMap, HeaderName};
        use std::net::{IpAddr, Ipv4Addr};

        const GATEWAY: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 19, 0, 4));
        const PUBLIC: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));

        fn hdr(name: &'static str, val: &str) -> HeaderMap {
            let mut h = HeaderMap::new();
            h.insert(HeaderName::from_static(name), val.parse().unwrap());
            h
        }

        #[test]
        fn docker_gateway_x_real_ip_wins_over_socket() {
            // Behind nginx the socket IP is the gateway; X-Real-IP carries the
            // real client, so the gateway IP is never the one banned.
            let ip = resolve_client_ip(&hdr("x-real-ip", "127.0.0.1"), GATEWAY, true);
            assert_eq!(ip, IpAddr::V4(Ipv4Addr::LOCALHOST));
        }

        #[test]
        fn docker_gateway_x_real_ip_carries_a_lan_peer() {
            let ip = resolve_client_ip(&hdr("x-real-ip", "10.0.0.42"), GATEWAY, true);
            assert_eq!(ip, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 42)));
        }

        #[test]
        fn native_ignores_forged_x_real_ip() {
            let ip = resolve_client_ip(&hdr("x-real-ip", "127.0.0.1"), PUBLIC, false);
            assert_eq!(ip, PUBLIC);
            let ip = resolve_client_ip(&hdr("x-real-ip", "127.0.0.1"), GATEWAY, false);
            assert_eq!(ip, GATEWAY);
        }

        #[test]
        fn docker_ignores_x_real_ip_from_a_public_peer() {
            // A public socket peer is not the gateway: its header is forged.
            let ip = resolve_client_ip(&hdr("x-real-ip", "127.0.0.1"), PUBLIC, true);
            assert_eq!(ip, PUBLIC);
        }

        #[test]
        fn x_forwarded_for_is_never_trusted() {
            let h = hdr("x-forwarded-for", "127.0.0.1, 172.19.0.4");
            assert_eq!(resolve_client_ip(&h, GATEWAY, true), GATEWAY);
            assert_eq!(resolve_client_ip(&h, PUBLIC, false), PUBLIC);
        }

        #[test]
        fn falls_back_to_socket_when_no_proxy_header() {
            assert_eq!(resolve_client_ip(&HeaderMap::new(), GATEWAY, true), GATEWAY);
        }

        #[test]
        fn garbage_header_falls_through_to_socket() {
            let ip = resolve_client_ip(&hdr("x-real-ip", "not-an-ip"), GATEWAY, true);
            assert_eq!(ip, GATEWAY);
        }

        /// KT-2332 round 6 — a proxy that appends instead of overwriting lets
        /// the client add a header: two name no one, so the socket keys.
        #[test]
        fn a_doubled_x_real_ip_falls_through_to_socket() {
            let mut h = hdr("x-real-ip", "10.0.0.42");
            h.append(
                HeaderName::from_static("x-real-ip"),
                "10.0.0.43".parse().unwrap(),
            );
            assert_eq!(resolve_client_ip(&h, GATEWAY, true), GATEWAY);
        }
    }

    mod ws_client_is_local {
        use super::super::{ws_client_is_local, WsTrust};
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        /// `ip` as nginx names it in Docker (loopback publish, nginx's own
        /// socket), or as the socket peer natively.
        fn trust(ip: IpAddr, in_docker: bool, auth_required: bool) -> WsTrust {
            let socket = if in_docker { NGINX } else { ip };
            WsTrust {
                peer_is_local: crate::core::net_expose::caller_is_local(
                    in_docker,
                    true,
                    in_docker.then(|| ip.to_string()).as_deref(),
                    Some(socket),
                ),
                auth_required,
                strict_localhost: false,
                proxy_fronted: false,
                has_valid_token: false,
            }
        }
        const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));
        const BRIDGE: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 18, 0, 1));
        const NGINX: IpAddr = IpAddr::V4(Ipv4Addr::new(172, 18, 0, 3));
        const LOOP: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

        #[test]
        fn native_lan_peer_without_token_is_not_local() {
            assert!(!ws_client_is_local(trust(LAN, false, true)));
            assert!(!ws_client_is_local(trust(LAN, false, false)));
            assert!(!ws_client_is_local(trust(BRIDGE, false, true)));
        }

        #[test]
        fn native_loopback_is_local() {
            assert!(ws_client_is_local(trust(LOOP, false, true)));
            assert!(ws_client_is_local(trust(
                IpAddr::V6(Ipv6Addr::LOCALHOST),
                false,
                false
            )));
        }

        #[test]
        fn behind_a_proxy_on_this_machine_loopback_is_a_stranger_without_a_token() {
            // KT-1596: every proxied peer arrives from loopback; only a token
            // may make it the local frontend, with auth required or not.
            for auth_required in [true, false] {
                let mut t = trust(LOOP, false, auth_required);
                t.proxy_fronted = true;
                assert!(!ws_client_is_local(t), "auth_required={auth_required}");
                t.has_valid_token = true;
                assert!(ws_client_is_local(t), "auth_required={auth_required}");
            }
        }

        #[test]
        fn valid_token_makes_a_lan_peer_local() {
            let mut t = trust(LAN, false, true);
            t.has_valid_token = true;
            assert!(ws_client_is_local(t));
        }

        #[test]
        fn strict_localhost_requires_the_token_even_on_loopback() {
            let mut t = trust(LOOP, false, true);
            t.strict_localhost = true;
            assert!(!ws_client_is_local(t));
            t.has_valid_token = true;
            assert!(ws_client_is_local(t));
        }

        #[test]
        fn docker_auth_on_trusts_only_the_http_local_set() {
            assert!(ws_client_is_local(trust(BRIDGE, true, true)));
            assert!(ws_client_is_local(trust(LOOP, true, true)));
            // Behind a loopback publish a private gateway is the host (Docker
            // Desktop); a public source never is.
            assert!(ws_client_is_local(trust(LAN, true, true)));
            assert!(!ws_client_is_local(trust(
                IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
                true,
                true
            )));
            // Behind a LAN publish the HTTP rule says no, and so does the bus.
            let mut t = trust(BRIDGE, true, true);
            t.peer_is_local = false;
            assert!(!ws_client_is_local(t));
        }

        #[test]
        fn docker_auth_off_keeps_private_sources_local() {
            // Docker Desktop NATs the host browser to a gateway in a varying range.
            assert!(ws_client_is_local(trust(LAN, true, false)));
            assert!(ws_client_is_local(trust(BRIDGE, true, false)));
            assert!(!ws_client_is_local(trust(
                IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
                true,
                false
            )));
        }

        /// KT-2332 round 6 — strict-localhost withdraws the local shortcut
        /// with auth on; with auth off every HTTP read is open anyway, so the
        /// owner's UI keeps its live updates without the token. The token
        /// always qualifies, and a caller the HTTP rule refuses never does.
        #[test]
        fn strict_localhost_applies_to_the_bus_only_with_auth_on() {
            for (ip, in_docker) in [(LOOP, false), (BRIDGE, true)] {
                for auth_required in [true, false] {
                    let mut t = trust(ip, in_docker, auth_required);
                    t.strict_localhost = true;
                    assert_eq!(
                        ws_client_is_local(t),
                        !auth_required,
                        "{ip} docker={in_docker} auth={auth_required}"
                    );
                    t.has_valid_token = true;
                    assert!(ws_client_is_local(t));
                    t.has_valid_token = false;
                    t.peer_is_local = false;
                    assert!(!ws_client_is_local(t));
                }
            }
        }

        /// KT-2332 round 5 — auth off, the bus follows the HTTP rule too: a
        /// caller it refuses is not the frontend, in Docker or natively.
        #[test]
        fn auth_off_admits_only_what_the_http_rule_calls_local() {
            use crate::core::net_expose::caller_is_local;
            for (ip, in_docker) in [(BRIDGE, true), (LAN, true), (LOOP, true), (LOOP, false)] {
                let mut t = trust(ip, in_docker, false);
                t.peer_is_local = false;
                assert!(!ws_client_is_local(t), "{ip} docker={in_docker}");
            }
            // A sibling container, a malformed header behind nginx, a LAN peer
            // under a LAN publish: the HTTP rule refuses each, so does the bus.
            for peer_is_local in [
                caller_is_local(
                    true,
                    true,
                    None,
                    Some(IpAddr::V4(Ipv4Addr::new(172, 18, 0, 5))),
                ),
                caller_is_local(true, true, Some("not-an-ip"), Some(NGINX)),
                caller_is_local(true, false, Some("192.168.1.20"), Some(NGINX)),
            ] {
                let mut t = trust(LOOP, false, false);
                t.peer_is_local = peer_is_local;
                assert!(!ws_client_is_local(t));
            }
            // The owner: loopback natively, the gateway of a loopback publish.
            assert!(ws_client_is_local(trust(LOOP, false, false)));
            assert!(ws_client_is_local(trust(BRIDGE, true, false)));
            assert!(ws_client_is_local(trust(
                IpAddr::V4(Ipv4Addr::new(192, 168, 65, 1)),
                true,
                false
            )));
        }
    }

    mod is_trusted_client_ip {
        use super::super::is_trusted_client_ip;
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
            IpAddr::V4(Ipv4Addr::new(a, b, c, d))
        }

        #[test]
        fn loopback_and_private_are_trusted() {
            assert!(is_trusted_client_ip(v4(127, 0, 0, 1))); // loopback
            assert!(is_trusted_client_ip(v4(172, 19, 0, 4))); // docker bridge (the storm IP)
            assert!(is_trusted_client_ip(v4(172, 17, 0, 1))); // docker default gateway
            assert!(is_trusted_client_ip(v4(10, 0, 0, 5))); // RFC1918 10/8
            assert!(is_trusted_client_ip(v4(192, 168, 1, 50))); // RFC1918 192.168/16
            assert!(is_trusted_client_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
            assert!(is_trusted_client_ip("fd00::1".parse().unwrap())); // IPv6 ULA
        }

        #[test]
        fn public_ips_are_not_trusted() {
            // A real cross-internet peer: must present a valid invite + is ban-eligible.
            assert!(!is_trusted_client_ip(v4(8, 8, 8, 8)));
            assert!(!is_trusted_client_ip(v4(203, 0, 113, 7)));
            assert!(!is_trusted_client_ip(
                "2001:4860:4860::8888".parse().unwrap()
            ));
        }
    }
}

/// Novelty-gating invariants that break the cross-connection relay loop:
/// a relayable frame is re-broadcast (handler returns `true`) only the FIRST
/// time it is applied; any duplicate returns `false` so it is never bounced
/// back out to peers (the bug that produced duplicate invites/notifications).
#[cfg(all(test, feature = "full-tests"))]
mod relay_dedup_tests {
    use super::*;
    use rusqlite::Connection;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&c).unwrap();
        c
    }

    #[test]
    fn discussion_invite_is_new_once_then_duplicate() {
        let c = conn();
        // First invite creates the local copy → new → re-broadcast.
        assert!(handle_discussion_invite(
            &c,
            "shared-1",
            "Title",
            "Romu",
            "contact-romu",
            &crate::db::discussions::MirrorSettings::default()
        )
        .unwrap());
        // Same shared_id again → already known → NOT new → no re-broadcast (loop dies).
        assert!(!handle_discussion_invite(
            &c,
            "shared-1",
            "Title",
            "Romu",
            "contact-romu",
            &crate::db::discussions::MirrorSettings::default()
        )
        .unwrap());
    }

    #[test]
    fn a_mirror_has_its_inviter_as_only_member() {
        let c = conn();
        assert!(handle_discussion_invite(
            &c,
            "shared-m",
            "T",
            "Host",
            "contact-host",
            &crate::db::discussions::MirrorSettings::default()
        )
        .unwrap());
        assert!(crate::db::discussions::shared_member(&c, "shared-m", "contact-host").unwrap());
        // Another contact re-announcing the same share does not join it.
        assert!(!handle_discussion_invite(
            &c,
            "shared-m",
            "T",
            "Bob",
            "contact-bob",
            &crate::db::discussions::MirrorSettings::default()
        )
        .unwrap());
        assert!(!crate::db::discussions::shared_member(&c, "shared-m", "contact-bob").unwrap());
        // Review round 3b (item 4) — an explicit join through a contact binds
        // only that contact's own copy: never another host's copy, never a
        // discussion hosted here.
        let join = |shared_id: &str, host: &str| {
            crate::db::discussions::ensure_mirror_with_host(
                &c,
                shared_id,
                "T",
                "H",
                host,
                true,
                &crate::db::discussions::MirrorSettings::default(),
            )
        };
        let refused = crate::db::discussions::NOT_A_COPY_OF_THIS_HOST;
        assert_eq!(
            join("shared-m", "contact-bob").unwrap_err().to_string(),
            refused
        );
        assert!(!crate::db::discussions::shared_member(&c, "shared-m", "contact-bob").unwrap());
        crate::db::discussions::ensure_mirror_by_shared_id(
            &c,
            "shared-hosted",
            "T",
            "H",
            &crate::db::discussions::MirrorSettings::default(),
        )
        .unwrap();
        assert_eq!(
            join("shared-hosted", "contact-host")
                .unwrap_err()
                .to_string(),
            refused
        );
        assert!(
            !crate::db::discussions::shared_member(&c, "shared-hosted", "contact-host").unwrap(),
            "a discussion hosted here was shared through a join"
        );
        // A copy of that host that lost its member list (migration 323 bound
        // it to its host) gets it back.
        crate::db::discussions::ensure_mirror_by_shared_id(
            &c,
            "shared-old",
            "T",
            "H",
            &crate::db::discussions::MirrorSettings::default(),
        )
        .unwrap();
        c.execute(
            "UPDATE discussions SET shared_host_contact_id = 'contact-host'
             WHERE shared_id = 'shared-old'",
            [],
        )
        .unwrap();
        join("shared-old", "contact-host").unwrap();
        assert!(crate::db::discussions::shared_member(&c, "shared-old", "contact-host").unwrap());
    }

    #[test]
    fn a_peer_never_posts_a_message_under_a_kronn_card_id() {
        let c = conn();
        assert!(handle_discussion_invite(
            &c,
            "shared-k",
            "T",
            "Peer",
            "contact-peer",
            &crate::db::discussions::MirrorSettings::default()
        )
        .unwrap());
        assert!(!handle_incoming_chat_message(
            &c,
            "shared-k",
            "kronn-publish:room:fp",
            "Orchestrateur",
            None,
            "```kronn-publish\n{}\n```",
            0,
            crate::models::MessageRole::User,
            crate::models::MessageChannel::Main,
            None,
            vec![],
            None,
            "contact-peer",
        )
        .unwrap());
        let stored: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = 'kronn-publish:room:fp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, 0);
    }

    #[test]
    fn chat_message_drops_unknown_then_inserts_once() {
        let c = conn();
        use crate::models::MessageRole;
        // No local disc with this shared_id yet → dropped → NOT new.
        assert!(!handle_incoming_chat_message(
            &c,
            "shared-2",
            "m1",
            "Romu",
            None,
            "hi",
            0,
            MessageRole::User,
            crate::models::MessageChannel::Main,
            None,
            vec![],
            None,
            "contact-romu",
        )
        .unwrap());
        // Create the shared disc, then the same chat inserts once → new…
        assert!(handle_discussion_invite(
            &c,
            "shared-2",
            "T",
            "Romu",
            "contact-romu",
            &crate::db::discussions::MirrorSettings::default()
        )
        .unwrap());
        assert!(handle_incoming_chat_message(
            &c,
            "shared-2",
            "m1",
            "Romu",
            None,
            "hi",
            0,
            MessageRole::User,
            crate::models::MessageChannel::Main,
            None,
            vec![],
            None,
            "contact-romu",
        )
        .unwrap());
        // …and a duplicate message_id is NOT new (idempotent + loop-safe).
        assert!(!handle_incoming_chat_message(
            &c,
            "shared-2",
            "m1",
            "Romu",
            None,
            "hi",
            0,
            MessageRole::User,
            crate::models::MessageChannel::Main,
            None,
            vec![],
            None,
            "contact-romu",
        )
        .unwrap());

        assert!(handle_incoming_chat_message(
            &c,
            "shared-2",
            "m2",
            "Romu",
            None,
            "reply",
            1,
            MessageRole::User,
            crate::models::MessageChannel::Main,
            None,
            vec![],
            Some("m1"),
            "contact-romu",
        )
        .unwrap());
        let linked_target: Option<String> = c
            .query_row(
                "SELECT reply_to_message_id FROM messages WHERE id = 'm2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(linked_target.as_deref(), Some("m1"));

        assert!(handle_incoming_chat_message(
            &c,
            "shared-2",
            "m3",
            "Romu",
            None,
            "reply to missing",
            2,
            MessageRole::User,
            crate::models::MessageChannel::Main,
            None,
            vec![],
            Some("missing"),
            "contact-romu",
        )
        .unwrap());
        let missing_target: Option<String> = c
            .query_row(
                "SELECT reply_to_message_id FROM messages WHERE id = 'm3'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(missing_target.is_none());

        assert!(handle_incoming_chat_message(
            &c,
            "shared-2",
            "m4",
            "Romu",
            None,
            "federated note",
            3,
            MessageRole::User,
            crate::models::MessageChannel::Note,
            None,
            vec![],
            None,
            "contact-romu",
        )
        .unwrap());
        let channel: String = c
            .query_row("SELECT channel FROM messages WHERE id = 'm4'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let awaiting_agent: bool = c
            .query_row(
                "SELECT awaiting_agent FROM discussions WHERE shared_id = 'shared-2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let dispatch_count: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                 WHERE trigger_message_id = 'm4'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(channel, "note");
        assert!(!awaiting_agent);
        assert_eq!(dispatch_count, 0);
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod origin_and_admission_tests {
    use super::*;
    use std::sync::Arc;

    fn server() -> crate::models::ServerConfig {
        crate::core::config::default_config().server
    }

    fn classify(origin: &str, server: &crate::models::ServerConfig) -> WsOrigin {
        classify_ws_origin(Some(origin), &allowed_ws_origins(server, None, false))
    }

    #[test]
    fn the_declared_proxy_origin_is_allowed_exactly_and_foreign_pages_still_are_not() {
        // KT-1596 review: a remote user behind the proxy loads the UI from the
        // proxy's public origin; without it every /api/ws upgrade was a 403.
        let mut server = server();
        let proxy = "https://kronn.example.com";
        assert_eq!(classify(proxy, &server), WsOrigin::Foreign, "undeclared");
        server.tls_terminated_by_proxy = true;
        server.public_origin = Some("https://Kronn.Example.com:443/".into());
        assert_eq!(classify(proxy, &server), WsOrigin::Allowed);
        for foreign in [
            "http://kronn.example.com",
            "https://kronn.example.com:8443",
            "https://evil.example.com",
            "https://kronn.example.com.evil.example",
            "null",
        ] {
            assert_eq!(classify(foreign, &server), WsOrigin::Foreign, "{foreign}");
        }
    }

    #[test]
    fn no_origin_is_absent() {
        assert_eq!(
            classify_ws_origin(None, &allowed_ws_origins(&server(), None, false)),
            WsOrigin::Absent
        );
    }

    #[test]
    fn foreign_and_opaque_origins_are_refused() {
        let server = server();
        for origin in [
            "https://evil.example",
            "null",
            "file://",
            "http://localhost.evil.example:3140",
            "http://rebind.evil.example:3140",
        ] {
            assert_eq!(classify(origin, &server), WsOrigin::Foreign, "{origin}");
        }
    }

    #[test]
    fn another_local_port_is_refused() {
        let server = server();
        for origin in [
            "http://localhost:8000",
            "http://127.0.0.1:8000",
            "http://localhost:5173",
            "http://[::1]:3140",
        ] {
            assert_eq!(classify(origin, &server), WsOrigin::Foreign, "{origin}");
        }
    }

    #[test]
    fn the_frontend_origins_for_the_listening_port_are_allowed() {
        let mut server = server();
        for origin in ["http://localhost:3140", "http://127.0.0.1:3140"] {
            assert_eq!(classify(origin, &server), WsOrigin::Allowed, "{origin}");
        }
        // The desktop's runtime port, and nothing else.
        server.runtime_port = Some(53591);
        assert_eq!(
            classify("http://127.0.0.1:53591", &server),
            WsOrigin::Allowed
        );
        assert_eq!(
            classify("http://127.0.0.1:53592", &server),
            WsOrigin::Foreign
        );
    }

    #[test]
    fn the_gateway_ports_are_trusted_only_under_docker() {
        let mut desktop = server();
        desktop.runtime_port = Some(53591);
        for origin in [
            "http://localhost:3141",
            "http://127.0.0.1:3141",
            "http://localhost:3140",
        ] {
            assert_eq!(classify(origin, &desktop), WsOrigin::Foreign, "{origin}");
            assert_eq!(
                classify_ws_origin(Some(origin), &allowed_ws_origins(&server(), None, true)),
                WsOrigin::Allowed,
                "{origin} under Docker"
            );
        }
    }

    #[test]
    fn the_desktop_webview_origins_are_allowed() {
        let server = server();
        for origin in [
            "tauri://localhost",
            "http://tauri.localhost",
            "https://tauri.localhost",
        ] {
            assert_eq!(classify(origin, &server), WsOrigin::Allowed, "{origin}");
        }
        assert_eq!(classify("tauri://evil", &server), WsOrigin::Foreign);
    }

    #[test]
    fn the_dev_ui_is_allowed_only_when_exported() {
        let server = server();
        let with_dev = allowed_ws_origins(&server, Some("http://localhost:5173/"), false);
        for origin in ["http://localhost:5173", "http://127.0.0.1:5173"] {
            assert_eq!(
                classify_ws_origin(Some(origin), &with_dev),
                WsOrigin::Allowed
            );
        }
        assert_eq!(
            classify("http://localhost:5173", &server),
            WsOrigin::Foreign
        );
    }

    #[test]
    fn the_configured_domain_keeps_its_port() {
        let mut server = server();
        server.domain = Some("kronn.example.org".into());
        assert_eq!(
            classify("https://kronn.example.org", &server),
            WsOrigin::Allowed
        );
        assert_eq!(
            classify("http://kronn.example.org:3140", &server),
            WsOrigin::Allowed
        );
        assert_eq!(
            classify("http://kronn.example.org:8000", &server),
            WsOrigin::Foreign
        );
    }

    #[test]
    fn a_listed_lan_alias_is_allowed_and_an_unlisted_one_refused() {
        let mut server = server();
        server.frontend_origins = vec!["http://kronn-mac.tail1234.ts.net:3140".into()];
        assert_eq!(
            classify("http://kronn-mac.tail1234.ts.net:3140", &server),
            WsOrigin::Allowed
        );
        assert_eq!(
            classify("http://192.168.1.5:3140", &server),
            WsOrigin::Foreign
        );
        assert_eq!(
            classify("http://kronn-mac.tail1234.ts.net:8000", &server),
            WsOrigin::Foreign
        );
    }

    #[test]
    fn the_operator_token_is_read_from_the_subprotocol() {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("op-token");
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::SEC_WEBSOCKET_PROTOCOL,
            format!("kronn, kronn.auth.{encoded}").parse().unwrap(),
        );
        assert_eq!(
            subprotocol_credential(&headers).as_deref(),
            Some("op-token")
        );
        assert_eq!(subprotocol_credential(&HeaderMap::new()), None);
    }

    #[test]
    fn origins_are_normalized() {
        assert_eq!(
            normalize_origin("HTTP://Host:80/").as_deref(),
            Some("http://host")
        );
        assert_eq!(
            normalize_origin("https://h:443").as_deref(),
            Some("https://h")
        );
        assert_eq!(
            normalize_origin("http://[::1]:3140").as_deref(),
            Some("http://[::1]:3140")
        );
        for bad in [
            "http://[::1]garbage",
            "http://h:3140garbage",
            "http://h?x",
            "http://h#x",
            "http:\\\\h",
            "null",
            "http://h/path",
            "ftp://h",
            "http://h:99999",
            "http://u@h",
            "http://",
        ] {
            assert!(normalize_origin(bad).is_none(), "{bad}");
        }
    }

    fn state() -> AppState {
        let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let config = Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
    }

    /// The pairing secret the contacts of these tests were paired with.
    const SECRET: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

    /// A contact paired with [`SECRET`] (both directions), in `status`; its id.
    async fn insert_contact(state: &AppState, code: &str, status: &str) -> String {
        let contact = crate::models::Contact {
            id: uuid::Uuid::new_v4().to_string(),
            pseudo: "Peer".into(),
            avatar_email: None,
            kronn_url: "http://10.0.0.50:3456".into(),
            invite_code: code.into(),
            status: status.into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let (id, status) = (contact.id.clone(), status.to_owned());
        state
            .db
            .with_conn(move |conn| {
                crate::db::contacts::insert_contact(conn, &contact)?;
                crate::db::contacts::set_pairing_secrets(
                    conn,
                    &contact.id,
                    &crate::db::contacts::hash_secret(SECRET),
                    SECRET,
                )?;
                crate::db::contacts::update_contact_status(conn, &contact.id, &status)?;
                Ok(())
            })
            .await
            .unwrap();
        id
    }

    /// The whole handshake of a dialer that holds `secret`: its hello, then its
    /// proof over the challenge. The contact admitted, if any.
    async fn admit_peer_presence(
        state: &AppState,
        code: &str,
        secret: &str,
        ip: IpAddr,
    ) -> Option<String> {
        let nonce = crate::core::peer_links::new_nonce();
        let (_, pending) = peer_challenge(state, code, &nonce, false, ip).await?;
        let proof = crate::core::peer_links::dialer_proof(
            &crate::db::contacts::hash_secret(secret),
            code,
            &nonce,
            &pending.listener_nonce,
        );
        admit_peer_proof(state, &pending, &proof, ip)
            .await
            .map(|(contact, _)| contact.id)
    }

    async fn contacts(state: &AppState) -> Vec<crate::models::Contact> {
        state
            .db
            .with_conn(crate::db::contacts::list_contacts)
            .await
            .unwrap()
    }

    /// The contacts once the requests hellos record off their path landed:
    /// `expected` of them, or what is there after a second.
    async fn settled_contacts(state: &AppState, expected: usize) -> Vec<crate::models::Contact> {
        for _ in 0..50 {
            let listed = contacts(state).await;
            if listed.len() >= expected {
                return listed;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        contacts(state).await
    }

    #[tokio::test]
    async fn an_unknown_well_formed_code_is_charged_before_it_is_recorded() {
        let state = state();
        state.p2p.set(true);
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 1));
        rate_limit::reset(ip);
        for n in 0..10 {
            let code = format!("kronn:Stranger{n}@10.0.0.{n}:3456");
            assert!(admit_peer_presence(&state, &code, "", ip).await.is_none());
        }
        assert!(rate_limit::is_banned(ip), "unknown codes must count");
        let recorded = settled_contacts(&state, 10).await;
        // The tenth attempt crossed the threshold: charged, never inserted.
        assert_eq!(recorded.len(), 9);
        assert!(recorded
            .iter()
            .all(|c| c.status == crate::db::contacts::STATUS_REQUESTED
                && !crate::db::contacts::dials_outbound(&c.status)));
        rate_limit::reset(ip);
    }

    /// A dialer that only rechecks a contact it holds as to re-pair (say one
    /// this side deleted) is never recorded as a request: declined, it would
    /// come back at each recheck.
    #[tokio::test]
    async fn a_recheck_hello_records_no_request() {
        let state = state();
        state.p2p.set(true);
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 11));
        rate_limit::reset(ip);
        let nonce = crate::core::peer_links::new_nonce();
        let code = "kronn:Deleted@10.0.0.61:3456";
        assert!(peer_challenge(&state, code, &nonce, true, ip)
            .await
            .is_some());
        assert!(
            settled_contacts(&state, 1).await.is_empty(),
            "a recheck was recorded"
        );
        assert!(peer_challenge(&state, code, &nonce, false, ip)
            .await
            .is_some());
        assert_eq!(
            settled_contacts(&state, 1).await.len(),
            1,
            "a plain hello is a request"
        );
        rate_limit::reset(ip);
    }

    /// Review round 3b (item 1) — a hello is no oracle: one naming a known
    /// code is charged like one naming an unknown code, so ten of either ban
    /// the IP alike, and only an admission takes its charge back.
    #[tokio::test]
    async fn hellos_are_charged_alike_whether_the_code_is_known_or_not() {
        let state = state();
        state.p2p.set(true);
        let code = "kronn:Known@10.0.0.70:3456";
        insert_contact(&state, code, "accepted").await;
        let ip = |last: u8| IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, last));
        let (known, unknown, admitted) = (ip(31), ip(32), ip(33));
        for ip in [known, unknown, admitted] {
            rate_limit::reset(ip);
        }
        for n in 0..10 {
            let nonce = crate::core::peer_links::new_nonce();
            let _ = peer_challenge(&state, code, &nonce, false, known).await;
            let stranger = format!("kronn:Stranger{n}@10.0.1.{n}:3456");
            let _ = peer_challenge(&state, &stranger, &nonce, false, unknown).await;
        }
        assert!(rate_limit::is_banned(unknown));
        assert!(
            rate_limit::is_banned(known),
            "hellos naming a known code go uncharged: the ban tells known codes apart"
        );
        for _ in 0..20 {
            assert!(admit_peer_presence(&state, code, SECRET, admitted)
                .await
                .is_some());
        }
        assert!(
            !rate_limit::is_banned(admitted),
            "the admissions of a contact were charged"
        );
        for ip in [known, unknown, admitted] {
            rate_limit::reset(ip);
        }
    }

    /// Review round 5 (N5) — a hello that arrives once P2P was turned off
    /// after the upgrade is charged like any other: ten of them ban the IP.
    #[tokio::test]
    async fn a_hello_after_p2p_turned_off_is_still_charged() {
        let state = state();
        state.p2p.set(false);
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 41));
        rate_limit::reset(ip);
        for _ in 0..10 {
            let nonce = crate::core::peer_links::new_nonce();
            assert!(
                peer_challenge(&state, "kronn:Known@10.0.0.71:3456", &nonce, false, ip)
                    .await
                    .is_none()
            );
        }
        assert!(
            rate_limit::is_banned(ip),
            "hellos that found P2P off went uncharged"
        );
        rate_limit::reset(ip);
    }

    #[tokio::test]
    async fn requests_beyond_the_quota_are_not_recorded() {
        let state = state();
        state.p2p.set(true);
        for n in 0..(crate::db::contacts::MAX_PENDING_REQUESTS + 5) {
            // A fresh IP each time: the quota holds across IPs.
            let ip = IpAddr::V4(std::net::Ipv4Addr::new(
                10,
                67,
                (n / 200) as u8,
                (n % 200) as u8 + 1,
            ));
            rate_limit::reset(ip);
            let code = format!("kronn:Flood{n}@10.1.0.{}:3456", n % 250 + 1);
            assert!(admit_peer_presence(&state, &code, "", ip).await.is_none());
            rate_limit::reset(ip);
        }
        let quota = crate::db::contacts::MAX_PENDING_REQUESTS;
        assert_eq!(
            settled_contacts(&state, quota as usize + 1).await.len() as i64,
            quota
        );
    }

    #[tokio::test]
    async fn only_an_accepted_contact_is_admitted() {
        let state = state();
        state.p2p.set(true);
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 2));
        rate_limit::reset(ip);
        let ok = insert_contact(&state, "kronn:Ok@10.0.0.50:3456", "accepted").await;
        insert_contact(&state, "kronn:Wait@10.0.0.51:3456", "pending").await;
        insert_contact(&state, "kronn:Req@10.0.0.52:3456", "requested").await;
        insert_contact(&state, "kronn:No@10.0.0.53:3456", "refused").await;
        assert_eq!(
            admit_peer_presence(&state, "kronn:Ok@10.0.0.50:3456", SECRET, ip).await,
            Some(ok)
        );
        for code in [
            "kronn:Wait@10.0.0.51:3456",
            "kronn:Req@10.0.0.52:3456",
            "kronn:No@10.0.0.53:3456",
        ] {
            assert!(
                admit_peer_presence(&state, code, SECRET, ip)
                    .await
                    .is_none(),
                "{code}"
            );
        }
        rate_limit::reset(ip);
    }

    /// KT-2369 — a contact a refusal turned to re-pair comes back on a proof
    /// that holds, and only on one: a wrong secret leaves it to re-pair.
    #[tokio::test]
    async fn a_contact_to_repair_is_restored_by_a_proof_only() {
        let state = state();
        state.p2p.set(true);
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 9));
        rate_limit::reset(ip);
        let code = "kronn:Back@10.0.0.54:3456";
        let id = insert_contact(&state, code, "accepted").await;
        let demote = id.clone();
        assert!(state
            .db
            .with_conn(move |conn| crate::db::contacts::demote_to_repair(conn, &demote))
            .await
            .unwrap());
        let status = |state: AppState, id: String| async move {
            contacts(&state)
                .await
                .into_iter()
                .find(|c| c.id == id)
                .unwrap()
                .status
        };
        let mut bus = state.ws_broadcast.subscribe();
        assert!(admit_peer_presence(&state, code, &"cd34".repeat(16), ip)
            .await
            .is_none());
        assert_eq!(status(state.clone(), id.clone()).await, "needs_repair");
        assert_eq!(
            admit_peer_presence(&state, code, SECRET, ip).await,
            Some(id.clone())
        );
        assert_eq!(status(state.clone(), id.clone()).await, "accepted");
        let mut restored = false;
        while let Ok(event) = bus.try_recv() {
            if let WsMessage::ContactChanged {
                contact_id, change, ..
            } = event
            {
                restored |= contact_id == id && change == crate::models::ContactChange::Restored;
            }
        }
        assert!(restored, "the interface is told");
        rate_limit::reset(ip);
    }

    /// How many « online » presences the bus carried since the last read.
    fn online_presences(bus: &mut tokio::sync::broadcast::Receiver<WsMessage>) -> usize {
        let mut count = 0;
        while let Ok(event) = bus.try_recv() {
            count += usize::from(matches!(event, WsMessage::Presence { online: true, .. }));
        }
        count
    }

    /// KT-2370 — the contact's own socket shows it online first; the handshake
    /// this side dials then proves the new pairing, which opens the give-back
    /// offer: that proof is announced too, so the screen reads the offer live.
    #[tokio::test]
    async fn a_new_outbound_proof_is_announced_while_the_contact_is_already_online() {
        let state = state();
        let mut bus = state.ws_broadcast.subscribe();
        let (code, pseudo) = ("kronn:Grace@10.0.0.51:3456", "Grace");
        let inbound = LiveLink::up(&state, "grace", Side::Inbound, pseudo, code);
        assert_eq!(online_presences(&mut bus), 1, "the contact came online");
        let known = LiveLink::up_announcing(&state, "grace", Side::Outbound, pseudo, code, false);
        assert_eq!(
            online_presences(&mut bus),
            0,
            "a proof already known is no news"
        );
        let proven = LiveLink::up_announcing(&state, "grace", Side::Outbound, pseudo, code, true);
        assert_eq!(online_presences(&mut bus), 1, "a new proof is announced");
        drop((inbound, known, proven));
    }

    /// KT-1650 — the public invite code names a contact, it never admits it: no
    /// secret, a wrong one, or the code itself in the secret's place is refused.
    #[tokio::test]
    async fn the_public_invite_code_alone_never_admits_a_peer() {
        let state = state();
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 4));
        rate_limit::reset(ip);
        let code = "kronn:Ok@10.0.0.50:3456";
        insert_contact(&state, code, "accepted").await;
        // A contact of an older version: accepted, but it never got a secret.
        state
            .db
            .with_conn(|conn| {
                crate::db::contacts::insert_contact(
                    conn,
                    &crate::models::Contact {
                        id: "old".into(),
                        pseudo: "Old".into(),
                        avatar_email: None,
                        kronn_url: "http://10.0.0.60:3456".into(),
                        invite_code: "kronn:Old@10.0.0.60:3456".into(),
                        status: "accepted".into(),
                        created_at: Utc::now(),
                        updated_at: Utc::now(),
                    },
                )
            })
            .await
            .unwrap();
        let wrong = "cd34".repeat(16);
        for presented in ["", code, wrong.as_str()] {
            assert!(
                admit_peer_presence(&state, code, presented, ip)
                    .await
                    .is_none(),
                "{presented:?}"
            );
        }
        for presented in ["", "kronn:Old@10.0.0.60:3456", SECRET] {
            assert!(
                admit_peer_presence(&state, "kronn:Old@10.0.0.60:3456", presented, ip)
                    .await
                    .is_none(),
                "an unpaired contact is refused whatever it presents: {presented:?}"
            );
        }
        // Refusing a known code is not a contact request: nothing new is stored.
        assert_eq!(contacts(&state).await.len(), 2);
        rate_limit::reset(ip);
    }

    #[tokio::test]
    async fn p2p_off_admits_no_peer_and_an_oversized_code_is_refused() {
        let state = state();
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 3));
        rate_limit::reset(ip);
        let code = "kronn:Ok@10.0.0.50:3456";
        let id = insert_contact(&state, code, "accepted").await;
        assert_eq!(
            admit_peer_presence(&state, code, SECRET, ip).await,
            None,
            "P2P is off by default"
        );
        state.p2p.set(true);
        assert_eq!(
            admit_peer_presence(&state, code, SECRET, ip).await,
            Some(id)
        );
        let long = format!("kronn:{}@10.0.0.50:3456", "x".repeat(300));
        assert_eq!(admit_peer_presence(&state, &long, SECRET, ip).await, None);
        assert!(contacts(&state).await.len() == 1, "nothing recorded");
        assert_eq!(admit_presence("", ip, true), Some(Admission::Frontend));
        assert_eq!(admit_presence("", ip, false), None);
        assert_eq!(
            admit_presence(code, ip, true),
            None,
            "a peer never presents itself the frontend's way"
        );
        rate_limit::reset(ip);
    }

    /// KT-2369 — a proof answers one challenge only: replayed on another socket,
    /// or made with the wrong key, it admits nobody; and a hello that names an
    /// unknown code gets a challenge of the same shape as a real one.
    #[tokio::test]
    async fn a_dialer_proof_cannot_be_replayed_and_the_hello_is_no_oracle() {
        let state = state();
        state.p2p.set(true);
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 66, 0, 5));
        rate_limit::reset(ip);
        let code = "kronn:Ok@10.0.0.50:3456";
        let id = insert_contact(&state, code, "accepted").await;
        let key = crate::db::contacts::hash_secret(SECRET);
        let nonce = crate::core::peer_links::new_nonce();
        let (_, first) = peer_challenge(&state, code, &nonce, false, ip)
            .await
            .unwrap();
        let proof =
            crate::core::peer_links::dialer_proof(&key, code, &nonce, &first.listener_nonce);
        // The same hello again: a fresh challenge, so the first proof is spent.
        let (_, second) = peer_challenge(&state, code, &nonce, false, ip)
            .await
            .unwrap();
        assert_ne!(first.listener_nonce, second.listener_nonce);
        assert!(admit_peer_proof(&state, &second, &proof, ip)
            .await
            .is_none());
        let wrong = crate::core::peer_links::dialer_proof(
            &crate::db::contacts::hash_secret(&"cd34".repeat(16)),
            code,
            &nonce,
            &first.listener_nonce,
        );
        assert!(admit_peer_proof(&state, &first, &wrong, ip).await.is_none());
        let (contact, pin) = admit_peer_proof(&state, &first, &proof, ip).await.unwrap();
        assert_eq!((contact.id, pin), (id, key));
        let (known, _) = peer_challenge(&state, code, &nonce, false, ip)
            .await
            .unwrap();
        let (unknown, _) = peer_challenge(&state, "kronn:Ghost@10.0.0.9:1", &nonce, false, ip)
            .await
            .unwrap();
        let shape = |m: &WsMessage| match m {
            WsMessage::PeerChallenge { nonce, proof } => (nonce.len(), proof.len()),
            _ => panic!("not a challenge"),
        };
        assert_eq!(shape(&known), shape(&unknown));
        assert!(peer_challenge(&state, code, "short", false, ip)
            .await
            .is_none());
        rate_limit::reset(ip);
    }

    /// Room A (shared with contact A) and room B, each with one message.
    async fn two_rooms(state: &AppState) -> &'static str {
        let code = "kronn:A@10.0.0.50:3456";
        state.p2p.set(true);
        state
            .db
            .with_conn(move |conn| {
                crate::db::contacts::insert_contact(
                    conn,
                    &crate::models::Contact {
                        id: "c-a".into(),
                        pseudo: "A".into(),
                        avatar_email: None,
                        kronn_url: "http://10.0.0.50:3456".into(),
                        invite_code: code.into(),
                        status: "accepted".into(),
                        created_at: Utc::now(),
                        updated_at: Utc::now(),
                    },
                )?;
                crate::db::contacts::set_pairing_secrets(
                    conn,
                    "c-a",
                    &crate::db::contacts::hash_secret(SECRET),
                    SECRET,
                )?;
                for (shared, msg) in [("shared-a", "a-msg"), ("shared-b", "b-msg")] {
                    crate::db::discussions::ensure_mirror_by_shared_id(
                        conn,
                        shared,
                        "T",
                        "H",
                        &crate::db::discussions::MirrorSettings::default(),
                    )?;
                    handle_incoming_chat_message(
                        conn,
                        shared,
                        msg,
                        "H",
                        None,
                        "hi",
                        0,
                        crate::models::MessageRole::User,
                        crate::models::MessageChannel::Main,
                        None,
                        vec![],
                        None,
                        "c-a",
                    )?;
                }
                let room_a =
                    crate::db::discussions::find_discussion_by_shared_id(conn, "shared-a")?
                        .unwrap();
                crate::db::discussions::update_discussion_sharing(
                    conn,
                    &room_a,
                    "shared-a",
                    &["c-a".to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        code
    }

    #[tokio::test]
    async fn only_the_recorded_host_can_withdraw_and_reopen_its_mirror() {
        let state = state();
        state.p2p.set(true);
        let host = PeerAuth::ContactId(
            insert_contact(&state, "kronn:Host@10.0.0.50:3456", "accepted").await,
        );
        let other = PeerAuth::ContactId(
            insert_contact(&state, "kronn:Other@10.0.0.51:3456", "accepted").await,
        );
        let invite = WsMessage::DiscussionInvite {
            shared_discussion_id: "report".into(),
            title: "Report".into(),
            from_pseudo: "Host".into(),
            from_invite_code: "kronn:Host@10.0.0.50:3456".into(),
        };
        let withdraw = WsMessage::ShareWithdrawn {
            shared_discussion_id: "report".into(),
            target_contact: None,
        };
        assert!(matches!(
            ingest_relayable_frame(&state, &invite, &host).await,
            Ingest::Broadcast(_)
        ));
        assert!(matches!(
            ingest_relayable_frame(&state, &withdraw, &other).await,
            Ingest::Skip
        ));
        assert_eq!(host.check_member(&state, "report").await, Some(true));
        assert!(matches!(
            ingest_relayable_frame(&state, &withdraw, &host).await,
            Ingest::Broadcast(_)
        ));
        assert_eq!(host.check_member(&state, "report").await, Some(false));
        assert!(matches!(
            ingest_relayable_frame(&state, &invite, &other).await,
            Ingest::Skip
        ));
        assert_eq!(other.check_member(&state, "report").await, Some(false));
        assert!(matches!(
            ingest_relayable_frame(&state, &invite, &host).await,
            Ingest::Broadcast(_)
        ));
        assert_eq!(host.check_member(&state, "report").await, Some(true));
        assert_eq!(other.check_member(&state, "report").await, Some(false));
    }

    #[tokio::test]
    async fn a_member_of_one_room_cannot_attach_to_another_rooms_message() {
        let state = state();
        let code = two_rooms(&state).await;
        let mut bus = state.ws_broadcast.subscribe();
        let frame = WsMessage::FileAttached {
            shared_discussion_id: "shared-a".into(),
            message_id: "b-msg".into(),
            file_id: "f-evil".into(),
            filename: "x.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 1,
            from_invite_code: code.into(),
            pending: false,
        };
        assert_eq!(
            ingest_relayable_frame(&state, &frame, &PeerAuth::ContactId("c-a".into())).await,
            Ingest::Skip
        );
        assert!(bus.try_recv().is_err(), "no placeholder reaches room B");
        let listed = state
            .db
            .with_conn(|conn| {
                let room_b =
                    crate::db::discussions::find_discussion_by_shared_id(conn, "shared-b")?
                        .unwrap();
                crate::db::discussions::list_context_files_for_message_in(conn, &room_b, "b-msg")
                    .map_err(anyhow::Error::from)
            })
            .await
            .unwrap();
        assert!(listed.is_empty(), "room B's agents never see it");
    }

    /// KT-2445 — a member may not pin a file under someone else's message: the
    /// host would relay it to the whole room.
    #[tokio::test]
    async fn a_contact_attaches_files_only_to_the_messages_it_delivered() {
        let state = state();
        let code = two_rooms(&state).await;
        let sender = PeerAuth::ContactId("c-a".into());
        for (origin, host, allowed) in [
            (None, None, false),
            (Some("c-other"), None, false),
            (Some(crate::db::discussions::UNKNOWN_ORIGIN), None, false),
            (
                Some(crate::db::discussions::UNKNOWN_ORIGIN),
                Some("c-a"),
                true,
            ),
            (Some("c-a"), None, true),
        ] {
            state
                .db
                .with_conn(move |conn| {
                    conn.execute(
                        "UPDATE messages SET origin_contact_id = ?1 WHERE id = 'a-msg'",
                        [origin],
                    )?;
                    conn.execute(
                        "UPDATE discussions SET shared_host_contact_id = ?1 WHERE shared_id = 'shared-a'",
                        [host],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
            let mut bus = state.ws_broadcast.subscribe();
            let frame = WsMessage::FileAttached {
                shared_discussion_id: "shared-a".into(),
                message_id: "a-msg".into(),
                file_id: "f-pinned".into(),
                filename: "x.pdf".into(),
                mime_type: "application/pdf".into(),
                size: 1,
                from_invite_code: code.into(),
                pending: false,
            };
            assert_eq!(
                ingest_relayable_frame(&state, &frame, &sender).await,
                Ingest::Skip
            );
            assert_eq!(bus.try_recv().is_ok(), allowed, "{origin:?} host {host:?}");
        }
    }

    #[tokio::test]
    async fn a_download_publishes_nothing_once_the_sender_is_revoked() {
        let state = state();
        let _code = two_rooms(&state).await;
        let base = tempfile::TempDir::new().unwrap();
        let room_a = state
            .db
            .with_conn(|conn| {
                crate::db::discussions::find_discussion_by_shared_id(conn, "shared-a")
            })
            .await
            .unwrap()
            .unwrap();
        let attachment =
            |file_id: &str, message_id: &str| crate::api::federation::FederatedAttachment {
                host: PeerAuth::ContactId("c-a".into()),
                shared_id: "shared-a".into(),
                discussion_id: room_a.clone(),
                file_id: file_id.into(),
                message_id: message_id.into(),
                filename: "doc.pdf".into(),
                mime_type: "application/pdf".into(),
                size: 3,
            };
        let stage = |file_id: &str| {
            crate::core::context_files::stage_federated_file_in(
                base.path(),
                &room_a,
                file_id,
                "doc.pdf",
                b"abc",
            )
            .unwrap()
        };
        let room_dir = base.path().join("federated").join(&room_a);

        // Another room's message: refused, nothing published.
        let staged = stage("f-1");
        let target = staged.target().to_path_buf();
        assert!(crate::api::federation::commit_federated_attachment(
            &state,
            staged,
            attachment("f-1", "b-msg")
        )
        .await
        .is_err());
        assert!(!target.exists());

        // Authorized: published and linked.
        let staged = stage("f-2");
        let target = staged.target().to_path_buf();
        crate::api::federation::commit_federated_attachment(
            &state,
            staged,
            attachment("f-2", "a-msg"),
        )
        .await
        .unwrap();
        assert!(target.exists());

        // The sender is revoked while the bytes were in flight.
        let staged = stage("f-3");
        let target = staged.target().to_path_buf();
        state
            .db
            .with_conn(|conn| crate::db::contacts::delete_contact(conn, "c-a"))
            .await
            .unwrap();
        assert!(crate::api::federation::commit_federated_attachment(
            &state,
            staged,
            attachment("f-3", "a-msg")
        )
        .await
        .is_err());
        assert!(!target.exists(), "nothing published after revocation");
        let leftovers: Vec<_> = std::fs::read_dir(&room_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".staging-"))
            .collect();
        assert!(leftovers.is_empty(), "rejected staging files are removed");
    }

    /// Keep the single DB connection busy for `ms` on a blocking thread.
    async fn hold_db(state: &AppState, ms: u64) -> tokio::task::JoinHandle<()> {
        let db = state.db.clone();
        let busy = tokio::spawn(async move {
            let _ = db
                .with_conn(move |_| {
                    std::thread::sleep(Duration::from_millis(ms));
                    Ok(())
                })
                .await;
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        busy
    }

    #[tokio::test]
    async fn a_publication_queued_behind_a_busy_db_respects_p2p_turned_off() {
        let state = state();
        let _code = two_rooms(&state).await;
        let base = tempfile::TempDir::new().unwrap();
        let room_a = state
            .db
            .with_conn(|conn| {
                crate::db::discussions::find_discussion_by_shared_id(conn, "shared-a")
            })
            .await
            .unwrap()
            .unwrap();
        let staged = crate::core::context_files::stage_federated_file_in(
            base.path(),
            &room_a,
            "f-busy",
            "doc.pdf",
            b"abc",
        )
        .unwrap();
        let target = staged.target().to_path_buf();
        let attachment = crate::api::federation::FederatedAttachment {
            host: PeerAuth::ContactId("c-a".into()),
            shared_id: "shared-a".into(),
            discussion_id: room_a,
            file_id: "f-busy".into(),
            message_id: "a-msg".into(),
            filename: "doc.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 3,
        };
        let busy = hold_db(&state, 600).await;
        let commit = {
            let state = state.clone();
            tokio::spawn(async move {
                crate::api::federation::commit_federated_attachment(&state, staged, attachment)
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        state.p2p.set(false);
        busy.await.unwrap();
        assert!(
            commit.await.unwrap().is_err(),
            "the queued publication is refused"
        );
        assert!(!target.exists(), "nothing published once P2P is off");
    }

    #[tokio::test]
    async fn an_unrelated_config_save_does_not_cut_an_authorized_peer() {
        let state = state();
        let _code = two_rooms(&state).await;
        let peer = PeerAuth::ContactId("c-a".into());
        // Another setting being saved holds the config lock meanwhile.
        let saving = state.config.write().await;
        let wait = Duration::from_secs(2);
        assert_eq!(
            tokio::time::timeout(wait, peer.check(&state)).await,
            Ok(true)
        );
        assert_eq!(
            tokio::time::timeout(wait, peer.check_member(&state, "shared-a")).await,
            Ok(Some(true))
        );
        drop(saving);
    }

    #[tokio::test]
    async fn turning_p2p_off_waits_for_a_publication_in_progress_and_none_starts_after() {
        let state = state();
        let _code = two_rooms(&state).await;
        // A publication in progress holds the gate's read side.
        let gate = state.p2p.clone();
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let publication = std::thread::spawn(move || {
            let on = gate.read();
            assert!(*on);
            held_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            // Stamped before the release: once the guard drops, `set(false)`
            // may complete before this thread runs again.
            let finished = std::time::Instant::now();
            drop(on);
            finished
        });
        held_rx.recv().unwrap();
        let gate = state.p2p.clone();
        let turning_off = std::thread::spawn(move || {
            gate.set(false);
            std::time::Instant::now()
        });
        let finished = publication.join().unwrap();
        let off = turning_off.join().unwrap();
        assert!(
            off >= finished,
            "off took effect only once the publication finished"
        );

        let base = tempfile::TempDir::new().unwrap();
        let room_a = state
            .db
            .with_conn(|conn| {
                crate::db::discussions::find_discussion_by_shared_id(conn, "shared-a")
            })
            .await
            .unwrap()
            .unwrap();
        let staged = crate::core::context_files::stage_federated_file_in(
            base.path(),
            &room_a,
            "f-after",
            "doc.pdf",
            b"abc",
        )
        .unwrap();
        let target = staged.target().to_path_buf();
        let attachment = crate::api::federation::FederatedAttachment {
            host: PeerAuth::ContactId("c-a".into()),
            shared_id: "shared-a".into(),
            discussion_id: room_a,
            file_id: "f-after".into(),
            message_id: "a-msg".into(),
            filename: "doc.pdf".into(),
            mime_type: "application/pdf".into(),
            size: 3,
        };
        assert!(
            crate::api::federation::commit_federated_attachment(&state, staged, attachment)
                .await
                .is_err()
        );
        assert!(!target.exists(), "no publication starts after P2P is off");
    }

    #[tokio::test]
    async fn a_chat_write_queued_behind_a_busy_db_is_refused_once_p2p_is_off() {
        let state = state();
        let code = two_rooms(&state).await;
        let frame = WsMessage::ChatMessage {
            shared_discussion_id: "shared-a".into(),
            message_id: "late-msg".into(),
            from_pseudo: "A".into(),
            from_avatar_email: None,
            from_invite_code: code.into(),
            content: "late".into(),
            timestamp: 1,
            role: crate::models::MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            agent_type: None,
            target_agents: vec![],
            targets: vec![],
            reply_to_message_id: None,
            relayed_author_code: None,
        };
        let busy = hold_db(&state, 600).await;
        let ingest = {
            let state = state.clone();
            tokio::spawn(async move {
                ingest_relayable_frame(&state, &frame, &PeerAuth::ContactId("c-a".into())).await
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        state.p2p.set(false);
        busy.await.unwrap();
        assert_eq!(ingest.await.unwrap(), Ingest::Revoked);
        let stored = state
            .db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM messages WHERE id = 'late-msg'",
                    [],
                    |row| row.get::<_, i64>(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(stored, 0, "nothing written once P2P is off");
    }

    #[test]
    fn unadmitted_connections_are_capped_per_ip() {
        let ip = IpAddr::V4(std::net::Ipv4Addr::new(10, 68, 0, 1));
        let slots: Vec<_> = (0..pending::MAX_PER_IP)
            .map(|_| pending::acquire(ip).expect("under the cap"))
            .collect();
        assert!(pending::acquire(ip).is_none(), "beyond the cap");
        drop(slots);
        assert!(
            pending::acquire(ip).is_some(),
            "released slots are reusable"
        );
    }

    /// KT-2369 — a socket we closed stops reading at the peer's own close.
    #[tokio::test]
    async fn a_lingering_socket_stops_at_the_peers_close() {
        let read = std::sync::atomic::AtomicUsize::new(0);
        let frames = [
            Message::Text("still writing".into()),
            Message::Close(None),
            Message::Text("after its close".into()),
        ];
        let mut stream = futures::stream::iter(frames.map(Ok::<_, ()>)).inspect(|_| {
            read.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        linger_after_close(&mut stream).await;
        assert_eq!(read.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    /// KT-2369 — and a peer flooding it is dropped past 16 MB.
    #[tokio::test]
    async fn a_flood_past_the_cap_ends_the_linger() {
        let read = std::sync::atomic::AtomicUsize::new(0);
        let megabyte = axum::body::Bytes::from(vec![0u8; 1 << 20]);
        let flood = (0..64).map(move |_| Ok::<_, ()>(Message::Binary(megabyte.clone())));
        let mut stream = futures::stream::iter(flood).inspect(|_| {
            read.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        linger_after_close(&mut stream).await;
        assert_eq!(read.load(std::sync::atomic::Ordering::Relaxed), 17);
    }
}
