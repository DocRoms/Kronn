import { describe, it, expect } from 'vitest';
import type { ExternalApiConnectionView } from '../api';
import type { Discussion } from '../../types/generated';
import {
  discussionConnectionId,
  externalAgentColor,
  externalAgentTargets,
  unusableExternalAgentTargets,
  type DiscussionWithMessageTargets,
} from '../externalAgentIdentity';

describe('externalAgentColor', () => {
  it('gives two connections two different colours', () => {
    // Every external connection is `Custom` on the wire, so the static colour
    // table gave them all the same fallback violet.
    const a = externalAgentColor('@openrouter');
    const b = externalAgentColor('@groq');
    expect(a).not.toBeNull();
    expect(a).not.toBe(b);
  });

  it('is stable for a given alias', () => {
    expect(externalAgentColor('@openrouter')).toBe(externalAgentColor('openrouter'));
  });

  it('returns null with nothing to derive from, so the caller keeps its fallback', () => {
    expect(externalAgentColor(null)).toBeNull();
    expect(externalAgentColor('  ')).toBeNull();
    expect(externalAgentColor('@')).toBeNull();
  });

  it('stays within a legible band on both themes', () => {
    // Only the hue varies; saturation and lightness are fixed on purpose.
    expect(externalAgentColor('@anything')).toMatch(/^hsl\(\d{1,3}, 62%, 52%\)$/);
  });
});

describe('external agent targets', () => {
  const connection = (overrides: Partial<ExternalApiConnectionView>): ExternalApiConnectionView => ({
    id: 'conn-1',
    display_name: 'OpenRouter',
    mention_alias: 'openrouter',
    endpoint: 'https://openrouter.ai/api/v1',
    origin_preset: 'open_router',
    has_credential: true,
    economy_model: null,
    default_model: 'a/model',
    reasoning_model: null,
    image_model: null,
    video_model: null,
    media_endpoint: null,
    created_at: '2026-09-19T10:00:00Z',
    updated_at: '2026-09-19T10:00:00Z',
    ...overrides,
  } as ExternalApiConnectionView);

  it('offers a connection that has an endpoint and at least one model', () => {
    const targets = externalAgentTargets([connection({})]);
    expect(targets.map(target => target.connectionId)).toEqual(['conn-1']);
    expect(unusableExternalAgentTargets([connection({})])).toEqual([]);
  });

  it('says why an unfinished connection cannot be a target, instead of hiding it', () => {
    const noModel = connection({ id: 'conn-2', display_name: 'Groq', default_model: null });
    const noEndpoint = connection({ id: 'conn-3', display_name: 'Local', endpoint: '' });
    expect(externalAgentTargets([noModel, noEndpoint])).toEqual([]);
    expect(unusableExternalAgentTargets([noModel, noEndpoint])).toEqual([
      { connectionId: 'conn-2', label: 'Groq', reason: 'no_model' },
      { connectionId: 'conn-3', label: 'Local', reason: 'no_endpoint' },
    ]);
  });

  it('leaves a native preset out of both lists: it already has its own agent', () => {
    for (const native of [
      connection({ id: 'external-api-litellm', origin_preset: 'lite_llm' }),
      connection({ id: 'external-api-nvidia', origin_preset: 'nvidia', default_model: null }),
    ]) {
      expect(externalAgentTargets([native])).toEqual([]);
      expect(unusableExternalAgentTargets([native])).toEqual([]);
    }
  });

  // KT-2670 — any other connection of these providers is an agent of its own.
  it('offers a second LiteLLM or NVIDIA connection, with the agent the server expects', () => {
    const second = connection({ id: 'conn-5', origin_preset: 'lite_llm', display_name: 'Team proxy', mention_alias: 'team' });
    const nvidia = connection({ id: 'conn-6', origin_preset: 'nvidia', display_name: 'NVIDIA lab', mention_alias: 'lab' });
    expect(externalAgentTargets([second, nvidia]).map(({ agent, connectionId, label, trigger }) => [agent, connectionId, label, trigger]))
      .toEqual([['LiteLlm', 'conn-5', 'Team proxy', '@team'], ['Nvidia', 'conn-6', 'NVIDIA lab', '@lab']]);
    expect(unusableExternalAgentTargets([{ ...second, endpoint: '' }]))
      .toEqual([{ connectionId: 'conn-5', label: 'Team proxy', reason: 'no_endpoint' }]);
  });
});

// KT-2453 — the discussion's own connection is the one its next turn runs on.
describe('discussionConnectionId', () => {
  const discussion = (over: Partial<DiscussionWithMessageTargets>): DiscussionWithMessageTargets => ({
    agent: 'Custom',
    messages: [{ id: 'ask-1' }],
    message_targets: {
      'ask-1': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: 'conn-first' }],
    },
    ...over,
  } as unknown as Discussion);

  it('prefers the connection the discussion was switched to over an earlier turn\'s', () => {
    expect(discussionConnectionId(discussion({ connection_id: 'conn-now' }))).toBe('conn-now');
    // A discussion saved without one still reads its turns.
    expect(discussionConnectionId(discussion({ connection_id: null }))).toBe('conn-first');
    // KT-2670 — a second LiteLLM connection is the discussion's; the native one is its agent.
    expect(discussionConnectionId(discussion({ agent: 'LiteLlm', connection_id: 'conn-now' }))).toBe('conn-now');
    expect(discussionConnectionId(discussion({ agent: 'LiteLlm', connection_id: 'external-api-litellm' }))).toBeNull();
    expect(discussionConnectionId(discussion({ agent: 'LiteLlm', connection_id: null }))).toBeNull();
  });
});
