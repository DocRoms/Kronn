import { describe, expect, it } from 'vitest';
import {
  draftBelongsToTurn,
  composerMentions,
  messagesInConversationOrder,
  nativeDiscussionTargets,
  pendingAgentReplies,
  targetsForCurrentAgent,
  targetsFromComposerText,
} from '../messageTargets';
import type { Discussion, ParticipantView } from '../../types/generated';

// `cli_ordinal` defaults to null so the existing cases keep exercising the
// positional fallback they were written for; pass it explicitly to pin the
// backend-ranked behaviour.
const cli = (id: number, agent_type: string, cli_ordinal: number | null = null): ParticipantView => ({
  id,
  cli_ordinal,
  disc_id: 'disc-1',
  agent_type,
  session_id: `session-${id}`,
  role: 'peer',
  status: 'active',
  joined_at: '2026-07-29T00:00:00Z',
  left_at: null,
  last_seen: null,
  activity: null,
  presence_state: 'listening',
  read_live: true,
  write_state: 'ok',
  wake_mode: 'external_poll',
  next_poll_at: null,
  last_write_at: null,
  resume_reason: null,
  resume_since: null,
  model: null,
  conversation_id: null,
  workflow_step: null,
  is_main_agent: false,
  run_model: null,
});

const labels = {
  discussionAgent: 'agent de discussion',
  punctualAgent: 'agent ponctuel',
  cli: 'CLI',
  all: 'tous les intervenants',
};

describe('typed composer targets', () => {
  it('distinguishes the configured agent, punctual agents and an exact CLI', () => {
    const mentions = composerMentions(
      'ClaudeCode',
      ['ClaudeCode', 'Codex', 'Vibe'],
      [cli(42, 'Codex')],
      labels,
    );

    expect(mentions).toEqual(expect.arrayContaining([
      expect.objectContaining({
        trigger: '@claude',
        label: 'agent de discussion',
        target: expect.objectContaining({ kind: 'discussion_agent', agent_type: 'ClaudeCode' }),
      }),
      expect.objectContaining({
        trigger: '@codex',
        label: 'agent ponctuel',
        target: expect.objectContaining({
          kind: 'agent', agent_type: 'Codex', tier: 'default',
        }),
      }),
      expect.objectContaining({
        trigger: '@codex-cli',
        // KT-211: the CLI entry shows its real alias, never the bare
        // provider trigger it would share with the punctual agent.
        displayTrigger: '@codex-cli',
        label: 'CLI',
        target: expect.objectContaining({ kind: 'cli', cli_session_id: 42 }),
      }),
    ]));
  });

  it('ranks CLIs by the backend ordinal, not by their position in the list', () => {
    // The whole point of KT-247: the ordinal is a property of the session, not
    // of the rendered order. Here the session ranked 2 by the backend comes
    // FIRST in the list — a positional counter would label it `CLI` and rename
    // the other one, rewriting who authored what in past messages.
    const mentions = composerMentions(
      'ClaudeCode',
      ['ClaudeCode'],
      [cli(80, 'ClaudeCode', 2), cli(66, 'ClaudeCode', 1)],
      labels,
    );

    expect(mentions).toEqual(expect.arrayContaining([
      expect.objectContaining({
        trigger: '@claude-cli-2',
        label: 'CLI 2',
        target: expect.objectContaining({ kind: 'cli', cli_session_id: 80 }),
      }),
      expect.objectContaining({
        trigger: '@claude-cli',
        label: 'CLI',
        target: expect.objectContaining({ kind: 'cli', cli_session_id: 66 }),
      }),
    ]));
  });

  it('never exposes a Kronn-owned workflow step as an addressable CLI', () => {
    const step = {
      ...cli(90, 'ClaudeCode', null),
      role: 'agent',
      wake_mode: 'native_dispatch' as const,
      workflow_step: {
        run_id: 'run-1',
        workflow_id: 'workflow-1',
        workflow_name: 'Implementation',
        step_key: 'orchestrate',
        step_name: 'Orchestrate',
      },
    };
    const mentions = composerMentions('ClaudeCode', ['ClaudeCode'], [step], labels);

    expect(mentions.some(mention => mention.trigger.includes('-cli'))).toBe(false);
    expect(mentions).toEqual(expect.arrayContaining([
      expect.objectContaining({
        trigger: '@claude',
        label: 'agent de discussion',
      }),
    ]));
  });

  it('keeps only the plural target that has not answered the latest turn', () => {
    const discussion = {
      id: 'disc-1', agent: 'LiteLlm', participants: ['LiteLlm', 'Ollama'],
      awaiting_agent: true,
      messages: [
        {
          id: 'u1', role: 'User', channel: 'main',
          content: 'Qui est le plus malin entre @litellm et @ollama ?',
          agent_type: null, timestamp: '2026-08-10T09:53:05Z', tokens_used: 0, auth_mode: null,
        },
        {
          id: 'a1', role: 'Agent', channel: 'main', content: 'LiteLLM answer',
          agent_type: 'LiteLlm', timestamp: '2026-08-10T09:53:16Z', tokens_used: 1,
          auth_mode: 'local',
        },
      ],
    } as Discussion;

    expect(pendingAgentReplies(discussion).map(reply => reply.agent)).toEqual(['Ollama']);
  });

  it('addresses every attached native model by default but excludes CLI sessions', () => {
    expect(nativeDiscussionTargets({
      agent: 'LiteLlm',
      participants: ['LiteLlm', 'Ollama', 'LiteLlm'],
    })).toEqual([
      {
        kind: 'discussion_agent', agent_type: 'LiteLlm', cli_session_id: null, tier: null,
      },
      {
        kind: 'agent', agent_type: 'Ollama', cli_session_id: null, tier: 'default',
      },
    ]);
  });

  it('keeps only the principal pending for a general turn', () => {
    const discussion = {
      id: 'disc-general', agent: 'LiteLlm', participants: ['LiteLlm', 'Ollama'],
      awaiting_agent: true,
      messages: [{
        id: 'u-general', role: 'User', channel: 'main',
        content: 'Vous devriez connaître vos points forts et faibles.',
        agent_type: null, timestamp: '2026-08-10T10:01:53Z', tokens_used: 0, auth_mode: null,
      }],
    } as Discussion;

    expect(pendingAgentReplies(discussion).map(reply => reply.agent)).toEqual(['LiteLlm']);
  });

  it('does not mistake an alias shown in code for the only pending model', () => {
    const discussion = {
      id: 'disc-code', agent: 'LiteLlm', participants: ['LiteLlm', 'Ollama'],
      awaiting_agent: true,
      messages: [{
        id: 'u-code', role: 'User', channel: 'main',
        content: 'Documente la syntaxe `@ollama` sans cibler un seul modèle.',
        agent_type: null, timestamp: '2026-08-10T10:01:53Z', tokens_used: 0, auth_mode: null,
      }],
    } as Discussion;

    expect(pendingAgentReplies(discussion).map(reply => reply.agent)).toEqual(['LiteLlm']);
  });

  it('never lets the previous turn stand in for the one now streaming', () => {
    // The streaming bubble shows the longest of three texts, two of which are
    // keyed by discussion rather than by turn. The previous turn's finished
    // answer therefore stayed a candidate and, being the longest, was shown as
    // the new turn's placeholder until the new text grew past it — reported as
    // "a second message, duplicated, well not quite".
    expect(draftBelongsToTurn('turn-2', 'turn-1')).toBe(false);
    expect(draftBelongsToTurn('turn-2', 'turn-2')).toBe(true);

    // With no live turn there is nothing to mismatch, and this is exactly what
    // the fallbacks are for: restoring a draft after a reload or a dropped
    // stream, when the live stream has nothing to offer.
    expect(draftBelongsToTurn(undefined, 'turn-1')).toBe(true);
    // And a draft whose turn is unknown is kept rather than silently dropped:
    // losing a recovered answer is worse than showing it a moment early.
    expect(draftBelongsToTurn('turn-2', undefined)).toBe(true);
    expect(draftBelongsToTurn('turn-2', null)).toBe(true);
  });

  it('carries the reason a refused sibling never started', () => {
    // Kronn writes a reason for every refused start. Until 0.13.0 nothing
    // carried it out of the database and the placeholder simply vanished, so
    // "two of my three agents did nothing" had no answer short of opening
    // SQLite.
    const discussion = {
      id: 'disc-refused', agent: 'Custom', participants: [], awaiting_agent: false, messages: [],
      active_agent_dispatches: [
        {
          id: 'job-refused', trigger_message_id: 'u-1', agent_type: 'ClaudeCode', status: 'Failed',
          last_error: 'the selected external API connection no longer matches this agent target',
        },
      ],
    } as unknown as Discussion;

    expect(pendingAgentReplies(discussion)).toEqual([
      {
        id: 'job-refused', triggerMessageId: 'u-1', agent: 'ClaudeCode', status: 'Failed',
        lastError: 'the selected external API connection no longer matches this agent target',
        queuePosition: null,
      },
    ]);
  });

  it('keeps duplicate agents separate when two turns both have active jobs', () => {
    const discussion = {
      id: 'disc-overlap', agent: 'LiteLlm', participants: ['LiteLlm', 'Ollama'],
      awaiting_agent: true,
      messages: [],
      active_agent_dispatches: [
        { id: 'job-old', trigger_message_id: 'u-old', agent_type: 'Ollama', status: 'Running' },
        { id: 'job-new', trigger_message_id: 'u-new', agent_type: 'Ollama', status: 'Pending' },
      ],
    } as unknown as Discussion & { active_agent_dispatches: Array<{
      id: string; trigger_message_id: string; agent_type: 'Ollama'; status: string;
    }> };

    expect(pendingAgentReplies(discussion)).toEqual([
      { id: 'job-old', triggerMessageId: 'u-old', agent: 'Ollama', status: 'Running', lastError: null, queuePosition: null },
      { id: 'job-new', triggerMessageId: 'u-new', agent: 'Ollama', status: 'Pending', lastError: null, queuePosition: null },
    ]);
  });

  it('places a late agent reply inside its source turn without rewriting durable order', () => {
    const messages = [
      { id: 'u-old', role: 'User', channel: 'main', content: 'first' },
      { id: 'a-fast', role: 'Agent', channel: 'main', content: 'fast', reply_to_message_id: 'u-old' },
      { id: 'u-new', role: 'User', channel: 'main', content: 'second' },
      { id: 'a-late', role: 'Agent', channel: 'main', content: 'late', reply_to_message_id: 'u-old' },
      { id: 'a-new', role: 'Agent', channel: 'main', content: 'new', reply_to_message_id: 'u-new' },
    ] as Discussion['messages'];

    expect(messagesInConversationOrder(messages).map(message => message.id)).toEqual([
      'u-old', 'a-fast', 'a-late', 'u-new', 'a-new',
    ]);
    expect(messages.map(message => message.id)).toEqual([
      'u-old', 'a-fast', 'u-new', 'a-late', 'a-new',
    ]);
  });

  it('keeps a late nested agent handoff inside the originating human turn', () => {
    const messages = [
      { id: 'u-old', role: 'User', channel: 'main', content: 'first' },
      { id: 'a-source', role: 'Agent', channel: 'main', content: '@ollama help', reply_to_message_id: 'u-old' },
      { id: 'u-new', role: 'User', channel: 'main', content: 'second' },
      { id: 'a-child', role: 'Agent', channel: 'main', content: 'handoff answer', reply_to_message_id: 'a-source' },
    ] as Discussion['messages'];

    expect(messagesInConversationOrder(messages).map(message => message.id)).toEqual([
      'u-old', 'a-source', 'a-child', 'u-new',
    ]);
  });

  it('falls back to durable order for missing or cyclic reply chains', () => {
    const messages = [
      { id: 'u-1', role: 'User', channel: 'main', content: 'first' },
      { id: 'a-cycle-1', role: 'Agent', channel: 'main', content: 'one', reply_to_message_id: 'a-cycle-2' },
      { id: 'a-cycle-2', role: 'Agent', channel: 'main', content: 'two', reply_to_message_id: 'a-cycle-1' },
      { id: 'a-missing', role: 'Agent', channel: 'main', content: 'missing', reply_to_message_id: 'unknown' },
    ] as Discussion['messages'];

    expect(messagesInConversationOrder(messages).map(message => message.id)).toEqual([
      'u-1', 'a-cycle-1', 'a-cycle-2', 'a-missing',
    ]);
  });

  it('does not move a human threaded reply out of chronological order', () => {
    const messages = [
      { id: 'u-old', role: 'User', channel: 'main', content: 'first' },
      { id: 'a-old', role: 'Agent', channel: 'main', content: 'answer' },
      { id: 'u-new', role: 'User', channel: 'main', content: 'reply', reply_to_message_id: 'u-old' },
    ] as Discussion['messages'];

    expect(messagesInConversationOrder(messages).map(message => message.id)).toEqual([
      'u-old', 'a-old', 'u-new',
    ]);
  });

  it('preserves textual order, deduplicates and keeps @all explicit', () => {
    const mentions = composerMentions(
      'ClaudeCode',
      ['ClaudeCode', 'Codex', 'Vibe'],
      [cli(42, 'Codex')],
      labels,
    );
    const result = targetsFromComposerText(
      '@vibe puis @codex-cli et @codex-cli — @all',
      mentions,
    );

    expect(result.targetAll).toBe(true);
    expect(result.targets).toEqual([
      expect.objectContaining({ kind: 'agent', agent_type: 'Vibe' }),
      expect.objectContaining({ kind: 'cli', agent_type: 'Codex', cli_session_id: 42 }),
    ]);
  });

  it('treats mentions in inline and fenced code as documentation', () => {
    const mentions = composerMentions(
      'ClaudeCode',
      ['ClaudeCode', 'Codex', 'Vibe'],
      [cli(42, 'Codex')],
      labels,
    );
    const result = targetsFromComposerText(
      'Explique `@codex` puis ```md\n@codex-cli\n@all\n``` à @vibe.',
      mentions,
    );

    expect(result.targetAll).toBe(false);
    expect(result.targets).toEqual([
      expect.objectContaining({ kind: 'agent', agent_type: 'Vibe' }),
    ]);
  });

  it('treats quoted aliases and Markdown quotations as documentation', () => {
    const mentions = composerMentions(
      'ClaudeCode',
      ['ClaudeCode', 'Codex', 'Ollama', 'Vibe'],
      [],
      labels,
    );
    const result = targetsFromComposerText(
      [
        'Le popup affiche "@ollama&" mais je ne le sélectionne pas.',
        '« Routage demandé : @codex »',
        '> badge copié : @all',
        'La vraie demande va à @vibe.',
      ].join('\n'),
      mentions,
    );

    expect(result.targetAll).toBe(false);
    expect(result.targets).toEqual([
      expect.objectContaining({ kind: 'agent', agent_type: 'Vibe' }),
    ]);
  });
});

describe('composerMentions with external connections', () => {
  const target = (alias: string, id = 'conn-1') => ({
    agent: 'Custom' as const,
    connectionId: id,
    label: 'OpenRouter',
    trigger: `@${alias}`,
  });
  const labels = {
    discussionAgent: 'principal', punctualAgent: 'ponctuel', cli: 'cli', all: 'tous',
  };

  it('offers a configured external connection in the catalogue', () => {
    // The regression: AGENT_MENTIONS is a static list of the ten native
    // providers, so a connection had no way in whatever its alias — typing
    // "@open" only ever suggested @opencode.
    const mentions = composerMentions('ClaudeCode', ['ClaudeCode'], [], labels, [target('openrouter')]);
    const found = mentions.find(m => m.trigger === '@openrouter');
    expect(found, 'the connection must be mentionable').toBeDefined();
    expect(found?.type).toBe('Custom');
    expect(found?.target?.connection_id).toBe('conn-1');
  });

  it('pins each connection to its own id, so two cannot be confused', () => {
    const mentions = composerMentions('ClaudeCode', ['ClaudeCode'], [], labels, [
      target('openrouter', 'conn-1'),
      target('groq', 'conn-2'),
    ]);
    expect(mentions.find(m => m.trigger === '@openrouter')?.target?.connection_id).toBe('conn-1');
    expect(mentions.find(m => m.trigger === '@groq')?.target?.connection_id).toBe('conn-2');
  });

  it('keeps two distinct LiteLLM targets and deduplicates only repeated aliases', () => {
    const team = { ...target('litellm-team', 'conn-9'), agent: 'LiteLlm' as const };
    const mentions = composerMentions('ClaudeCode', ['ClaudeCode', 'LiteLlm'], [], labels, [team]);
    const selected = targetsFromComposerText('@litellm @litellm-team @litellm-team go', mentions).targets;
    expect(selected.map(t => t.connection_id ?? null)).toEqual([null, 'conn-9']);
  });

  it('never sends a native mention to an unavailable named principal', () => {
    const mentions = composerMentions('LiteLlm', ['LiteLlm'], [], labels, [], 'conn-9');
    const selected = targetsFromComposerText('@litellm go', mentions).targets;
    expect(selected[0]?.kind).toBe('agent');
  });

  // KT-2670 — both run the LiteLLM agent: each alias keeps its own endpoint,
  // whichever of the two leads the room.
  it('tells a second LiteLLM connection from the native LiteLLM', () => {
    const team = { ...target('litellm-team', 'conn-9'), agent: 'LiteLlm' as const };
    for (const [principal, native, named] of [
      [null, 'discussion_agent', 'agent'],
      ['conn-9', 'agent', 'discussion_agent'],
    ] as const) {
      const mentions = composerMentions('LiteLlm', ['LiteLlm'], [], labels, [team], principal);
      expect(targetsFromComposerText('@litellm-team go', mentions).targets).toEqual([
        expect.objectContaining({ kind: named, agent_type: 'LiteLlm', connection_id: 'conn-9' }),
      ]);
      const [target] = targetsFromComposerText('@litellm go', mentions).targets;
      expect(target).toMatchObject({ kind: native, agent_type: 'LiteLlm' });
      expect(target.connection_id).toBeUndefined();
    }
  });

  it('keeps native agents and @all untouched', () => {
    const mentions = composerMentions('ClaudeCode', ['ClaudeCode'], [], labels, [target('openrouter')]);
    expect(mentions.some(m => m.trigger === '@all')).toBe(true);
    expect(mentions.some(m => m.trigger === '@claude')).toBe(true);
  });

  it('adds nothing when no connection is configured', () => {
    const before = composerMentions('ClaudeCode', ['ClaudeCode'], [], labels);
    const after = composerMentions('ClaudeCode', ['ClaudeCode'], [], labels, []);
    expect(after).toEqual(before);
  });
});

describe('targetsForCurrentAgent', () => {
  it('addresses the agent the discussion has now, and leaves the others alone', () => {
    const punctual = { kind: 'agent', agent_type: 'ClaudeCode', cli_session_id: null } as const;
    expect(targetsForCurrentAgent([
      { kind: 'discussion_agent', agent_type: 'ClaudeCode', cli_session_id: null, connection_id: 'old', tier: 'reasoning' },
      punctual,
    ], { agent: 'Codex', connection_id: null })).toEqual([
      { kind: 'discussion_agent', agent_type: 'Codex', cli_session_id: null, connection_id: null, tier: 'reasoning' },
      punctual,
    ]);
  });
});
