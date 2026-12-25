use crate::models::{AgentType, MessageTarget, MessageTargetKind};

/// One deterministic answer to “who owns the next reply?”.
///
/// Presence discovery stays in the HTTP/MCP adapters, but every adapter feeds
/// the same pure policy below. This keeps the human-send and joined-peer paths
/// from drifting as new room modes are added.
#[derive(Debug, Clone, PartialEq)]
pub enum DispatchRoute {
    /// The room explicitly has no native responder.
    NoNativeResponder,
    /// One or more joined peers already own the reply.
    JoinedPeers,
    /// Start the discussion's configured native principal.
    NativePrincipal,
    /// Start exactly the explicitly requested agent as a one-shot override.
    TargetedNative(AgentType),
}

/// Route a human-authored turn.
///
/// Target identity, rather than transient presence, decides ownership:
/// an ordinary turn always belongs to the configured discussion agent, a
/// punctual `Agent` target launches that native agent once, and only an exact
/// `Cli` target belongs to a joined peer.
pub(crate) fn route_human_turn(
    no_agent_room: bool,
    target: Option<&MessageTarget>,
) -> DispatchRoute {
    if no_agent_room {
        return DispatchRoute::NoNativeResponder;
    }
    match target.map(|target| &target.kind) {
        Some(MessageTargetKind::Cli) => DispatchRoute::JoinedPeers,
        Some(MessageTargetKind::Agent) => {
            DispatchRoute::TargetedNative(target.expect("target exists").agent_type.clone())
        }
        Some(MessageTargetKind::DiscussionAgent) | None => DispatchRoute::NativePrincipal,
    }
}

/// Legacy one-shot targets predate typed native and exact CLI identities.
/// An unaddressed peer post never implies a turn for the primary agent.
pub(crate) fn route_joined_peer_turn(
    no_agent_room: bool,
    requested_target: Option<&AgentType>,
    target_is_eligible: bool,
) -> DispatchRoute {
    match requested_target {
        None => DispatchRoute::NoNativeResponder,
        Some(_) if no_agent_room => DispatchRoute::NoNativeResponder,
        Some(_) if target_is_eligible => DispatchRoute::JoinedPeers,
        Some(agent) => DispatchRoute::TargetedNative(agent.clone()),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn human_routing_matrix_has_one_owner() {
        use DispatchRoute::*;

        let codex_agent = MessageTarget::agent(AgentType::Codex);
        let codex_principal = MessageTarget::discussion_agent(AgentType::Codex);
        let codex_cli = MessageTarget::cli(AgentType::Codex, 42);
        let cases = [
            (true, None, NoNativeResponder),
            (true, Some(&codex_agent), NoNativeResponder),
            (false, None, NativePrincipal),
            (false, Some(&codex_agent), TargetedNative(AgentType::Codex)),
            (false, Some(&codex_principal), NativePrincipal),
            (false, Some(&codex_cli), JoinedPeers),
        ];
        for (no_agent, target, expected) in cases {
            assert_eq!(route_human_turn(no_agent, target), expected);
        }
    }

    #[test]
    fn only_a_named_legacy_target_can_start_a_native_agent() {
        use DispatchRoute::*;
        let target = Some(&AgentType::OpenCode);
        for live in [true, false] {
            assert_eq!(route_joined_peer_turn(false, None, live), NoNativeResponder);
            assert_eq!(
                route_joined_peer_turn(true, target, live),
                NoNativeResponder
            );
        }
        assert_eq!(route_joined_peer_turn(false, target, true), JoinedPeers);
        assert_eq!(
            route_joined_peer_turn(false, target, false),
            TargetedNative(AgentType::OpenCode)
        );
    }
}
