# P2P contact pairing: per-contact secrets (KT-1650)

Status: shipped. Found by KT-1597, see
[the invite-code gotcha](../gotchas/contact-invite-code-not-a-secret.md).

## Owner decision (2026-11-10)

- **Existing contacts RE-PAIR.** There is no compatibility with older peers and
  no migration of the old pairing: a peer that does not present the per-contact
  secret is refused. Almost nobody uses the feature today, so breaking old
  pairings is accepted.
- **The refusal says how to re-pair, to both sides.** The text is one constant
  per transport: `PEER_REFUSED` for HTTP routes, `WS_REFUSED_REASON` for the
  WebSocket close reason (123 bytes at most on the wire), `REPAIR_HINT` in the
  operator's own log. [src: file: backend/src/db/contacts.rs:85]
  [src: file: backend/src/db/contacts.rs:91]
- **Later (KT-1242, P2P agents post-1.0):** other people's agents will give their
  view inside a discussion. The design below keeps that open (per-contact
  identity, an authenticated channel, room membership checked per write) and
  builds none of it: no room-scoped grant, no agent identity on the wire.

## The problem

The invite code is `kronn:pseudo@host:port`, public and deterministic. It used to
be the only credential of a contact, so anyone who knew a pseudo and an address
could pass the WS presence, `claim-by-token`, `fetch-file` and the FileAttached
host resolution as that contact.

## The design

Each paired contact carries **two** random secrets, one per direction, like a
password and its verifier:

| Column (`contacts`) | Holds | Used for |
|---|---|---|
| `inbound_secret_hash` | SHA-256 (hex) of the secret the peer must present to us | verifying the peer; the clear value is never kept |
| `outbound_secret` | the secret we present to the peer | sending it; it must be clear to be sent, never listed nor returned by an API |

A secret is 256 bits from the OS RNG, hex-encoded
[src: file: backend/src/db/contacts.rs:101]; it is never derived from the invite
code or any public value. It is compared as two SHA-256 digests in constant time
[src: file: backend/src/db/contacts.rs:123]. Migration 297 adds the columns and
the offer table. [src: file: backend/src/db/sql/297_contact_pairing_secrets.sql:1]

### Pairing flow

```mermaid
sequenceDiagram
    participant B as Bob (Settings > Identity)
    participant A as Alice (Contacts > Add)
    B->>B: POST /api/contacts/pairing-offer -> kronn:Bob@host:port#S1 (S1 kept as a hash, 7 days, single use, 20 unbound at most)
    B-->>A: S1 out of band (the operator copies the pairing code)
    A->>A: POST /api/contacts {invite_code: pairing code}
    A->>B: POST /api/contacts/pair {from_invite_code, offer_secret: S1, reverse_secret: S2}
    B->>B: ONE transaction: live offer S1? new contact (or the contact S1 was issued for)? store hash(S1) as inbound, S2 as outbound, delete S1 (exactly 1 row)
    B-->>A: ok
    A->>A: store S1 as outbound, hash(S2) as inbound, status accepted
```

- The operator who generates a pairing code consents to the contact: the
  contact it creates is `accepted` at once, on both sides.
  [src: file: backend/src/api/contacts.rs:34]
  [src: file: backend/src/api/contacts.rs:59]
  [src: file: backend/src/api/contacts.rs:221]
- `/api/contacts/pair` is auth-exempt (the caller has no token yet) and gated
  only on a live pairing code. [src: file: backend/src/lib.rs:755]
- **An offer pairs a NEW contact only, unless it was issued for an existing
  one.** `contact_pairing_offers.contact_id` (migration 298) is set when the owner
  re-pairs a `needs_repair` contact from its sidebar entry ("Re-pair" calls
  `pairing-offer` with the contact id). `accept_pairing` then refuses: an
  unbound offer that meets an existing contact (any status), a bound offer whose
  `from_invite_code` is not exactly that contact, a paired or refused contact. So
  a live offer can never rebind another contact's row (its id, shared
  discussion memberships, context files) to the secrets of whoever holds it.
  Deleting a contact drops the offers issued for it.
- **Re-pair in place (KT-2370).** Re-pair is offered on every contact but a
  refused one, a paired one included: when only the other side lost the
  pairing, the side that still lists it issues the code, and the other side's
  Add contact pairs its own row in place. Either way both rows keep their id and
  their shared discussions; `replace_pairing_secrets` swaps the secrets only if
  they are still the ones read when the pairing started.
- **A deleted contact leaves a marker (KT-2370).** Its discussions keep
  `deleted-contact:<invite code>` in place of its id: nothing reaches it, and
  the sharing panel names it with what to do. A pairing never gives them back
  by itself: the invite code is public, so whoever pairs under it would inherit
  the rooms and their history. Whoever redeems a pairing code also chooses the
  address it gives, so the pairing alone proves nothing about who answers at
  the deleted contact's address. The anchor is the one the deleted contact had:
  this side dials the address of the code, and the new pairing holds there
  (`PeerLinks::prove_outbound`, recorded by the dialer after the listener's
  proof). Only then does the contact's sidebar entry offer the markers back,
  and `give_back_checked` refuses before that (`give_back_unproven`), on the
  server, whatever the interface shows. The offer waits on the entry: the
  `paired` event opens nothing. The dialog says that an invite code is public
  and shows the address the rooms go to. Giving them back is a share, so it
  asks for the authenticator code. Until then the markers stay, and deleting
  that new contact leaves them as they are.
- **The code names an address Kronn listens on (KT-2370).** Natively Kronn binds
  loopback, so the code says `127.0.0.1` (or `[::1]`) and pairs two instances of
  one machine with nothing set. Another machine reaches it only through a
  declared TLS proxy, whose code is `kronns:`; a LAN address nobody listens on is
  never advertised. The side that handed out the code is told when it is used.
- **A bound offer cannot be evicted or crowded out.** Issuing an offer bound to a
  contact first deletes the earlier offers bound to that same contact (at most
  one live bound offer per contact, so repeated Re-pair clicks never pile up).
  The 20-offer cap applies to UNBOUND offers only: it evicts the oldest unbound
  ones, never a bound one, and bound offers do not count against it (they are
  bounded by the contact count).
- **Every write is conditional and transactional.** `set_pairing_secrets` only
  updates a contact with no secrets that is not `refused`, and says whether a
  row changed. `accept_pairing` (accepting side) runs find offer, insert contact,
  set secrets and delete offer in one SQLite transaction; the offer must delete
  exactly one row, anything else rolls back and refuses, so single use is
  enforced by the write and not by the earlier read. `complete_outbound_pairing`
  (initiating side, after the peer answered) re-checks the contact in its own
  transaction: a contact paired, refused, deleted or created meanwhile is not
  overwritten and the operator is told to ask for a new code.
- A bare invite code (an address) is refused by `POST /api/contacts` with the way
  to get a pairing code, and nothing is stored. Every refusal of that route
  carries an `error_code` (`contact_*`) the interface words in its language. A pairing needs the network: an
  unreachable peer or P2P off stores nothing.
- The secrets travel once, in that pairing request; every later exchange
  carries a proof made with them instead (below). That request is in clear
  unless the transport carries TLS; Kronn already refuses to be exposed on
  plain HTTP beyond loopback (see [auth and TLS](../operations/auth-and-tls.md)).

### Two machines: the P2P switch and the TLS proxy (KT-2370)

User guide: [contacts and shared discussions](../guides/contacts-and-shared-discussions.md#2-the-network).

- **The P2P switch.** `server.p2p_enabled` (Settings › Identity › « Accept P2P
  connections »), off by default. While it is off no contact is dialled,
  `/api/ws` admits no peer, open peer links end, and pairing, `claim-by-token`
  and `fetch-file` are refused.
- **One machine needs nothing.** Natively Kronn binds loopback and its code names
  it (`kronn:pseudo@127.0.0.1:port`), so two instances of one machine, each with
  its own port and data directory, pair as they are.
- **Plain `kronn:` is loopback only (round 3b, owner decision).** A plain code
  is dialled, and paired with, only when its host is a loopback address
  (127.0.0.0/8, `::1`, `localhost`): between machines the pairing request
  carries the secrets and the link carries the rooms, both readable and
  forgeable on the network. `POST /api/contacts` refuses a plain address on the
  network (`contact_plain_address`, with the fix: declare a TLS proxy and use
  its `kronns:` code), the `pair` receiver refuses one, and the dialer skips a
  stored one (`db::contacts::dialable_base_url`). `GET /api/contacts` gives
  each contact its `transport` (`protected`, `plain_allowed`,
  `plain_refused`), and the sidebar says what applies.
  - **Opt-in:** `KRONN_ALLOW_PLAIN_CONTACTS=1` in Kronn's environment keeps plain
    `kronn:` on the LAN as before. The contact then shows « unencrypted »: its
    messages can be read and forged on the network.
- **Two machines go through a declared TLS proxy.** Kronn serves no TLS: another
  machine reaches it only through a proxy on the same machine that terminates
  TLS and forwards WebSocket upgrades (`tailscale serve --bg 3140`, nginx,
  Caddy). Declaring its public origin (Settings › Identity › « TLS proxy in front
  of Kronn », or `KRONN_TLS_TERMINATED_BY_PROXY=1` with `KRONN_PUBLIC_ORIGIN` in
  Docker) does three things:
  - the invite and pairing codes start with `kronns:` and name the proxy, which
    peers dial with `https://` and `wss://`;
  - Kronn keeps listening on loopback;
  - a loopback caller is no longer taken for the owner, since every proxied
    request comes from loopback (`net_expose::loopback_peer_is_owner`): the
    access token is required on every request. Saving the declaration asks for
    the authenticator code when one is enrolled.
- **The exposure switch is not needed.** « Allow connections from other devices »
  is refused natively without a declared proxy; with one, Kronn binds loopback
  whether it is on or off.
- **Certificates.** Pairing over HTTPS and the peer socket over WSS both
  use the [platform verifier](https://docs.rs/rustls-platform-verifier/latest/rustls_platform_verifier/trait.BuilderVerifierExt.html)
  (KT-2363). The socket passes its own TLS configuration to the connector.
  The peer's certificate must be trusted by the system running Kronn and
  valid for the dialled host. Failure to load the verifier fails the connection.
  [src: file: backend/src/core/ws_client.rs:156-173#peer_connector]

### The link: a handshake bound to fresh nonces (KT-2369)

Both sides prove they hold the pairing before anything else crosses the
socket, and neither secret ever does. Both Kronn need 0.15.4 or later.

```mermaid
sequenceDiagram
    participant D as Dialer (Alice, ws_client)
    participant L as Listener (Bob, /api/ws)
    D->>L: PeerHello {from_invite_code, nonce Na, protocol 2}
    L->>D: PeerChallenge {nonce Nb, proof_L}
    Note over L: an unknown code gets a decoy of the same shape
    D->>D: proof_L checked with the hash Alice keeps of Bob's secret
    Note over D: a wrong proof closes the socket: nothing else was sent
    D->>L: PeerProof {proof_D}
    L->>L: proof_D checked with the hash Bob keeps of Alice's secret, then every admission check
    L->>D: PeerWelcome
    Note over D,L: only now: presence, catch-up, room traffic, both ways
```

- **The proofs.** `proof_L = HMAC-SHA256(H(Bob's secret), "kronn-p2p-listener" | code | Na | Nb)`
  and `proof_D = HMAC-SHA256(H(Alice's secret), "kronn-p2p-dialer" | code | Na | Nb)`,
  where H is SHA-256 and the fields are length-prefixed. Each side keys its
  proof with the hash of its own secret, which is exactly what the other side
  stores: the stored hash checks the proof, and the clear secret stays home.
- **Each proof answers one nonce of its verifier.** The dialer checks `proof_L`
  against the `Na` it just drew, the listener checks `proof_D` against the `Nb`
  it just drew (256 bits each, from the OS RNG): a proof recorded on one socket
  is refused on any other.
- **Nothing before the proof.** Until `PeerWelcome`, the dialer sends only its
  hello and its proof, and drops every frame it receives; the listener relays
  nothing and ingests nothing. Each side gives the handshake 10 seconds, and
  ends it at the deadline even while frames keep arriving.
- **Admission keeps every check.** P2P on, the contact `accepted`, the hello
  rate limit (every hello is charged, an old-protocol hello and a stray proof
  included, and an admission gives its charge back, so a known code and an
  unknown one reach the limit alike), no oracle: an
  unknown code, a wrong proof and a contact that is not accepted end the same
  way, close code 4401 with the re-pair instruction. The one exception is a
  contact to re-pair whose proof holds: it is restored and admitted (see
  « A refusal proves nothing » below).
- **A re-pair closes the old sockets.** Admission pins the hash it checked. A
  pairing in place (`pair`, or Add contact on a listed contact) broadcasts a
  contact change; each open socket of that contact compares its pin with the
  stored hash and closes at once when it changed.
- **An older peer is told to update.** A hello with `protocol` below 2, or a
  0.15.3 `Presence` carrying a code, gets close code 4426 and « Both Kronn need
  0.15.4 or later for contacts: update this Kronn to reconnect ». There is no
  compatibility path.

### Requests between peers

`claim-by-token` and `fetch-file` carry no secret either: the body has `at_ms`,
a fresh `nonce` and `proof = HMAC-SHA256(H(own secret), route | code | subject |
nonce | at_ms)`, where the subject is the join token or the file id. The
receiver checks it with the hash it stores, accepts it within five minutes of
its own clock, and once only. A proof made before the receiving process
started is refused too, so a restart, which empties the replay cache, opens no
replay window. A body without a proof gets the 0.15.4 refusal, before any
other check.

**The answer is proved too (round 3c).** Whatever listens at a contact's
address could otherwise answer in its place: inject a file, or make the caller
create or bind a copy to a `shared_id` of its choosing. Each answer of these
two routes carries `proof = HMAC-SHA256(H(responder's secret),
"kronn-p2p-response" | route | request nonce | digest)`, where the digest is
the SHA-256 of `"kronn-p2p-answer"` and the answer's fields (for a file, the
SHA-256 of its bytes). The caller holds that hash as its stored inbound hash,
checks the proof in constant time before it reads anything else from the body,
and drops an answer without one: logged, nothing stored. The labels keep it
apart from the request and handshake proofs, and the request nonce ties it to
the one request.

| Route | Check |
|---|---|
| WS handshake | the proofs above; admission then holds the **contact id**, never the code |
| `POST /api/disc/claim-by-token` | the request proof; it joins a room already shared with that contact. With no authenticator enrolled on the host, a valid join code claimed by an accepted contact shares the room with it, as in 0.15.3 (owner rule); with one enrolled it never widens a share, and the refusal is coded `room_not_shared` |
| `POST /api/disc/fetch-file` | the request proof, then the entitlement re-checks on the contact id |
| FileAttached host resolution | the host is the authenticated peer the frame came from, not the `from_invite_code` it carries |
| Outbound (WS client, claim, fetch) | the contact's own proofs; a contact without secrets is neither dialled nor asked |

`authenticate_peer` is the only function that turns a code into a contact for a
peer, and it needs a proof made with the secret. `PeerAuth` has a single
variant, the contact id, so no public-code path remains.

### Presence, edits and delivery (KT-2369)

- **Online means an authenticated link.** A contact is online while a socket
  whose handshake completed is open: an inbound one whose dialer proved the
  pairing, or an outbound one whose listener proved it and welcomed us.
  `GET /api/contacts/{id}/ping` reads that state; it never probes the peer's
  `/api/health`, which answers for anyone.
- **A refused dial is never online.** Two refusals in a row (close code 4401,
  or a listener whose proof fails) turn the contact to `needs_repair`, and the
  interface says what to do. A socket whose handshake completed and that the
  peer then closes with 4401 turns it at once, unless the contact was paired
  again since that socket opened: only a deletion closes one so. Such a close
  on an older pairing counts as no refusal at all.
- **A refusal proves nothing, a proof does.** A peer that deleted us and
  something else answering at its address refuse the same way. So a contact to
  re-pair that still holds both secrets is still dialled: after five minutes,
  then twice as long each time up to an hour, since each dial announces this
  side's invite code (at once when a re-pair accepts it meanwhile, checked
  every five seconds), and admitted when it dials us: a handshake whose proof holds restores it to `accepted` on either side
  (`ContactChange::Restored`). A contact that never had secrets, or one
  re-paired since with new ones, cannot prove anything and stays to re-pair.
  That recheck says so in its hello (`recheck`): the side that deleted us
  records no contact request from it, else a declined request would come back
  every five minutes.
- **A peer edits only its own messages.** Each message a contact delivered keeps
  its origin (`messages.origin_contact_id`, migration 322); a `MessageRevised`
  from anyone else is refused, and this side offers no edit on it.
- **A message that does not arrive says so.** The receiver answers a message it
  refuses with `DeliveryRefused` on the same socket, with its reason
  (KT-2409): `not_member`, the sender is not a member there, or `not_stored`,
  it could not save the message. A reason only a newer Kronn sends is kept as
  `unknown`, never guessed. Its WARN names the room, the message id and
  the SQLite code, never the text. Only a failed write is `not_stored`: a
  database error before the sender's membership is known closes the socket
  with no answer and a WARN of its own; the next link with that
  contact, whichever side dials, asks for the messages newer than the newest
  one held. A member whose contact is gone or not
  dialled is recorded too. The sender keeps the mark and its reason in
  `message_undelivered` (migration 327), and the message shows « not
  delivered to » that member; a storage failure says to send it again. The
  default `not_member` gives way once to a stated reason, never back: a
  refusal that changes nothing is neither written nor announced. A refusal
  never waits for a peer that stopped reading: up to 200 answers wait for it
  (twice the mirror checks a link sends), and past that it is dropped. No
  answer repeats an id longer than 128 characters. Deleting a contact closes
  its sockets at once (`ContactChange::Deleted`) with 4401, after the answers
  queued for it, then reads what the peer still sends until its own close, for
  2 s and 16 MB at most: a socket dropped with frames unread is reset, and the
  reset can erase the close before the peer reads it. A refused handshake has
  nothing in flight and is closed at once. A chat message read before the
  close is written is refused as `not_member`; one that crosses the close is
  lost unmarked. The peer turns the contact to re-pair before its link reads
  offline, so what it writes next is marked not delivered. A contact turned
  to re-pair is closed with no code, since proving the pairing again restores
  it. Only a chat message from a revoked contact is answered: an answered sync
  request would read as a withdrawn share.
- **Grants ask for the code.** With an authenticator enrolled, generating a
  pairing code, adding a contact, sharing a discussion and giving a deleted
  contact's discussions back ask for it once. Each handler validates the whole
  request first and asks for the code last, so a refused grant spends no code;
  a bridge token is refused on these routes even with a code, since granting
  another Kronn access is a person's act. A join code an agent mints shares
  nothing: `claim-by-token` joins only a room already shared with the caller.
  Deleting a contact, a ping, unsharing and the peer's own `pair` route stay
  open.
- **A peer's edit stays its own.** A revision a contact sends drops only the
  later messages that same contact wrote; local messages and other members'
  messages stay. Messages of a shared room stored before 0.15.4 have no known
  author: neither side edits them.
- **Names come from the contact list.** A message, a presence and a received
  room's title show the pseudo stored for the admitted contact, never the one a
  frame carries; a received title is capped and stripped of control
  characters, and a peer cannot pass a message as a system message or as the
  local agent's. The host of a received room marks a message it relays for
  another member with that author's code (`relayed_author_code`); a message
  without it is the host's own, under the name stored for the host even after
  it renamed itself or moved. A relayed message is always marked as relayed,
  since invite codes are public: « Alice (via Hugo) », under the name stored
  here when the author is one of this side's contacts, else under the host's
  word, and its tooltip names the host that relayed it. A member of a room
  hosted here speaks only for itself. A contact named « Orchestrateur » is
  never shown as this side's orchestrator.

### Old contacts, imports

- The migration moves every `accepted` / `pending` contact without secrets to
  status `needs_repair`: the row (and so its shared discussions, which point at
  the contact id) stays, but it is neither dialled nor admitted.
  [src: file: backend/src/db/contacts.rs:66]
- To re-pair such a contact, the owner clicks Re-pair on its sidebar entry: that
  issues a pairing code bound to the contact and shows it; the other side pastes
  it in Add contact and the row is paired in place (same id, same shared
  discussions). Pasting a pairing code for such a contact on the initiating side
  pairs it in place too, but the accepting side needs a code issued for it, so
  both sides must take part. The sidebar shows a "re-pair" badge.
- An export never carries secrets, so an import brings accepted contacts back as
  `needs_repair`.
- Incoming contact requests (an unknown code at Presence) are unchanged: they
  only tell the operator someone wants to connect; pairing needs a pairing code.

### Limits

- **Owner-trust model of the offer.** Whoever holds a live unbound offer chooses
  the host the new contact is dialled at (the `from_invite_code` of the request
  becomes its address; a bound offer keeps the row's own address). The offer is a secret the owner hands to the intended peer;
  a leaked offer is single use, valid 7 days, and revocable by not using it (it
  is also dropped when the contact it was issued for is deleted). It cannot
  rebind an existing contact unless it was issued for that one. Whoever holds an
  offer issued for a contact can still present themselves as that contact (same
  invite code), so give it to that peer only.
- A pairing we start whose final write is refused (the contact changed while the
  peer was asked) leaves the peer holding our secret: re-pair from either side.

- The two secrets are not rotated on their own; a re-pair replaces them, and
  deleting the contact is the revocation.
- A pairing request whose answer is lost leaves the offer spent on the accepting
  side: re-pair from either side.
- The proofs authenticate the peers, not the content: on a plain-HTTP path a
  reader still sees the room traffic once the link is up. That is why TLS is
  mandatory beyond loopback.
- **Residual, `KRONN_ALLOW_PLAIN_CONTACTS=1`.** With the opt-in, a plain link
  between machines carries the pairing secrets and the rooms in clear: whoever
  is on the path reads them, can pair in a peer's place and forge its
  messages. The contact shows « unencrypted »; the fix is a TLS proxy.
- **Residual, accepted: an impostor can demote a contact.** Something answering
  at a contact's address while the contact is down (another process, a
  reassigned address) refuses the link twice and turns the contact to
  « re-pair ». It gains nothing: the next dial whose proof holds restores the
  contact, within the recheck wait. With plain `kronn:` on loopback only, only
  a process of the same machine can do it.
