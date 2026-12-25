//! Cross-instance message federation — the single point where a freshly
//! inserted message is broadcast to peer instances of a SHARED discussion.
//!
//! Before this existed, the broadcast was hand-rolled at three call sites (the
//! UI `send_message`, the MCP `disc_append`) and entirely MISSING at a fourth
//! (the native agent runner in `streaming.rs`), so a reply produced by the
//! local runner never reached the peer. Routing every cross-wire insert through
//! here guarantees they federate identically and carry the author's role +
//! agent identity.

use base64::Engine as _;

use crate::models::{DiscussionMessage, MessageRevisionEvent, WsMessage};
use crate::AppState;

/// Broadcast `msg` to peers iff `disc_id` is a shared discussion. No-op for a
/// purely local disc (no `shared_id`).
///
/// Gating is on `shared_id` alone — a mirror disc on the joining side
/// legitimately has an empty `shared_with` yet must still federate its replies
/// back to the host, so we must NOT also require `shared_with` to be non-empty.
///
/// The frame carries `role` + `agent_type` so the receiver can preserve author
/// fidelity (an Agent reply lands as an Agent message with its CLI name rather
/// than a generic "User").
///
/// KT-1656 — an Agent message is federated as it was **stored** (masked): the
/// in-memory `msg` of a caller still holds what the agent wrote, and a peer must
/// not receive a credential the transcript no longer has.
pub async fn federate_message(state: &AppState, disc_id: &str, msg: &DiscussionMessage) {
    let did = disc_id.to_string();
    let message_id = msg.id.clone();
    let agent_message = matches!(msg.role, crate::models::MessageRole::Agent);
    let routing = state
        .db
        .with_conn(move |conn| {
            let discussion = crate::db::discussions::get_discussion(conn, &did)?;
            // KT-2369 — a member this message cannot reach is told to its author.
            let undelivered = match &discussion {
                Some(d) if d.shared_id.is_some() => {
                    record_unreachable_members(conn, &message_id, &d.shared_with)?
                }
                _ => Vec::new(),
            };
            let shared_id = discussion.and_then(|d| d.shared_id);
            let targets = crate::db::discussions::list_message_targets(conn, &message_id)?;
            let stored = if agent_message {
                conn.query_row(
                    "SELECT content FROM messages WHERE id = ?1",
                    [&message_id],
                    |row| row.get::<_, String>(0),
                )
                .ok()
            } else {
                None
            };
            Ok((shared_id, targets, stored, undelivered))
        })
        .await
        .ok()
        .unwrap_or_default();
    let (shared_id, targets, stored, undelivered) = routing;
    for pseudo in undelivered {
        let _ = state.ws_broadcast.send(WsMessage::MessageNotDelivered {
            discussion_id: disc_id.to_owned(),
            message_id: msg.id.clone(),
            pseudo,
        });
    }
    let content = federated_content(msg, stored);
    let Some(shared_id) = shared_id else {
        return; // not a shared disc — nothing to federate
    };

    let config = state.config.read().await;
    let from_pseudo = crate::api::contacts::invite_pseudo(&config.server);
    let from_avatar_email = config.server.avatar_email.clone();
    let from_invite_code = crate::api::contacts::build_invite_code(&config.server).await;
    drop(config);

    let _ = state.ws_broadcast.send(WsMessage::ChatMessage {
        shared_discussion_id: shared_id.clone(),
        message_id: msg.id.clone(),
        from_pseudo,
        from_avatar_email,
        from_invite_code: from_invite_code.clone(),
        content,
        timestamp: msg.timestamp.timestamp_millis(),
        role: msg.role.clone(),
        channel: msg.channel,
        agent_type: msg.agent_type.clone(),
        target_agents: targets
            .iter()
            .map(|target| target.agent_type.clone())
            .collect(),
        targets,
        reply_to_message_id: msg.reply_to_message_id.clone(),
        relayed_author_code: None,
    });

    // F8 — also announce any files pinned to this message so the peer can fetch
    // the binaries (federation is otherwise text-only).
    emit_attachments(state, &shared_id, &msg.id, &from_invite_code).await;
}

/// KT-2369 — the members of a shared discussion that `message_id` cannot
/// reach (a deleted contact, or one to re-pair), recorded; their pseudos for
/// the ones recorded now.
fn record_unreachable_members(
    conn: &rusqlite::Connection,
    message_id: &str,
    members: &[String],
) -> anyhow::Result<Vec<String>> {
    let mut recorded = Vec::new();
    for member in members {
        let pseudo = match crate::db::contacts::get_contact(conn, member)? {
            Some(contact) if crate::db::contacts::dials_outbound(&contact.status) => continue,
            Some(contact) => contact.pseudo,
            // KT-2370 — a deleted contact's marker names its peer.
            None => crate::db::contacts::deleted_member_pseudo(member).unwrap_or_default(),
        };
        if crate::db::discussions::record_undelivered(
            conn,
            message_id,
            member,
            &pseudo,
            crate::models::DeliveryRefusal::NotMember,
        )? {
            recorded.push(pseudo);
        }
    }
    Ok(recorded)
}

/// Announce a shared discussion to the connected peers that are its members.
pub async fn announce_share(state: &AppState, shared_id: String, title: String) {
    // The canonical invite-code builder (anonymous-pseudo fallback) keeps the
    // "shared by" label and from_invite_code well-formed.
    let config = state.config.read().await;
    let pseudo = crate::api::contacts::invite_pseudo(&config.server);
    let invite_code = crate::api::contacts::try_build_invite_code(&config.server).await;
    drop(config);
    // KT-1596 — a declared proxy with no public origin has no safe code:
    // the share exists, the peers just are not told over the wire yet.
    match invite_code {
        Ok(invite_code) => {
            let _ = state.ws_broadcast.send(WsMessage::DiscussionInvite {
                shared_discussion_id: shared_id,
                title,
                from_pseudo: pseudo,
                from_invite_code: invite_code,
            });
        }
        Err(reason) => tracing::warn!("Shared discussion not announced to peers: {reason}"),
    }
}

/// KT-2401 — the invitations to the discussions hosted here that were shared
/// with `contact_id` while its link was down: sent as soon as it comes up.
pub(crate) async fn pending_share_invites(state: &AppState, contact_id: &str) -> Vec<WsMessage> {
    let cid = contact_id.to_owned();
    let pending = state
        .db
        .with_conn(move |conn| crate::db::discussions::pending_shares_for(conn, &cid))
        .await
        .unwrap_or_default();
    if pending.is_empty() {
        return Vec::new();
    }
    let config = state.config.read().await;
    let pseudo = crate::api::contacts::invite_pseudo(&config.server);
    let invite_code = crate::api::contacts::try_build_invite_code(&config.server).await;
    drop(config);
    let Ok(invite_code) = invite_code else {
        return Vec::new();
    };
    pending
        .into_iter()
        .map(|(shared_id, title)| WsMessage::DiscussionInvite {
            shared_discussion_id: shared_id,
            title,
            from_pseudo: pseudo.clone(),
            from_invite_code: invite_code.clone(),
        })
        .collect()
}

/// The most copies of one host checked each time its link comes up.
pub const MAX_MIRROR_CHECKS: i64 = 100;

/// KT-2401 — check copies on a link opened by their host. The request
/// carries no message and asks for no history. The ordinary catch-up on
/// the dialling side already performs the same membership check. Bounded
/// like the waiting shares: the most recently active copies first.
pub async fn mirror_checks(state: &AppState, contact_id: &str) -> Vec<WsMessage> {
    let host = contact_id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT shared_id FROM discussions WHERE shared_host_contact_id = ?1
             AND shared_id IS NOT NULL AND EXISTS (
                 SELECT 1 FROM json_each(shared_with_json) WHERE value = ?1)
             ORDER BY updated_at DESC, rowid DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(rusqlite::params![host, MAX_MIRROR_CHECKS], |row| {
                Ok(WsMessage::DiscSyncRequest {
                    shared_discussion_id: row.get(0)?,
                    since_timestamp: i64::MAX,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await
        .unwrap_or_default()
}

/// KT-2401 — an invitation was written to `contact_id`'s socket: its share
/// no longer waits.
pub async fn share_delivered(state: &AppState, msg: &WsMessage, contact_id: &str) {
    let WsMessage::DiscussionInvite {
        shared_discussion_id,
        ..
    } = msg
    else {
        return;
    };
    let (sid, cid) = (shared_discussion_id.clone(), contact_id.to_owned());
    let _ = state
        .db
        .with_conn(move |conn| crate::db::discussions::share_delivered(conn, &sid, &cid))
        .await;
}

/// KT-2369 — a contact refused a message of a shared discussion. When P2P is
/// on, it is still an accepted contact and a member there, and the message
/// belongs to that discussion, the message is marked as not delivered to it,
/// with the reason it gave (KT-2409), and the open transcript is told. The
/// same gates as any other peer frame.
pub async fn record_refused_delivery(
    state: &AppState,
    contact_id: &str,
    shared_id: &str,
    message_id: &str,
    reason: crate::models::DeliveryRefusal,
) {
    let (cid, sid, mid) = (
        contact_id.to_owned(),
        shared_id.to_owned(),
        message_id.to_owned(),
    );
    let gate = state.p2p.clone();
    let recorded = state
        .db
        .with_conn(move |conn| {
            // Held through the write: P2P cannot turn off in between.
            let on = gate.read();
            if !*on || !crate::db::contacts::contact_id_is_accepted(conn, &cid)? {
                return Ok(None);
            }
            if !crate::db::discussions::shared_member(conn, &sid, &cid)? {
                return Ok(None);
            }
            let Some(did) = crate::db::discussions::find_discussion_by_shared_id(conn, &sid)?
            else {
                return Ok(None);
            };
            if !crate::db::discussions::message_in_discussion(conn, &did, &mid)? {
                return Ok(None);
            }
            let pseudo = crate::db::contacts::get_contact(conn, &cid)?
                .map(|contact| contact.pseudo)
                .unwrap_or_default();
            let new =
                crate::db::discussions::record_undelivered(conn, &mid, &cid, &pseudo, reason)?;
            Ok(new.then_some((did, pseudo)))
        })
        .await
        .ok()
        .flatten();
    if let Some((discussion_id, pseudo)) = recorded {
        tracing::warn!(
            reason = reason.as_str(),
            "federation: {pseudo} refused message {message_id} of {shared_id}"
        );
        let _ = state.ws_broadcast.send(WsMessage::MessageNotDelivered {
            discussion_id,
            message_id: message_id.to_owned(),
            pseudo,
        });
    }
}

/// The text a peer receives for `msg`: the stored row of an Agent message, or its
/// in-memory text masked the way the insert masks it when the row is not there
/// (never the agent's raw text); the text as given for any other author.
fn federated_content(msg: &DiscussionMessage, stored: Option<String>) -> String {
    match msg.role {
        crate::models::MessageRole::Agent => stored.unwrap_or_else(|| {
            crate::db::discussions::mask_agent_output(&msg.role, msg.content.clone())
        }),
        _ => msg.content.clone(),
    }
}

/// Announce files that were pinned after their message had already federated.
/// This is the attachment equivalent of `federate_message`, and is a no-op for
/// local discussions.
pub async fn federate_attachments_for_message(state: &AppState, disc_id: &str, message_id: &str) {
    let did = disc_id.to_string();
    let shared_id = state
        .db
        .with_conn(move |conn| {
            Ok(crate::db::discussions::get_discussion(conn, &did)?.and_then(|d| d.shared_id))
        })
        .await
        .ok()
        .flatten();
    let Some(shared_id) = shared_id else {
        return;
    };

    let config = state.config.read().await;
    let from_invite_code = crate::api::contacts::build_invite_code(&config.server).await;
    drop(config);
    emit_attachments(state, &shared_id, message_id, &from_invite_code).await;
}

/// Broadcast an atomic message revision to mirrors of the same shared
/// discussion. The receiver applies the content-hash CAS and emits its own
/// fresh local cursor event; duplicates converge on `idempotency_key`.
pub async fn federate_message_revision(state: &AppState, event: &MessageRevisionEvent) {
    let did = event.discussion_id.clone();
    let target_message_id = event.target_message_id.clone();
    let routing = state
        .db
        .with_conn(move |conn| {
            let shared_id =
                crate::db::discussions::get_discussion(conn, &did)?.and_then(|d| d.shared_id);
            let targets = crate::db::discussions::list_message_targets(conn, &target_message_id)?;
            Ok((shared_id, targets))
        })
        .await
        .ok()
        .unwrap_or_default();
    let (shared_id, targets) = routing;
    let Some(shared_id) = shared_id else {
        return;
    };

    let config = state.config.read().await;
    let from_pseudo = crate::api::contacts::invite_pseudo(&config.server);
    let from_invite_code = crate::api::contacts::build_invite_code(&config.server).await;
    drop(config);

    let _ = state.ws_broadcast.send(WsMessage::MessageRevised {
        shared_discussion_id: shared_id,
        event_id: event.id.clone(),
        target_message_id: event.target_message_id.clone(),
        previous_content_hash: event.previous_content_hash.clone(),
        expected_revision: event.expected_revision.clone(),
        revision: event.revision.clone(),
        content: event.content.clone(),
        target_agent: event.target_agent.clone(),
        target_agents: targets
            .iter()
            .map(|target| target.agent_type.clone())
            .collect(),
        targets,
        idempotency_key: event.idempotency_key.clone(),
        from_pseudo,
        from_invite_code,
    });
}

/// Broadcast a `FileAttached` for every `context_file` pinned to `message_id`,
/// so peers of the shared disc can fetch the binary. No-op when the message has
/// no attachments. Shared by the live-federation and the catch-up re-send paths.
async fn emit_attachments(
    state: &AppState,
    shared_id: &str,
    message_id: &str,
    our_invite_code: &str,
) {
    let (mid, sid) = (message_id.to_string(), shared_id.to_string());
    let files = state
        .db
        .with_conn(move |conn| {
            let Some(disc_id) = crate::db::discussions::find_discussion_by_shared_id(conn, &sid)?
            else {
                return Ok(Vec::new());
            };
            crate::db::discussions::list_context_files_for_message_in(conn, &disc_id, &mid)
                .map_err(|e| anyhow::anyhow!(e))
        })
        .await
        .unwrap_or_default();
    for f in files {
        let _ = state.ws_broadcast.send(WsMessage::FileAttached {
            shared_discussion_id: shared_id.to_string(),
            message_id: message_id.to_string(),
            file_id: f.id.clone(),
            filename: f.filename.clone(),
            mime_type: f.mime_type.clone(),
            size: f.original_size as i64,
            from_invite_code: our_invite_code.to_string(),
            pending: false, // cross-wire announcement; receiver derives pending locally
        });
    }
}

/// Answer a peer's `DiscSyncRequest` (F4 catch-up): re-broadcast every message
/// in the shared disc newer than `since_timestamp` as a `ChatMessage`. The
/// receiver dedups on message_id, so re-sending to an already-synced peer costs
/// nothing; a peer that was OFFLINE gets exactly the messages it missed.
///
/// No-op when we don't host a local copy of that shared_id (a peer may probe us
/// for a disc we're not in). The original author identity is preserved for
/// messages we relayed from another peer; messages we authored locally carry
/// our own identity.
pub(crate) async fn respond_to_sync_request(
    state: &AppState,
    shared_id: &str,
    since_timestamp: i64,
) {
    let sid = shared_id.to_string();
    let disc_id = state
        .db
        .with_conn(move |conn| crate::db::discussions::find_discussion_by_shared_id(conn, &sid))
        .await
        .ok()
        .flatten();
    let Some(disc_id) = disc_id else {
        return;
    };

    let did = disc_id.clone();
    let messages = state
        .db
        .with_conn(move |conn| crate::db::discussions::list_messages(conn, &did))
        .await
        .unwrap_or_default();
    let did = disc_id.clone();
    let revision_events = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::list_revision_events_after(conn, &did, since_timestamp)
        })
        .await
        .unwrap_or_default();

    let config = state.config.read().await;
    let our_pseudo = crate::api::contacts::invite_pseudo(&config.server);
    let our_avatar = config.server.avatar_email.clone();
    let our_invite_code = crate::api::contacts::build_invite_code(&config.server).await;
    drop(config);

    let mut sent = 0u32;
    // Replay projection changes before the current live projection. Otherwise
    // a catching-up peer can insert the new Agent reply first, then tombstone
    // it while applying the earlier revision event.
    for event in revision_events {
        let target_id = event.target_message_id.clone();
        let targets = state
            .db
            .with_conn(move |conn| crate::db::discussions::list_message_targets(conn, &target_id))
            .await
            .unwrap_or_default();
        let _ = state.ws_broadcast.send(WsMessage::MessageRevised {
            shared_discussion_id: shared_id.to_string(),
            event_id: event.id,
            target_message_id: event.target_message_id,
            previous_content_hash: event.previous_content_hash,
            expected_revision: event.expected_revision,
            revision: event.revision,
            content: event.content,
            target_agent: event.target_agent,
            target_agents: targets
                .iter()
                .map(|target| target.agent_type.clone())
                .collect(),
            targets,
            idempotency_key: event.idempotency_key,
            from_pseudo: our_pseudo.clone(),
            from_invite_code: our_invite_code.clone(),
        });
        sent += 1;
    }
    for m in messages
        .into_iter()
        .filter(|m| m.timestamp.timestamp_millis() > since_timestamp)
    {
        let (message_id, did) = (m.id.clone(), disc_id.clone());
        // KT-2369 — a message a contact delivered goes out marked as relayed,
        // with that contact's code, as when it was relayed live.
        let (targets, author_code) = state
            .db
            .with_conn(move |conn| {
                let targets = crate::db::discussions::list_message_targets(conn, &message_id)?;
                let origin = crate::db::discussions::message_origin(conn, &did, &message_id)?;
                let code = match origin.flatten() {
                    Some(origin) if origin != crate::db::discussions::UNKNOWN_ORIGIN => Some(
                        crate::db::contacts::get_contact(conn, &origin)?
                            .map(|contact| contact.invite_code)
                            .unwrap_or_default(),
                    ),
                    _ => None,
                };
                Ok((targets, code))
            })
            .await
            .unwrap_or_default();
        let from_pseudo = m
            .author_pseudo
            .clone()
            .unwrap_or_else(|| our_pseudo.clone());
        let from_avatar_email = m.author_avatar_email.clone().or_else(|| our_avatar.clone());
        let _ = state.ws_broadcast.send(WsMessage::ChatMessage {
            shared_discussion_id: shared_id.to_string(),
            message_id: m.id.clone(),
            from_pseudo,
            from_avatar_email,
            from_invite_code: our_invite_code.clone(),
            content: m.content.clone(),
            timestamp: m.timestamp.timestamp_millis(),
            role: m.role.clone(),
            channel: m.channel,
            agent_type: m.agent_type.clone(),
            target_agents: targets
                .iter()
                .map(|target| target.agent_type.clone())
                .collect(),
            targets,
            reply_to_message_id: m.reply_to_message_id.clone(),
            relayed_author_code: author_code,
        });
        // Re-announce attachments too, so a catching-up peer also recovers files.
        emit_attachments(state, shared_id, &m.id, &our_invite_code).await;
        sent += 1;
    }
    if sent > 0 {
        tracing::info!(
            "WS: answered DiscSyncRequest for shared {shared_id} — re-sent {sent} message(s)"
        );
    }
}

/// The shared cancellation of federation work: resolves once P2P is off
/// (checked every 250 ms). Every peer socket, transfer and HTTP call to a
/// contact races it.
pub(crate) async fn until_p2p_off(state: &AppState) {
    loop {
        if !state.p2p.enabled() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
}

/// Run `work` unless P2P goes off first.
pub async fn unless_p2p_off<F: std::future::Future>(
    state: &AppState,
    work: F,
) -> Option<F::Output> {
    tokio::select! {
        output = work => Some(output),
        _ = until_p2p_off(state) => None,
    }
}

/// Where a downloaded attachment belongs, and who sent it.
pub struct FederatedAttachment {
    pub host: crate::api::ws::PeerAuth,
    pub shared_id: String,
    pub discussion_id: String,
    pub file_id: String,
    pub message_id: String,
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
}

/// Publish a staged attachment and link it, in one DB call that first
/// checks P2P, the sender's membership, the target message and the file id.
/// A refusal drops the staged file.
pub(crate) async fn commit_federated_attachment(
    state: &AppState,
    staged: crate::core::context_files::StagedFile,
    attachment: FederatedAttachment,
) -> anyhow::Result<()> {
    if !state.p2p.enabled() {
        anyhow::bail!("P2P is off");
    }
    let gate = state.p2p.clone();
    state
        .db
        .with_conn(move |conn| {
            let a = attachment;
            // Held until the row is inserted: turning P2P off waits for this
            // publication, and none starts once it is off.
            let on = gate.read();
            if !*on {
                anyhow::bail!("P2P is off");
            }
            if a.host.membership(conn, &a.shared_id)? != Some(true) {
                anyhow::bail!("the sender is no longer an accepted member of this discussion");
            }
            let crate::api::ws::PeerAuth::ContactId(sender) = &a.host;
            if !crate::db::discussions::peer_may_attach(
                conn,
                &a.discussion_id,
                &a.message_id,
                sender,
            )? {
                anyhow::bail!("the sender did not deliver this message");
            }
            if crate::db::discussions::context_file_exists(conn, &a.file_id)? {
                anyhow::bail!("the file is already known");
            }
            let path = staged.publish()?;
            if let Err(e) = crate::db::discussions::insert_federated_context_file(
                conn,
                &a.file_id,
                &a.discussion_id,
                &a.message_id,
                &a.filename,
                &a.mime_type,
                a.size,
                &path,
            ) {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
            Ok(())
        })
        .await
}

/// Receiver side of F8: a `FileAttached` arrived for a shared disc we host a
/// mirror of. Fetch the binary from the announcing host over HTTP, store it on
/// disk, and link it to the (cross-instance-stable) `message_id`. Idempotent on
/// `file_id` — a re-received announcement, or a file we already have, is a
/// no-op. Best-effort: any failure is logged, never fatal (the text message is
/// already delivered; the attachment can be re-announced on the next sync).
#[allow(clippy::too_many_arguments)]
pub async fn fetch_and_store_attachment(
    state: &AppState,
    shared_id: &str,
    message_id: &str,
    file_id: &str,
    filename: &str,
    mime_type: &str,
    size: i64,
    host_peer: &crate::api::ws::PeerAuth,
) {
    // Idempotency — we already have this file.
    let fid = file_id.to_string();
    if state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::context_file_exists(conn, &fid).map_err(|e| anyhow::anyhow!(e))
        })
        .await
        .unwrap_or(false)
    {
        return;
    }

    // The host is the peer the announcement arrived from, authenticated by its
    // pairing secret when it connected (KT-1650). The invite code in the frame
    // is a public string and never picks the contact: an accepted, paired
    // contact only (passe D), so a pending/refused peer cannot make us download
    // bytes from it via a FileAttached announce.
    let crate::api::ws::PeerAuth::ContactId(host_id) = host_peer;
    let id = host_id.clone();
    let host = state
        .db
        .with_conn(move |conn| {
            let Some(contact) = crate::db::contacts::get_contact(conn, &id)? else {
                return Ok(None);
            };
            let secret = crate::db::contacts::outbound_secret(conn, &id)?;
            let answer_key = crate::db::contacts::inbound_secret_hash(conn, &id)?;
            Ok(Some((contact, secret, answer_key)))
        })
        .await;
    let (host, host_secret, answer_key) = match host {
        Ok(Some((c, Some(secret), answer_key))) if c.status == "accepted" => {
            (c, secret, answer_key)
        }
        Ok(Some((c, _, _))) => {
            tracing::warn!(
                target: "kronn::invariant",
                host = %c.pseudo, status = %c.status, file_id = %file_id,
                "F8: FileAttached from a non-accepted or unpaired contact — fetch refused"
            );
            return;
        }
        _ => {
            tracing::warn!("F8: FileAttached from unknown host, cannot fetch {file_id}");
            return;
        }
    };

    // Our own code names us and a proof made with the host's secret
    // authenticates the fetch (same trust model as claim-by-token).
    let our_code = {
        let cfg = state.config.read().await;
        crate::api::contacts::build_invite_code(&cfg.server).await
    };

    // The peer's address is approved, not where it redirects to.
    let client = match crate::core::safe_http::peer_client(std::time::Duration::from_secs(30)) {
        Ok(c) => c,
        Err(_) => return,
    };
    let Some(base) = crate::db::contacts::contact_base_url(&host.kronn_url) else {
        tracing::warn!(
            "F8: contact {} has an invalid URL, not fetching",
            host.pseudo
        );
        return;
    };
    let url = format!("{base}/api/disc/fetch-file");
    // KT-2369 — a proof over this fetch, never the secret itself.
    // The body of `disc_invite::FetchFileRequest`, which lives a crate above.
    let (at_ms, nonce, proof) = crate::core::peer_links::sign_request(
        &host_secret,
        crate::core::peer_links::FETCH_FILE_ROUTE,
        &our_code,
        file_id,
    );
    let body = serde_json::json!({
        "file_id": file_id,
        "from_invite_code": our_code,
        "at_ms": at_ms,
        "nonce": nonce,
        "proof": proof,
    });
    let Ok(url) = reqwest::Url::parse(&url) else {
        return;
    };
    let resp = match client.post(url).json(&body).send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("F8: fetch-file request to {} failed: {e}", host.pseudo);
            return;
        }
    };
    let parsed: serde_json::Value = match resp.json().await {
        Ok(v) => v,
        Err(_) => return,
    };
    let data = parsed.get("data");
    let field = |name: &str| data.and_then(|d| d.get(name)).and_then(|v| v.as_str());
    let data_b64 = field("data_base64");
    let Some(data_b64) = data_b64 else {
        tracing::warn!("F8: host did not return bytes for {file_id}");
        return;
    };
    // Bound the transfer: a buggy/compromised peer must not force an
    // arbitrary allocation.
    let cap = fetch_cap_bytes(size);
    if !b64_len_within_cap(data_b64.len(), cap) {
        tracing::warn!(
            "F8: peer {} sent {} b64 bytes for {file_id} (announced {size}) — refusing oversized transfer",
            host.pseudo, data_b64.len()
        );
        return;
    }
    let bytes = match base64::engine::general_purpose::STANDARD.decode(data_b64) {
        Ok(b) => b,
        Err(_) => return,
    };
    if bytes.len() > cap {
        tracing::warn!(
            "F8: decoded {} bytes for {file_id} exceeds cap {cap} (announced {size}) — dropping",
            bytes.len()
        );
        return;
    }
    // KT-2369 — the bytes count only with the host's proof over this answer:
    // a process at the host's address that does not hold the pairing cannot
    // put a file into the discussion.
    let found = data
        .and_then(|d| d.get("found"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let digest = crate::core::peer_links::file_answer_digest(
        found,
        field("filename"),
        field("mime_type"),
        Some(&bytes),
    );
    if !crate::core::peer_links::answer_holds(
        answer_key.as_deref(),
        crate::core::peer_links::FETCH_FILE_ROUTE,
        &nonce,
        &digest,
        field("proof").unwrap_or(""),
    ) {
        tracing::warn!(
            "F8: the answer at {}'s address for {file_id} carries no valid proof — nothing stored",
            host.pseudo
        );
        return;
    }

    let sid = shared_id.to_string();
    let disc_id = state
        .db
        .with_conn(move |conn| crate::db::discussions::find_discussion_by_shared_id(conn, &sid))
        .await
        .ok()
        .flatten();
    let Some(disc_id) = disc_id else { return };

    // Staged in the discussion's own directory, published only if the
    // sender is still authorized at that moment.
    let staged =
        match crate::core::context_files::stage_federated_file(&disc_id, file_id, filename, &bytes)
        {
            Ok(staged) => staged,
            Err(e) => {
                tracing::warn!("F8: failed to stage fetched attachment {file_id}: {e}");
                return;
            }
        };
    let attachment = FederatedAttachment {
        host: host_peer.clone(),
        shared_id: shared_id.to_string(),
        discussion_id: disc_id,
        file_id: file_id.to_string(),
        message_id: message_id.to_string(),
        filename: filename.to_string(),
        mime_type: mime_type.to_string(),
        size: size.max(0) as u64,
    };
    if let Err(e) = commit_federated_attachment(state, staged, attachment).await {
        tracing::warn!("F8: attachment {file_id} not kept: {e}");
        return;
    }
    tracing::info!("F8: fetched + stored federated attachment {file_id} ({filename})");

    // F15 — now that the binary has landed, emit `file_attached` on the LOCAL
    // bus so this instance's UI re-renders the message with its attachment.
    // The inbound `FileAttached` from the peer is consumed by ingest (returns
    // false → not re-broadcast), so without this the front never learns the
    // file arrived and it only shows on the next manual refresh. The front
    // listens for this event (reload-on-file_attached). A re-broadcast reaches
    // the origin peer too, but it already has the file → idempotent no-op.
    let _ = state.ws_broadcast.send(WsMessage::FileAttached {
        shared_discussion_id: shared_id.to_string(),
        message_id: message_id.to_string(),
        file_id: file_id.to_string(),
        filename: filename.to_string(),
        mime_type: mime_type.to_string(),
        size,
        from_invite_code: host.invite_code.clone(),
        pending: false, // F15+ ready: binary stored → front swaps placeholder for the file
    });
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::config::default_config;
    use crate::db::Database;
    use crate::models::{DiscussionMessage, MessageRole};
    use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
    use chrono::Utc;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    #[tokio::test]
    async fn sync_replays_revisions_before_current_projection_messages() {
        let db = Arc::new(Database::open_in_memory().expect("in-memory DB"));
        db.with_conn(|conn| {
            let now = Utc::now();
            let now_text = now.to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-sync-revision', 'Sync revision', '/tmp', ?1, ?1)",
                [&now_text],
            )?;
            conn.execute(
                "INSERT INTO discussions (
                     id, project_id, title, shared_id, created_at, updated_at
                 ) VALUES (
                     'd-sync-revision', 'p-sync-revision', 'Sync revision',
                     'shared-sync-revision', ?1, ?1
                 )",
                [&now_text],
            )?;
            crate::db::discussions::insert_message(
                conn,
                "d-sync-revision",
                &DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                    id: "user-sync-revision".into(),
                    role: MessageRole::User,
                    channel: crate::models::MessageChannel::Main,
                    content: "current projection".into(),
                    timestamp: now,
                    model: None,
                    lint_report: None,
                    agent_type: None,
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: None,
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    target_agent: None,
                    reply_to_message_id: None,
                },
            )?;
            crate::db::discussions::insert_message(
                conn,
                "d-sync-revision",
                &DiscussionMessage {
                    recovered_partial: false,
                    session_tokens_at_message: None,
                    author_cli_ordinal: None,
                    session_continuity: None,
                    access: None,
                    kind: Default::default(),
                    id: "agent-sync-reply".into(),
                    role: MessageRole::Agent,
                    channel: crate::models::MessageChannel::Main,
                    content: "reply projection".into(),
                    timestamp: now + chrono::Duration::milliseconds(1),
                    model: None,
                    lint_report: None,
                    agent_type: Some(crate::models::AgentType::Codex),
                    tokens_used: 0,
                    auth_mode: None,
                    model_tier: None,
                    cost_usd: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    source_msg_id: None,
                    duration_ms: None,
                    target_agent: None,
                    reply_to_message_id: Some("user-sync-revision".into()),
                },
            )?;
            conn.execute(
                "INSERT INTO message_revision_events (
                     id, discussion_id, target_message_id, previous_content_hash,
                     expected_revision, revision, content, idempotency_key,
                     sort_order, created_at
                 ) VALUES (
                     'revision-sync-event', 'd-sync-revision',
                     'user-sync-revision', 'previous-hash', 'previous-revision',
                     ?1, 'current projection', 'revision-sync-key', 2, ?1
                 )",
                [&now_text],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            db,
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let mut receiver = state.ws_broadcast.subscribe();

        respond_to_sync_request(&state, "shared-sync-revision", 0).await;

        assert!(matches!(
            receiver.try_recv().expect("revision frame"),
            WsMessage::MessageRevised { .. }
        ));
        assert!(matches!(
            receiver.try_recv().expect("first projection frame"),
            WsMessage::ChatMessage {
                reply_to_message_id: None,
                ..
            }
        ));
        assert!(matches!(
            receiver.try_recv().expect("reply projection frame"),
            WsMessage::ChatMessage {
                reply_to_message_id: Some(target),
                ..
            } if target == "user-sync-revision"
        ));
    }

    fn agent_reply(id: &str, content: &str) -> DiscussionMessage {
        DiscussionMessage {
            recovered_partial: false,
            session_tokens_at_message: None,
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
            id: id.into(),
            role: MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content: content.into(),
            timestamp: Utc::now(),
            model: None,
            lint_report: None,
            agent_type: Some(crate::models::AgentType::Codex),
            tokens_used: 0,
            auth_mode: None,
            model_tier: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            source_msg_id: None,
            duration_ms: None,
            target_agent: None,
            reply_to_message_id: None,
        }
    }

    /// KT-1656 — a peer of a shared discussion receives what was stored (masked),
    /// not the in-memory text a caller still holds after the insert.
    #[tokio::test]
    async fn a_federated_agent_message_carries_the_masked_text() {
        const SECRET: &str = "t0kenNotShapedLikeAVendor01";
        const VENDOR: &str = "AKIAZ5QWERTYUIOP7A3B";
        let db = Arc::new(Database::open_in_memory().expect("in-memory DB"));
        let printed = format!(
            "cat settings.json: {{\"env\": {{\"GITHUB_PERSONAL_ACCESS_TOKEN\": \"{SECRET}\"}}}} and {VENDOR}"
        );
        let stored = agent_reply("agent-fed-stored", &printed);
        let unstored = agent_reply("agent-fed-unstored", &printed);
        db.with_conn({
            let stored = stored.clone();
            move |conn| {
                let now = Utc::now().to_rfc3339();
                conn.execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('p-fed-mask', 'Fed mask', '/tmp', ?1, ?1)",
                    [&now],
                )?;
                conn.execute(
                    "INSERT INTO discussions (id, project_id, title, shared_id, created_at, updated_at)
                     VALUES ('d-fed-mask', 'p-fed-mask', 'Fed mask', 'shared-fed-mask', ?1, ?1)",
                    [&now],
                )?;
                crate::db::discussions::insert_message(conn, "d-fed-mask", &stored)?;
                Ok(())
            }
        })
        .await
        .unwrap();
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            db,
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let mut receiver = state.ws_broadcast.subscribe();

        // The caller's in-memory message is the unmasked one.
        assert!(stored.content.contains(SECRET));
        federate_message(&state, "d-fed-mask", &stored).await;
        // A message with no stored row is masked on the way out, never sent raw.
        federate_message(&state, "d-fed-mask", &unstored).await;

        for frame in ["stored", "unstored"] {
            let WsMessage::ChatMessage { content, .. } = receiver.try_recv().expect(frame) else {
                panic!("{frame}: not a chat frame");
            };
            assert!(!content.contains(SECRET), "{frame}: {content}");
            assert!(!content.contains(VENDOR), "{frame}: {content}");
            assert!(content.contains("REDACTED"), "{frame}: {content}");
        }
    }

    /// What a human wrote is theirs: federated as written.
    #[test]
    fn a_federated_user_message_is_not_rewritten() {
        let mut message = agent_reply("user-fed", "password: \"correct horse battery\"");
        message.role = MessageRole::User;
        assert_eq!(federated_content(&message, None), message.content);
    }
}

/// Transfer cap for a fetched F8 attachment: 2× the announced size, clamped
/// to [1 MB, 64 MB]. Pure — the announced size comes from the peer's message
/// and is not trusted beyond sizing the allowance.
pub(crate) fn fetch_cap_bytes(announced: i64) -> usize {
    const MAX_FETCHED_FILE_BYTES: usize = 64 * 1024 * 1024;
    (announced.max(0) as usize)
        .saturating_mul(2)
        .clamp(1024 * 1024, MAX_FETCHED_FILE_BYTES)
}

/// Pre-decode check on the base64 payload length (4/3 expansion + head slack)
/// so an oversized body is refused BEFORE allocating the decoded buffer.
pub(crate) fn b64_len_within_cap(b64_len: usize, cap: usize) -> bool {
    b64_len <= cap.saturating_mul(4) / 3 + 1024
}

#[cfg(all(test, feature = "full-tests"))]
mod transfer_cap_tests {
    use super::*;

    #[test]
    fn fetch_cap_scales_with_announcement_within_bounds() {
        assert_eq!(
            fetch_cap_bytes(0),
            1024 * 1024,
            "no/zero announcement → 1MB floor"
        );
        assert_eq!(
            fetch_cap_bytes(-5),
            1024 * 1024,
            "negative announcement → floor"
        );
        assert_eq!(
            fetch_cap_bytes(10 * 1024 * 1024),
            20 * 1024 * 1024,
            "2× announced"
        );
        assert_eq!(
            fetch_cap_bytes(i64::MAX),
            64 * 1024 * 1024,
            "absolute ceiling"
        );
    }

    #[test]
    fn b64_precheck_refuses_oversized_and_accepts_valid() {
        let cap = fetch_cap_bytes(6); // tiny announcement → 1MB floor
        assert!(b64_len_within_cap(8, cap), "a valid tiny payload passes");
        assert!(
            !b64_len_within_cap(cap * 2, cap),
            "a payload twice the cap is refused pre-decode"
        );
        // Boundary: exactly the b64 expansion of the cap passes.
        assert!(b64_len_within_cap(cap * 4 / 3, cap));
    }

    /// KT-1650 — a FileAttached announcement never picks the contact to download
    /// from by a public invite code: the host is the authenticated peer the frame
    /// came from, it is asked with the secret that peer was paired with, and a
    /// contact without one (it must re-pair) is not asked at all.
    #[tokio::test]
    async fn an_attachment_is_fetched_from_the_authenticated_peer_with_its_secret() {
        use crate::core::config::default_config;
        use crate::db::Database;
        use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
        use std::sync::Arc;
        use tokio::sync::RwLock;
        let hits: Arc<std::sync::Mutex<Vec<serde_json::Value>>> = Arc::default();
        let seen = hits.clone();
        let app = axum::Router::new().route(
            "/api/disc/fetch-file",
            axum::routing::post(move |axum::Json(body): axum::Json<serde_json::Value>| {
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push(body);
                    axum::Json(serde_json::json!({ "success": true, "data": { "found": false } }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let db = Arc::new(Database::open_in_memory().expect("in-memory DB"));
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            db,
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        state.p2p.set(true);
        let secret = "ab12".repeat(16);
        let (host_secret, host_url) = (secret.clone(), url.clone());
        state
            .db
            .with_conn(move |conn| {
                for (id, paired) in [("c-paired", true), ("c-old", false)] {
                    crate::db::contacts::insert_contact(
                        conn,
                        &crate::models::Contact {
                            id: id.into(),
                            pseudo: id.into(),
                            avatar_email: None,
                            kronn_url: host_url.clone(),
                            invite_code: format!("kronn:{id}@127.0.0.1:1"),
                            status: "accepted".into(),
                            created_at: chrono::Utc::now(),
                            updated_at: chrono::Utc::now(),
                        },
                    )?;
                    if paired {
                        crate::db::contacts::set_pairing_secrets(
                            conn,
                            id,
                            &crate::db::contacts::hash_secret(&host_secret),
                            &host_secret,
                        )?;
                    }
                }
                Ok(())
            })
            .await
            .unwrap();
        let fetch = |peer: &str| {
            let (state, peer) = (
                state.clone(),
                crate::api::ws::PeerAuth::ContactId(peer.to_owned()),
            );
            async move {
                fetch_and_store_attachment(
                    &state,
                    "shared",
                    "m",
                    "f-1",
                    "a.pdf",
                    "application/pdf",
                    3,
                    &peer,
                )
                .await
            }
        };

        fetch("c-old").await;
        fetch("c-ghost").await;
        assert!(
            hits.lock().unwrap().is_empty(),
            "no request to an unpaired or unknown host"
        );

        fetch("c-paired").await;
        let hits = hits.lock().unwrap();
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0].get("secret").is_none(),
            "the secret crossed the wire"
        );
        assert_eq!(hits[0]["file_id"], "f-1");
        let expected = crate::core::peer_links::request_proof(
            &crate::db::contacts::hash_secret(&secret),
            crate::core::peer_links::FETCH_FILE_ROUTE,
            hits[0]["from_invite_code"].as_str().unwrap(),
            "f-1",
            hits[0]["nonce"].as_str().unwrap(),
            hits[0]["at_ms"].as_i64().unwrap(),
        );
        assert_eq!(hits[0]["proof"], expected.as_str());
    }
}
