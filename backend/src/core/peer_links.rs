//! KT-2369 — which contacts are linked right now, by an authenticated exchange
//! only, and the proofs of that exchange: each side proves it holds the pairing
//! with a keyed proof over the other side's fresh nonce, so no secret crosses
//! the wire and no proof can be replayed. A peer that merely answers on its port
//! is not linked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default, Clone, Copy)]
struct Link {
    inbound: u32,
    outbound: u32,
}

impl Link {
    fn online(self) -> bool {
        self.inbound > 0 || self.outbound > 0
    }
}

/// Live links per contact id. A transition of the whole (offline to online or
/// back) is what the callers announce on the bus.
#[derive(Default)]
pub struct PeerLinks {
    links: Mutex<HashMap<String, Link>>,
    /// KT-2370 — per contact, the inbound hash a handshake this side dialled
    /// to the contact's address proved: the pairing holds at that address.
    proven_outbound: Mutex<HashMap<String, String>>,
    /// KT-2409 — the contacts a message came from that this side could not
    /// check: their next link asks again for what was missed.
    catch_up_owed: Mutex<HashMap<String, CatchUpDebt>>,
}

/// One snapshot of the earliest message this contact needs to replay.
/// Allocation identity distinguishes even two misses in the same millisecond.
#[derive(Clone)]
pub struct CatchUpDebt(Arc<i64>);

impl CatchUpDebt {
    pub fn since(&self) -> i64 {
        self.0.saturating_sub(1).max(0)
    }
}

/// Which side of the link changed.
#[derive(Clone, Copy)]
pub enum Side {
    Inbound,
    Outbound,
}

impl PeerLinks {
    /// Count one more authenticated socket; true when the contact just came online.
    pub fn up(&self, contact_id: &str, side: Side) -> bool {
        let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        let link = links.entry(contact_id.to_owned()).or_default();
        let was = link.online();
        match side {
            Side::Inbound => link.inbound += 1,
            Side::Outbound => link.outbound += 1,
        }
        !was
    }

    /// One authenticated socket ended; true when the contact just went offline.
    pub fn down(&self, contact_id: &str, side: Side) -> bool {
        let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        let Some(link) = links.get_mut(contact_id) else {
            return false;
        };
        let was = link.online();
        match side {
            Side::Inbound => link.inbound = link.inbound.saturating_sub(1),
            Side::Outbound => link.outbound = link.outbound.saturating_sub(1),
        }
        let now = link.online();
        if !now {
            links.remove(contact_id);
        }
        was && !now
    }

    /// KT-2370 — a handshake this side dialled proved `inbound_hash` at the
    /// contact's address. True when that pairing was not proven yet: a
    /// give-back may be offered from now on.
    pub fn prove_outbound(&self, contact_id: &str, inbound_hash: &str) -> bool {
        self.proven_outbound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(contact_id.to_owned(), inbound_hash.to_owned())
            .is_none_or(|before| before != inbound_hash)
    }

    /// Whether the current pairing (`inbound_hash`) was proven by a handshake
    /// this side dialled to the contact's address.
    pub fn outbound_proven(&self, contact_id: &str, inbound_hash: Option<&str>) -> bool {
        inbound_hash.is_some_and(|hash| {
            self.proven_outbound
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(contact_id)
                .is_some_and(|proven| proven == hash)
        })
    }

    /// KT-2409 — a message from `contact_id` could not be checked here.
    pub fn owe_catch_up(&self, contact_id: &str, timestamp: i64) {
        let mut owed = self.catch_up_owed.lock().unwrap_or_else(|e| e.into_inner());
        let earliest = owed
            .get(contact_id)
            .map_or(timestamp, |old| timestamp.min(*old.0));
        owed.insert(contact_id.to_owned(), CatchUpDebt(Arc::new(earliest)));
    }

    /// Capture before querying the database or writing to either socket.
    pub fn catch_up_debt(&self, contact_id: &str) -> Option<CatchUpDebt> {
        self.catch_up_owed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(contact_id)
            .cloned()
    }

    /// A concurrent miss must survive the completion of an older write.
    pub fn settle_catch_up(&self, contact_id: &str, written: CatchUpDebt) {
        let mut owed = self.catch_up_owed.lock().unwrap_or_else(|e| e.into_inner());
        if owed
            .get(contact_id)
            .is_some_and(|current| Arc::ptr_eq(&current.0, &written.0))
        {
            owed.remove(contact_id);
        }
    }

    pub fn is_online(&self, contact_id: &str) -> bool {
        self.links
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(contact_id)
            .is_some_and(|link| link.online())
    }
}

/// The P2P handshake both sides must speak (0.15.4). A peer that opens with a
/// Presence carrying its code is older and is told to update.
pub const PROTOCOL: u32 = 2;

/// A fresh per-connection nonce: 256 bits from the OS RNG, hex-encoded.
pub fn new_nonce() -> String {
    crate::db::contacts::generate_secret()
}

/// HMAC-SHA256 (RFC 2104), hex-encoded.
fn hmac_hex(key: &[u8], message: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.iter().map(|b| b ^ byte).collect::<Vec<u8>>();
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Each field length-prefixed, so no two field lists encode alike.
fn transcript(label: &str, fields: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in std::iter::once(label).chain(fields.iter().copied()) {
        out.extend_from_slice(field.len().to_string().as_bytes());
        out.push(b':');
        out.extend_from_slice(field.as_bytes());
    }
    out
}

/// The answering side's proof, sent before the dialer sends anything else. Its
/// key is the hash of the secret this side presents to the dialer, which the
/// dialer keeps as that contact's inbound hash: only a side holding the pairing
/// can produce it, and it is bound to the dialer's fresh nonce.
pub fn listener_proof(
    key_hash: &str,
    dialer_code: &str,
    dialer_nonce: &str,
    listener_nonce: &str,
) -> String {
    hmac_hex(
        key_hash.as_bytes(),
        &transcript(
            "kronn-p2p-listener",
            &[dialer_code, dialer_nonce, listener_nonce],
        ),
    )
}

/// The dialer's proof, keyed by the hash of the secret it presents to the
/// answering side and bound to that side's fresh nonce: it cannot be replayed.
pub fn dialer_proof(
    key_hash: &str,
    dialer_code: &str,
    dialer_nonce: &str,
    listener_nonce: &str,
) -> String {
    hmac_hex(
        key_hash.as_bytes(),
        &transcript(
            "kronn-p2p-dialer",
            &[dialer_code, dialer_nonce, listener_nonce],
        ),
    )
}

/// The proof an HTTP P2P request carries in place of the secret: bound to the
/// route, the caller, what it asks for, a nonce of its own and the time it was
/// made, so the answering side accepts it once.
pub fn request_proof(
    key_hash: &str,
    route: &str,
    from_invite_code: &str,
    subject: &str,
    nonce: &str,
    at_ms: i64,
) -> String {
    hmac_hex(
        key_hash.as_bytes(),
        &transcript(
            "kronn-p2p-request",
            &[route, from_invite_code, subject, nonce, &at_ms.to_string()],
        ),
    )
}

/// What a peer sends on an HTTP P2P route instead of its secret: the time, a
/// fresh nonce, and the proof over both keyed by the secret's hash.
pub fn sign_request(
    secret: &str,
    route: &str,
    from_invite_code: &str,
    subject: &str,
) -> (i64, String, String) {
    let at_ms = chrono::Utc::now().timestamp_millis();
    let nonce = new_nonce();
    let proof = request_proof(
        &crate::db::contacts::hash_secret(secret),
        route,
        from_invite_code,
        subject,
        &nonce,
        at_ms,
    );
    (at_ms, nonce, proof)
}

/// KT-2369 — the digest of an answer's fields that its proof covers, each
/// field length-prefixed.
pub fn answer_digest(fields: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(transcript("kronn-p2p-answer", fields))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// KT-2369 — the digest a file answer's proof covers: its fields and the
/// SHA-256 of the file's bytes.
pub fn file_answer_digest(
    found: bool,
    filename: Option<&str>,
    mime_type: Option<&str>,
    bytes: Option<&[u8]>,
) -> String {
    use sha2::{Digest, Sha256};
    let bytes_digest: String = bytes
        .map(|b| {
            Sha256::digest(b)
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect()
        })
        .unwrap_or_default();
    answer_digest(&[
        if found { "1" } else { "0" },
        filename.unwrap_or(""),
        mime_type.unwrap_or(""),
        &bytes_digest,
    ])
}

/// KT-2369 — the answering side's proof over its answer to an HTTP P2P
/// request. Its key is the hash of the secret it presents to the caller, which
/// the caller keeps as that contact's inbound hash, and it is bound to the
/// request's own nonce: a process at the contact's address that does not hold
/// the pairing cannot answer, and no request or handshake proof passes for it.
pub fn response_proof(key_hash: &str, route: &str, request_nonce: &str, digest: &str) -> String {
    hmac_hex(
        key_hash.as_bytes(),
        &transcript("kronn-p2p-response", &[route, request_nonce, digest]),
    )
}

/// Whether an answer's proof holds for the inbound hash this side keeps for
/// the contact it asked. Compared in constant time.
pub fn answer_holds(
    inbound_hash: Option<&str>,
    route: &str,
    request_nonce: &str,
    digest: &str,
    presented: &str,
) -> bool {
    inbound_hash.is_some_and(|key| {
        proofs_equal(
            &response_proof(key, route, request_nonce, digest),
            presented,
        )
    })
}

/// Constant-time comparison of two proofs.
pub fn proofs_equal(expected: &str, presented: &str) -> bool {
    let (a, b) = (expected.as_bytes(), presented.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// How far a request's time may be from ours (clocks of two machines drift).
pub const REQUEST_PROOF_WINDOW_MS: i64 = 5 * 60 * 1000;

/// KT-2369 — whether a peer's `at_ms` is within the window around `now`. Any
/// i64 a peer sends is measured without overflow.
pub(crate) fn within_window(now: i64, at_ms: i64) -> bool {
    now.abs_diff(at_ms) <= REQUEST_PROOF_WINDOW_MS as u64
}

/// KT-2369 — what an HTTP P2P request presents instead of the secret.
pub struct PeerRequest<'a> {
    pub route: &'a str,
    pub from_invite_code: &'a str,
    pub subject: &'a str,
    pub nonce: &'a str,
    pub at_ms: i64,
    pub proof: &'a str,
}

/// [`crate::db::contacts::authenticate_peer`] for an HTTP P2P request: its proof must be made with
/// the contact's secret over this very request, within the time window, and is
/// accepted once.
pub fn authenticate_peer_request(
    conn: &rusqlite::Connection,
    request: &PeerRequest,
) -> anyhow::Result<crate::db::contacts::InviteAuth> {
    let now = chrono::Utc::now().timestamp_millis();
    let in_window = within_window(now, request.at_ms);
    let auth = crate::db::contacts::authenticate_peer_by(conn, request.from_invite_code, |key| {
        let expected = request_proof(
            key,
            request.route,
            request.from_invite_code,
            request.subject,
            request.nonce,
            request.at_ms,
        );
        proofs_equal(&expected, request.proof) && in_window
    })?;
    match auth {
        crate::db::contacts::InviteAuth::Accepted(contact)
            if !request_proof_fresh(request.proof, request.at_ms) =>
        {
            Ok(crate::db::contacts::InviteAuth::NotAccepted {
                pseudo: contact.pseudo,
                status: "replayed".into(),
            })
        }
        other => Ok(other),
    }
}

/// Route label a claim's proof is bound to.
pub const CLAIM_ROUTE: &str = "/api/disc/claim-by-token";
/// Route label a file fetch's proof is bound to.
pub const FETCH_FILE_ROUTE: &str = "/api/disc/fetch-file";

/// When this process started taking peer requests, in ms (`i64::MIN` until then).
static ACCEPTING_SINCE_MS: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(i64::MIN);

/// KT-2369 — called once the server starts: the replay cache below lives in
/// memory, so a proof made before this process started may have been seen by
/// the previous one, and is refused.
pub fn start_accepting_requests() {
    ACCEPTING_SINCE_MS.fetch_max(
        chrono::Utc::now().timestamp_millis(),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Whether a request proof is fresh and was never seen: each one is accepted
/// once, within the window, and only when made after this process started.
pub(crate) fn request_proof_fresh(proof: &str, at_ms: i64) -> bool {
    request_proof_fresh_since(
        proof,
        at_ms,
        ACCEPTING_SINCE_MS.load(std::sync::atomic::Ordering::Relaxed),
    )
}

fn request_proof_fresh_since(proof: &str, at_ms: i64, accepting_since: i64) -> bool {
    use std::sync::OnceLock;
    static SEEN: OnceLock<Mutex<HashMap<String, i64>>> = OnceLock::new();
    let now = chrono::Utc::now().timestamp_millis();
    if !within_window(now, at_ms) || at_ms < accepting_since {
        return false;
    }
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    seen.retain(|_, at| within_window(now, *at));
    seen.insert(proof.to_owned(), at_ms).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kt2445_a_socket_cannot_clear_a_newer_debt_for_the_same_contact() {
        let links = PeerLinks::default();
        links.owe_catch_up("c", 30);
        let writing = links.catch_up_debt("c").unwrap();
        links.owe_catch_up("c", 40);
        links.settle_catch_up("c", writing);
        let current = links.catch_up_debt("c").unwrap();
        assert_eq!(current.since(), 29);
        links.owe_catch_up("c", 20);
        links.settle_catch_up("c", current);
        let next = links.catch_up_debt("c").unwrap();
        assert_eq!(next.since(), 19);
        links.settle_catch_up("c", next);
        assert!(links.catch_up_debt("c").is_none());
    }

    #[test]
    fn a_contact_is_online_while_any_authenticated_socket_lives() {
        let links = PeerLinks::default();
        assert!(links.up("c", Side::Inbound));
        assert!(!links.up("c", Side::Outbound));
        assert!(!links.down("c", Side::Inbound));
        assert!(links.is_online("c"));
        assert!(links.down("c", Side::Outbound));
        assert!(!links.is_online("c"));
        assert!(!links.down("c", Side::Outbound));
    }

    #[test]
    fn a_new_outbound_proof_is_told_apart_from_a_repeated_one() {
        let links = PeerLinks::default();
        assert!(!links.outbound_proven("c", Some("h1")));
        assert!(links.prove_outbound("c", "h1"), "the first proof");
        assert!(links.outbound_proven("c", Some("h1")));
        assert!(!links.prove_outbound("c", "h1"), "the same pairing again");
        assert!(links.prove_outbound("c", "h2"), "a pairing made again");
        assert!(!links.outbound_proven("c", Some("h1")));
        assert!(links.outbound_proven("c", Some("h2")));
    }

    #[test]
    fn hmac_matches_rfc_4231() {
        // Test case 2.
        assert_eq!(
            hmac_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Test case 6: a key longer than the block.
        assert_eq!(
            hmac_hex(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            ),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn each_proof_needs_its_key_its_nonces_and_its_direction() {
        let key = crate::db::contacts::hash_secret(&crate::db::contacts::generate_secret());
        let other = crate::db::contacts::hash_secret(&crate::db::contacts::generate_secret());
        let (code, a, b) = ("kronn:A@127.0.0.1:1", new_nonce(), new_nonce());
        let proof = listener_proof(&key, code, &a, &b);
        assert!(proofs_equal(&proof, &listener_proof(&key, code, &a, &b)));
        assert!(!proofs_equal(&proof, &listener_proof(&other, code, &a, &b)));
        assert!(!proofs_equal(
            &proof,
            &listener_proof(&key, code, &new_nonce(), &b)
        ));
        assert!(!proofs_equal(
            &proof,
            &listener_proof(&key, code, &a, &new_nonce())
        ));
        assert!(
            !proofs_equal(&proof, &dialer_proof(&key, code, &a, &b)),
            "no reflection"
        );
        assert!(!proof.contains(&key));
    }

    #[test]
    fn the_window_holds_for_any_time_a_peer_sends() {
        let now = 1_800_000_000_000;
        let window = REQUEST_PROOF_WINDOW_MS;
        assert!(within_window(now, now));
        assert!(within_window(now, now - window));
        assert!(within_window(now, now + window));
        assert!(!within_window(now, now - window - 1));
        assert!(!within_window(now, now + window + 1));
        assert!(!within_window(now, i64::MIN));
        assert!(!within_window(now, i64::MAX));
        assert!(!within_window(i64::MIN, i64::MAX));
        // A peer's extreme times are refused, never a panic.
        assert!(!request_proof_fresh("kt2369-min", i64::MIN));
        assert!(!request_proof_fresh("kt2369-max", i64::MAX));
    }

    /// KT-2369 — the replay cache is lost on a restart: a proof made before
    /// this process started is refused, one made after is accepted once.
    #[test]
    fn a_proof_made_before_this_process_started_is_refused() {
        let now = chrono::Utc::now().timestamp_millis();
        assert!(!request_proof_fresh_since(
            "kt2369-before",
            now - 1_000,
            now
        ));
        assert!(request_proof_fresh_since("kt2369-after", now, now - 1_000));
        assert!(!request_proof_fresh_since("kt2369-after", now, now - 1_000));
    }

    #[test]
    fn a_request_proof_is_accepted_once_and_only_while_fresh() {
        let now = chrono::Utc::now().timestamp_millis();
        let proof = request_proof("k", "/api/disc/fetch-file", "kronn:A@h:1", "f1", "n", now);
        assert!(request_proof_fresh(&proof, now));
        assert!(!request_proof_fresh(&proof, now), "a replay is refused");
        let other = request_proof("k", "/api/disc/fetch-file", "kronn:A@h:1", "f1", "m", now);
        assert_ne!(proof, other, "the nonce makes each request its own");
        let stale = now - REQUEST_PROOF_WINDOW_MS - 1;
        let old = request_proof("k", "/api/disc/fetch-file", "kronn:A@h:1", "f1", "n", stale);
        assert!(!request_proof_fresh(&old, stale));
    }
}
