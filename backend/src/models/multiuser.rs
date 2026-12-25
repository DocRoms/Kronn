// Multi-user / P2P concerns: contacts (peer Kronn instances) and the
// real-time WebSocket protocol used to exchange presence + chat + batch
// progress events between them.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// KT-2370 — a discussion a deleted contact was a member of, offered back to
/// the contact paired again under its invite code.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct FormerRoom {
    pub discussion_id: String,
    pub title: String,
}

/// KT-2370 — the discussions offered back to one contact.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct FormerRooms {
    pub contact_id: String,
    pub rooms: Vec<FormerRoom>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Contact {
    pub id: String,
    pub pseudo: String,
    pub avatar_email: Option<String>,
    pub kronn_url: String,
    pub invite_code: String,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// KT-2369 — how a contact's address is reached, for the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ContactTransport {
    /// TLS (`kronns:`), or this same machine.
    Protected,
    /// Plain to another machine, dialled because of `KRONN_ALLOW_PLAIN_CONTACTS`:
    /// its messages can be read and forged on the network.
    PlainAllowed,
    /// Plain to another machine: not dialled.
    PlainRefused,
}

/// KT-2369 — a contact as the contact list shows it.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ContactView {
    #[serde(flatten)]
    pub contact: Contact,
    pub transport: ContactTransport,
}

#[derive(Debug, Deserialize)]
pub struct AddContactRequest {
    pub invite_code: String,
}

/// Result of adding a contact, with optional diagnostic hint for unreachable peers.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct AddContactResult {
    pub contact: Contact,
    /// Human-readable hint explaining why the contact is pending (network mismatch, etc.)
    pub warning: Option<String>,
}

/// Network info for multi-user connectivity.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct NetworkInfo {
    /// Detected Tailscale IPv4 address (100.x.x.x), if available.
    pub tailscale_ip: Option<String>,
    /// The host used in invite codes (domain > tailscale > host).
    pub advertised_host: String,
    /// Backend port.
    pub port: u16,
    /// Configured domain, if any.
    pub domain: Option<String>,
    /// All detected network IPs (tailscale, vpn, lan).
    pub detected_ips: Vec<crate::core::tailscale::DetectedIp>,
}

/// The per-contact pairing secret a peer older than 0.15.4 puts in its
/// Presence frame (KT-1650). It is never checked any more: that peer is told
/// to update (KT-2369). `Debug` prints `***REDACTED***` so a logged frame
/// never shows it (KT-2043).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PairingSecret(String);

impl PairingSecret {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Forget the secret, e.g. before the frame is relayed to the local bus.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl std::ops::Deref for PairingSecret {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl From<String> for PairingSecret {
    fn from(secret: String) -> Self {
        Self(secret)
    }
}

impl From<&str> for PairingSecret {
    fn from(secret: &str) -> Self {
        Self(secret.to_owned())
    }
}

impl std::fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() {
            "\"\""
        } else {
            "\"***REDACTED***\""
        })
    }
}

/// Real-time message exchanged between Kronn instances via WebSocket.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsMessage {
    /// Presence announcement: a peer is online or offline.
    Presence {
        from_pseudo: String,
        /// The sender's public address. It names the contact; it proves nothing.
        from_invite_code: String,
        /// What a peer older than 0.15.4 sent as its pairing secret. Never sent
        /// by this version, never read: such a peer is told to update.
        #[serde(default, skip_serializing_if = "PairingSecret::is_empty")]
        #[ts(skip)]
        from_secret: PairingSecret,
        online: bool,
    },
    /// Heartbeat ping (sent by client).
    Ping {
        timestamp: i64,
    },
    /// Heartbeat pong (reply to ping).
    Pong {
        timestamp: i64,
    },
    /// Chat message in a shared discussion.
    ChatMessage {
        shared_discussion_id: String,
        message_id: String,
        from_pseudo: String,
        from_avatar_email: Option<String>,
        from_invite_code: String,
        content: String,
        timestamp: i64,
        /// Author role + agent identity, so a federated AGENT reply lands as
        /// an Agent message (with its CLI name) on the peer instead of a
        /// generic "User". `#[serde(default)]` keeps frames from an older peer
        /// (no field on the wire) decoding to the historical behaviour
        /// (role=User, agent_type=None).
        #[serde(default)]
        role: crate::models::MessageRole,
        #[serde(default)]
        channel: crate::models::MessageChannel,
        #[serde(default)]
        agent_type: Option<crate::models::AgentType>,
        /// Every explicitly addressed agent, in author text order. Empty on
        /// older peers; receivers then fall back to the legacy single target.
        #[serde(default)]
        target_agents: Vec<crate::models::AgentType>,
        /// Durable target identities. Empty on older peers; receivers derive
        /// one-shot targets from `target_agents` in that case.
        #[serde(default)]
        targets: Vec<crate::models::MessageTarget>,
        /// Durable link to the message this one replies to. Optional for wire
        /// compatibility with peers older than migration 095.
        #[serde(default)]
        reply_to_message_id: Option<String>,
        /// KT-2369 — set by a host on a message it relays for another member:
        /// that author's code as the host stores it (empty once deleted).
        /// Absent, the message is the sender's own, whatever code it carries.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        relayed_author_code: Option<String>,
    },
    /// Atomic edit/resend event for a shared discussion. This is distinct from
    /// `ChatMessage`: it updates an existing User projection and tombstones
    /// trailing replies while consuming a fresh local cursor on every mirror.
    MessageRevised {
        shared_discussion_id: String,
        event_id: String,
        target_message_id: String,
        previous_content_hash: String,
        expected_revision: String,
        revision: String,
        content: String,
        #[serde(default)]
        target_agent: Option<crate::models::AgentType>,
        #[serde(default)]
        target_agents: Vec<crate::models::AgentType>,
        #[serde(default)]
        targets: Vec<crate::models::MessageTarget>,
        idempotency_key: String,
        from_pseudo: String,
        from_invite_code: String,
    },
    /// Invitation to join a shared discussion.
    DiscussionInvite {
        shared_discussion_id: String,
        title: String,
        from_pseudo: String,
        from_invite_code: String,
    },
    /// Catch-up request sent to a peer on (re)connect: "re-send me every
    /// message in this shared discussion newer than `since_timestamp`". The
    /// peer answers by re-broadcasting the missing messages as `ChatMessage`s
    /// (idempotent on message_id). This is how a peer that was OFFLINE while
    /// messages were posted eventually becomes consistent — without it, those
    /// messages were lost forever (no outbox, fire-and-forget broadcast).
    DiscSyncRequest {
        shared_discussion_id: String,
        /// Unix-millis of the newest message the requester already has for this
        /// shared disc (0 if none). The responder sends everything strictly
        /// newer.
        since_timestamp: i64,
    },
    /// A file/doc is attached to a federated message. Federation is otherwise
    /// text-only, so without this a `context_file` (uploaded attachment or a
    /// generated PDF/DOCX) pinned to a shared-disc message never reaches the
    /// peer. The receiver fetches the binary from the host via the authenticated
    /// `POST /api/disc/fetch-file` endpoint (resolving `from_invite_code` to the
    /// host URL), stores it locally and links it to the SAME `message_id` /
    /// `file_id` (both are stable across instances). Idempotent on `file_id`.
    FileAttached {
        shared_discussion_id: String,
        message_id: String,
        file_id: String,
        filename: String,
        mime_type: String,
        size: i64,
        /// The HOST's invite code — the receiver resolves it to a contact URL to
        /// fetch the binary from.
        from_invite_code: String,
        /// F15+ — UI hint. The receiver emits this LOCALLY twice: `pending:true`
        /// the moment the announcement arrives (front shows "downloading…") and
        /// `pending:false` once the binary is stored (front shows the file). The
        /// cross-wire announcement carries `false` (default); only the receiver's
        /// own local emits use it. `#[serde(default)]` for old-peer compat.
        #[serde(default)]
        pending: bool,
    },
    /// Local UI invalidation emitted when context files are pinned to a
    /// message after that message was created (for example by `disc_append`).
    /// It deliberately carries local discussion ids and is never relayed to a
    /// peer; shared-disc binaries use `FileAttached` above.
    ContextFilesChanged {
        discussion_id: String,
        message_id: String,
    },
    /// A batch WorkflowRun finished (all child discussions are done).
    /// Sent by the backend to the frontend so the sidebar badge and any
    /// open batch monitors update live.
    BatchRunFinished {
        run_id: String,
        /// Id of the child discussion whose completion triggered the final tick.
        /// The frontend uses it to clear its per-disc `sendingMap` spinner, since
        /// batch children are fire-and-forget (no SSE stream consumer on the client
        /// to drive the usual cleanup path).
        discussion_id: String,
        batch_name: Option<String>,
        batch_total: u32,
        batch_completed: u32,
        batch_failed: u32,
    },
    /// Progress update for a running batch (child disc just finished).
    /// Fires on every child completion so the sidebar pill can tick live.
    BatchRunProgress {
        run_id: String,
        /// Id of the child discussion that just completed — frontend uses it to
        /// clear the per-disc sendingMap indicator.
        discussion_id: String,
        batch_total: u32,
        batch_completed: u32,
        batch_failed: u32,
    },
    /// A batch child discussion's agent run just STARTED. Symmetric to
    /// `BatchRunProgress` (which fires on completion). Batch children run
    /// server-side with no SSE consumer on the client, so without this signal
    /// the per-disc `sendingMap` is never set to `true` and an in-flight child
    /// shows no "agent working" spinner. The frontend flips `sendingMap[disc]`
    /// on so the sidebar pill + open chat view render the in-progress state;
    /// `BatchRunProgress` / `BatchRunFinished` clear it on completion.
    BatchRunChildStarted {
        run_id: String,
        /// Id of the child discussion whose agent run is starting.
        discussion_id: String,
    },
    /// A batch child is CREATED but not yet running (throttled by
    /// the batch semaphore, waiting its turn). Emitted up-front for every
    /// child so the sidebar can show a distinct "en file" state instead of
    /// the same spinner as a truly-running child (the old behaviour lit all
    /// N as "started" at once — 23 identical loaders for a 23-item batch).
    /// Cleared/replaced by `BatchRunChildStarted` when the agent actually
    /// begins, then `BatchRunProgress`/`Finished` on completion.
    BatchRunChildQueued {
        run_id: String,
        discussion_id: String,
    },
    /// 0.8.2 — Linear workflow run state change. Fires on each step
    /// transition (StepStart, StepDone) AND every status flip (Running
    /// → WaitingApproval, → Success, → Failed, → Cancelled). Open
    /// WorkflowDetail panels listen and refetch the run so the user
    /// sees the live gate appear without refreshing the page.
    /// Different from `BatchRunProgress` which is fan-out specific.
    WorkflowRunUpdated {
        run_id: String,
        workflow_id: String,
        status: String,
        /// Index of the currently-running (or just-completed) step. -1 when
        /// the run starts and no step is in flight yet.
        step_index: i32,
        total_steps: u32,
        /// Step name at `step_index`, or null when between steps.
        current_step: Option<String>,
    },
    SharedRunUpdated {
        run_id: String,
    },
    /// Broadcast once at backend boot when `recover_partial_responses`
    /// resurrected in-flight agent responses that were cut short by a
    /// restart. Each id in the list got a new Agent message with an
    /// "interrupted" footer — the frontend refetches those discs + toasts
    /// the user so they don't resend their prompt on top of a silently
    /// recovered conversation.
    PartialResponseRecovered {
        discussion_ids: Vec<String>,
    },
    /// Broadcast once at backend boot when `reconcile_awaiting_agents`
    /// found discussions that were owed an agent run which never started before
    /// a restart (queued batch child, or an auto-reply never spawned). Each id
    /// got an "interrupted" notice message — NOT a re-spawn (an interruption
    /// may be deliberate). The frontend refetches those discs + toasts the user
    /// so they can relaunch if they want.
    AgentRunsInterrupted {
        discussion_ids: Vec<String>,
    },
    /// Broadcast when an audit pipeline reaches its end, whatever the
    /// outcome. The audit may have been launched from another page or from
    /// the MCP bridge — without this the UI goes quiet and the user can't
    /// tell "finished clean" from "finished, needs attention". `status`
    /// mirrors the DB row: `complete` or `interrupted` (warned steps listed).
    AuditFinished {
        project_id: String,
        status: String,
        last_completed_step: u32,
        total_steps: u32,
        warned_steps: Vec<u32>,
        discussion_id: Option<String>,
    },
    /// A discussion reply's live progress (KT-1108), coalesced by its run.
    /// Local only: never relayed to a peer.
    AgentRunProgress {
        discussion_id: String,
        /// The durable dispatch the run executes, when it has one.
        dispatch_id: Option<String>,
        trigger_message_id: Option<String>,
        agent_type: super::AgentType,
        /// One launch; a retry of the same dispatch gets another.
        run_id: String,
        /// When the launch started: the latest attempt of a dispatch is the one shown.
        started_at: DateTime<Utc>,
        /// Increases with every frame of one run.
        seq: u32,
        progress: super::AgentRunProgress,
    },
    /// A workflow step started, ended or retargeted what it shows in this
    /// discussion's room (KT-1252): the open room re-reads its detail at once
    /// instead of waiting for its poll. Local only: never relayed to a peer.
    WorkflowStepRoomChanged {
        discussion_id: String,
    },
    /// The allowed embed sites changed: open tabs re-read the list. Carries
    /// no origin. Local only: never relayed to a peer.
    EmbedOriginsChanged,
    /// A Page's datasets changed: open views of that Page re-read it at once
    /// instead of waiting for their poll (KT-1030). Local only.
    LivePageDataChanged {
        page_id: String,
        data_revision: u64,
    },
    /// KT-2401 — an authenticated host took back a share. The routing key
    /// exists only on the host's internal bus. Neither side puts its local
    /// contact id on the wire, and a received notice has no onward target.
    ShareWithdrawn {
        shared_discussion_id: String,
        #[serde(skip)]
        target_contact: Option<String>,
    },
    /// KT-2369 — sent back on the socket a chat message arrived on, when the
    /// receiver refused it. Peer to peer only: never on the local bus, never
    /// relayed.
    DeliveryRefused {
        shared_discussion_id: String,
        message_id: String,
        /// KT-2409 — why; a peer that sends none refused a non-member.
        #[serde(default)]
        reason: DeliveryRefusal,
    },
    /// KT-2369 — a message of `discussion_id` did not reach the member named
    /// `pseudo` (empty for a deleted contact). Local only.
    MessageNotDelivered {
        discussion_id: String,
        message_id: String,
        pseudo: String,
    },
    /// KT-2569 — a pull request linked to `discussion_id` got a new CI verdict,
    /// posted in that room. Local only.
    PullRequestCiChanged {
        discussion_id: String,
        repository: String,
        number: u32,
        ci: PullRequestCiState,
        /// KT-2595 — the same public review summary as in the room.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        reviews: Option<String>,
    },
    /// KT-2369 / KT-2370 — a contact paired with this instance (the side that
    /// handed out the code hears it), or refuses its link and is to re-pair.
    /// Local only.
    ContactChanged {
        contact_id: String,
        pseudo: String,
        change: ContactChange,
    },
    /// KT-2369 — the dialer opens the peer handshake: the code it says it is
    /// and a fresh nonce. It carries no secret and nothing else is sent before
    /// the answering side has proven it holds the pairing.
    #[ts(skip)]
    PeerHello {
        from_invite_code: String,
        nonce: String,
        protocol: u32,
        /// The dialer holds this contact as to re-pair and only checks whether
        /// the pairing holds again: the answering side records no request.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        recheck: bool,
    },
    /// The answering side's fresh nonce and its proof over the dialer's nonce.
    #[ts(skip)]
    PeerChallenge {
        nonce: String,
        proof: String,
    },
    /// The dialer's proof over the answering side's nonce.
    #[ts(skip)]
    PeerProof {
        proof: String,
    },
    /// The answering side admitted the dialer: room traffic may flow.
    #[ts(skip)]
    PeerWelcome {
        protocol: u32,
    },
}

/// KT-2569 — what the checks of a pull request say, once they say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum PullRequestCiState {
    Green,
    Red,
    /// GitHub waits for a human before it runs the workflows.
    Approval,
}

impl PullRequestCiState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::Red => "red",
            Self::Approval => "approval",
        }
    }
}

/// KT-2409 — why a contact refused a chat message, for `WsMessage::DeliveryRefused`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryRefusal {
    /// The sender is not a member of that discussion there.
    #[default]
    NotMember,
    /// That Kronn could not save the message.
    NotStored,
    /// A reason a newer Kronn sent that this one does not know: the frame
    /// still counts, and its cause is not guessed.
    #[serde(other)]
    Unknown,
}

impl DeliveryRefusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotMember => "not_member",
            Self::NotStored => "not_stored",
            Self::Unknown => "unknown",
        }
    }
}

/// What happened to a contact, for `WsMessage::ContactChanged`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ContactChange {
    Paired,
    NeedsRepair,
    /// This side paired the contact again from a code it pasted: the sockets
    /// opened with the old pairing close (KT-2370).
    Repaired,
    /// The peer proved the pairing again after a refusal turned it to re-pair:
    /// accepted again (KT-2369).
    Restored,
    /// This side deleted the contact: its sockets close at once (KT-2369).
    Deleted,
}

impl WsMessage {
    /// Whether this message may be relayed to a **remote peer** over a P2P
    /// WebSocket.
    ///
    /// Only shared-discussion traffic (chat + invites) crosses machines.
    /// Everything else is deliberately excluded:
    /// - `Presence` is delivered by the connection handshake, and peer
    ///   liveness is observed via socket close — relaying it creates an
    ///   **infinite bounce** between two instances (A broadcasts B's presence
    ///   back to B, who broadcasts it back to A…) that floods the 256-slot
    ///   broadcast channel until a subscriber lags, dropping the socket
    ///   (~2 s flap observed cross-machine).
    /// - `Ping`/`Pong` are per-connection heartbeats, not relayable events.
    /// - `BatchRun*` / `WorkflowRunUpdated` / `PartialResponseRecovered` are
    ///   **local UI signals**; forwarding them leaks one machine's internal
    ///   workflow state to another and adds to the flood.
    ///
    /// The local frontend still receives every variant (it subscribes to the
    /// broadcast bus directly); this gate applies only to the peer-facing
    /// forwarding half of a WebSocket connection.
    pub fn is_peer_relayable(&self) -> bool {
        matches!(
            self,
            WsMessage::ChatMessage { .. }
                | WsMessage::MessageRevised { .. }
                | WsMessage::DiscussionInvite { .. }
                | WsMessage::DiscSyncRequest { .. }
                | WsMessage::ShareWithdrawn { .. }
                | WsMessage::FileAttached { .. }
        )
    }

    /// Stable identity used to suppress echoing a message back to the peer it
    /// arrived from (loop guard). `None` for non-relayable frames.
    pub fn relay_dedup_key(&self) -> Option<String> {
        match self {
            WsMessage::ChatMessage { message_id, .. } => Some(format!("c:{message_id}")),
            WsMessage::MessageRevised { event_id, .. } => Some(format!("r:{event_id}")),
            WsMessage::DiscussionInvite {
                shared_discussion_id,
                ..
            } => Some(format!("i:{shared_discussion_id}")),
            WsMessage::FileAttached { file_id, .. } => Some(format!("f:{file_id}")),
            _ => None,
        }
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn presence(code: &str) -> WsMessage {
        WsMessage::Presence {
            from_pseudo: "p".into(),
            from_invite_code: code.into(),
            from_secret: Default::default(),
            online: true,
        }
    }

    fn chat(id: &str) -> WsMessage {
        WsMessage::ChatMessage {
            shared_discussion_id: "d".into(),
            message_id: id.into(),
            from_pseudo: "p".into(),
            from_avatar_email: None,
            from_invite_code: "kronn:p@h:1".into(),
            content: "hi".into(),
            timestamp: 0,
            role: crate::models::MessageRole::User,
            channel: crate::models::MessageChannel::Main,
            agent_type: None,
            target_agents: vec![],
            targets: vec![],
            reply_to_message_id: None,
            relayed_author_code: None,
        }
    }

    #[test]
    fn embed_origins_change_names_the_category_only_and_stays_local() {
        let frame = WsMessage::EmbedOriginsChanged;
        assert_eq!(
            serde_json::to_value(&frame).unwrap(),
            serde_json::json!({ "type": "embed_origins_changed" })
        );
        assert!(!frame.is_peer_relayable());
    }

    #[test]
    fn only_shared_disc_traffic_is_peer_relayable() {
        // Presence must NOT cross the wire — that bounce is the flap root cause.
        assert!(!presence("kronn:a@h:1").is_peer_relayable());
        assert!(!WsMessage::Ping { timestamp: 0 }.is_peer_relayable());
        assert!(!WsMessage::Pong { timestamp: 0 }.is_peer_relayable());
        assert!(!WsMessage::PartialResponseRecovered {
            discussion_ids: vec![]
        }
        .is_peer_relayable());
        assert!(!WsMessage::BatchRunChildStarted {
            run_id: "r".into(),
            discussion_id: "d".into(),
        }
        .is_peer_relayable());
        assert!(!WsMessage::ContextFilesChanged {
            discussion_id: "local-d".into(),
            message_id: "m".into(),
        }
        .is_peer_relayable());
        // KT-1108 — a reply's live progress stays on this machine.
        assert!(!WsMessage::AgentRunProgress {
            discussion_id: "d".into(),
            dispatch_id: None,
            trigger_message_id: None,
            agent_type: crate::models::AgentType::OpenCode,
            run_id: "r".into(),
            started_at: chrono::Utc::now(),
            seq: 1,
            progress: crate::agents::run_progress::RunProgress::new().snapshot(),
        }
        .is_peer_relayable());
        // KT-1252 — a room's workflow steps changing is a local signal too.
        let changed = WsMessage::WorkflowStepRoomChanged {
            discussion_id: "d".into(),
        };
        assert_eq!(
            serde_json::to_value(&changed).unwrap(),
            serde_json::json!({ "type": "workflow_step_room_changed", "discussion_id": "d" })
        );
        assert!(!changed.is_peer_relayable());
        // Shared-discussion traffic is the only thing relayed.
        assert!(chat("m1").is_peer_relayable());
        assert!(WsMessage::DiscussionInvite {
            shared_discussion_id: "d".into(),
            title: "t".into(),
            from_pseudo: "p".into(),
            from_invite_code: "kronn:p@h:1".into(),
        }
        .is_peer_relayable());
        // The catch-up request + its answers must reach the peer too.
        assert!(WsMessage::DiscSyncRequest {
            shared_discussion_id: "d".into(),
            since_timestamp: 0,
        }
        .is_peer_relayable());
    }

    #[test]
    fn relay_dedup_key_is_stable_per_message_and_none_for_presence() {
        assert_eq!(chat("m1").relay_dedup_key().as_deref(), Some("c:m1"));
        assert_ne!(chat("m1").relay_dedup_key(), chat("m2").relay_dedup_key());
        assert!(presence("x").relay_dedup_key().is_none());
    }

    #[test]
    fn legacy_chat_message_without_reply_target_still_decodes() {
        let json = serde_json::json!({
            "type": "chat_message",
            "shared_discussion_id": "d",
            "message_id": "m",
            "from_pseudo": "p",
            "from_avatar_email": null,
            "from_invite_code": "kronn:p@h:1",
            "content": "hi",
            "timestamp": 0,
            "role": "User",
            "agent_type": null
        });

        assert!(matches!(
            serde_json::from_value::<WsMessage>(json).expect("legacy frame"),
            WsMessage::ChatMessage {
                reply_to_message_id: None,
                ..
            }
        ));
    }

    #[test]
    fn batch_run_child_started_serializes_snake_case_and_round_trips() {
        let m = WsMessage::BatchRunChildStarted {
            run_id: "run-1".into(),
            discussion_id: "disc-1".into(),
        };
        let j = serde_json::to_value(&m).expect("serialize");
        // The frontend matches on this exact snake_case tag.
        assert_eq!(j["type"], "batch_run_child_started");
        assert_eq!(j["run_id"], "run-1");
        assert_eq!(j["discussion_id"], "disc-1");

        let back: WsMessage = serde_json::from_value(j).expect("round-trip");
        match back {
            WsMessage::BatchRunChildStarted {
                run_id,
                discussion_id,
            } => {
                assert_eq!(run_id, "run-1");
                assert_eq!(discussion_id, "disc-1");
            }
            other => panic!("wrong variant: {other:?}"),
        }
    }

    #[test]
    fn batch_run_child_queued_and_agent_runs_interrupted_serialize_snake_case() {
        // The frontend matches these exact snake_case tags.
        let q = serde_json::to_value(WsMessage::BatchRunChildQueued {
            run_id: "r".into(),
            discussion_id: "d".into(),
        })
        .unwrap();
        assert_eq!(q["type"], "batch_run_child_queued");
        assert_eq!(q["discussion_id"], "d");

        let i = serde_json::to_value(WsMessage::AgentRunsInterrupted {
            discussion_ids: vec!["d1".into(), "d2".into()],
        })
        .unwrap();
        assert_eq!(i["type"], "agent_runs_interrupted");
        assert_eq!(i["discussion_ids"][1], "d2");

        // Neither is peer-relayable (local UI signals).
        assert!(!WsMessage::BatchRunChildQueued {
            run_id: "r".into(),
            discussion_id: "d".into()
        }
        .is_peer_relayable());
        assert!(!WsMessage::AgentRunsInterrupted {
            discussion_ids: vec![]
        }
        .is_peer_relayable());
        assert!(!WsMessage::AuditFinished {
            project_id: "p".into(),
            status: "interrupted".into(),
            last_completed_step: 9,
            total_steps: 9,
            warned_steps: vec![1],
            discussion_id: None,
        }
        .is_peer_relayable());
    }

    #[test]
    fn audit_finished_serializes_snake_case() {
        let v = serde_json::to_value(WsMessage::AuditFinished {
            project_id: "p1".into(),
            status: "complete".into(),
            last_completed_step: 9,
            total_steps: 9,
            warned_steps: vec![],
            discussion_id: Some("d1".into()),
        })
        .unwrap();
        assert_eq!(v["type"], "audit_finished");
        assert_eq!(v["project_id"], "p1");
        assert_eq!(v["status"], "complete");
    }
}
