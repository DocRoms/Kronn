import type { ExternalApiConnectionView } from './api';
import { connectionAgent } from './auditLaunchChoice';
import type {
  AgentType,
  Discussion,
  DiscussionDetail,
  MessageTarget,
  ModelTierConfig,
} from '../types/generated';

export type DiscussionWithMessageTargets = Discussion
  & Partial<Pick<DiscussionDetail, 'message_targets'>>;

export interface ExternalAgentTarget {
  agent: AgentType;
  connectionId: string;
  label: string;
  trigger: string;
  modelTiers: ModelTierConfig;
}

/** A connection Kronn could route to if it were finished. */
export interface UnusableExternalAgentTarget {
  connectionId: string;
  label: string;
  /** Why it cannot run, as a translation key suffix. */
  reason: 'no_model' | 'no_endpoint';
}

/** The connections the native LiteLLM and NVIDIA agents run on (the ids of
 * `db/external_api_connections.rs`): those agents are already in every selector. */
const NATIVE_CONNECTION_IDS: readonly string[] = ['external-api-litellm', 'external-api-nvidia'];

/** Whether a connection is an agent of its own, under its own name. */
export function isNamedConnection(connection: Pick<ExternalApiConnectionView, 'id'>): boolean {
  return !NATIVE_CONNECTION_IDS.includes(connection.id);
}

function hasModel(connection: ExternalApiConnectionView): boolean {
  return Boolean(connection.economy_model || connection.default_model || connection.reasoning_model);
}

/** Whether Kronn can route a run to this connection as it stands. */
function isUsableExternalConnection(connection: ExternalApiConnectionView): boolean {
  return isNamedConnection(connection) && Boolean(connection.endpoint) && hasModel(connection);
}

/**
 * Return unavailable connections with their reason so launch surfaces can
 * explain why they cannot be selected.
 */
export function unusableExternalAgentTargets(
  connections: ExternalApiConnectionView[],
): UnusableExternalAgentTarget[] {
  return connections
    .filter(connection => isNamedConnection(connection) && !(Boolean(connection.endpoint) && hasModel(connection)))
    .map(connection => ({
      connectionId: connection.id,
      label: connection.display_name,
      reason: connection.endpoint ? 'no_model' : 'no_endpoint',
    }));
}

/** The named connections Kronn can run, each with the agent type its preset has
 * on the wire. */
export function externalAgentTargets(
  connections: ExternalApiConnectionView[],
): ExternalAgentTarget[] {
  return connections
    .filter(isUsableExternalConnection)
    .map(connection => ({
      agent: connectionAgent(connection),
      connectionId: connection.id,
      label: connection.display_name,
      trigger: `@${connection.mention_alias}`,
      modelTiers: {
        economy: connection.economy_model,
        default: connection.default_model,
        reasoning: connection.reasoning_model,
      },
    }));
}

/** Resolve the durable connection identity: the discussion's own connection
 * (the one its next turn runs on, KT-2453), else message routing metadata for
 * a discussion saved without one. This deliberately does not parse the title:
 * titles are editable user content, while connection ids are the execution contract. */
export function discussionConnectionId(
  discussion: DiscussionWithMessageTargets,
): string | null {
  const own = discussion.connection_id;
  if (own && isNamedConnection({ id: own })) return own;
  if (discussion.agent !== 'Custom') return null;

  const targetsForMessage = (messageId: string): MessageTarget[] =>
    discussion.message_targets?.[messageId] ?? [];
  for (const message of discussion.messages) {
    const target = targetsForMessage(message.id).find(candidate => (
      candidate.agent_type === 'Custom'
      && candidate.kind === 'discussion_agent'
      && Boolean(candidate.connection_id)
    ));
    if (target?.connection_id) return target.connection_id;
  }

  for (const targets of Object.values(discussion.message_targets ?? {})) {
    const target = targets.find(candidate => (
      candidate.agent_type === 'Custom' && Boolean(candidate.connection_id)
    ));
    if (target?.connection_id) return target.connection_id;
  }
  return null;
}

export function externalConnectionForDiscussion(
  discussion: DiscussionWithMessageTargets,
  connections: ExternalApiConnectionView[],
): ExternalApiConnectionView | null {
  const connectionId = discussionConnectionId(discussion);
  return connectionId
    ? connections.find(connection => connection.id === connectionId) ?? null
    : null;
}

/** Brand colour for a message written by an external connection.
 *
 *  Named connections share their wire type (`Custom`, or their provider's), so
 *  AGENT_COLORS cannot tell them apart — it would need one entry per connection the operator
 *  creates. Left alone, every provider rendered in the same fallback violet
 *  and two of them were indistinguishable at a glance.
 *
 *  The hue is derived from the alias rather than stored: stable for a given
 *  connection, different between two, and needing no new field. Saturation and
 *  lightness are fixed so every generated hue stays legible on both themes
 *  instead of landing wherever the hash fell.
 *
 *  Returns null when there is no alias to derive from, so the caller keeps its
 *  existing fallback rather than inventing a colour from nothing. */
export function externalAgentColor(alias: string | null | undefined): string | null {
  const seed = alias?.trim().replace(/^@/, '') ?? '';
  if (!seed) return null;
  let hue = 0;
  for (const char of seed) {
    hue = (hue * 31 + (char.codePointAt(0) ?? 0)) % 360;
  }
  return `hsl(${hue}, 62%, 52%)`;
}
