import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { readFileSync } from 'node:fs';
import { buildApiMock } from '../../test/apiMock';

vi.mock('../../lib/api', () => buildApiMock());
vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key, tp: (key: string, count: number) => `${key}:${count}` }),
}));

import { discussions as discussionsApi, trust as trustApi } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import { ChatHeader } from '../ChatHeader';
import { AgentSwitchPicker } from '../AgentSwitchPicker';
import type { AgentDetection, AgentType, Discussion, ModelTiersConfig } from '../../types/generated';
import type { ToastFn } from '../../hooks/useToast';
import type { ExternalApiConnectionView } from '../../lib/api';

const noop = () => {};
const t = (key: string, ...args: (string | number)[]) =>
  args.length ? `${key}(${args.join(',')})` : key;

function makeDiscussion(): Discussion {
  return {
    id: 'disc-agent-switch',
    project_id: null,
    title: 'Agent picker',
    agent: 'ClaudeCode',
    language: 'fr',
    participants: ['ClaudeCode'],
    messages: [],
    message_count: 0,
    non_system_message_count: 0,
    tier: 'default',
    summary_strategy: 'OnDemand',
    introspection_call_count: 0,
    archived: false,
    pinned: false,
    pin_first_message: false,
    workspace_mode: 'Direct',
    workspace_path: null,
    created_at: '2026-07-24T00:00:00Z',
    updated_at: '2026-07-24T00:00:00Z',
    awaiting_agent: false,
  };
}

function makeAgent(agentType: AgentType, enabled = true): AgentDetection {
  return {
    name: agentType,
    agent_type: agentType,
    installed: true,
    enabled,
    path: `/bin/${agentType}`,
    version: '1.0.0',
    latest_version: null,
    origin: 'test',
    install_command: null,
    host_managed: false,
    host_label: null,
    runtime_available: false,
    rtk_available: false,
    rtk_hook_configured: false,
  };
}

function renderHeader(options: {
  sending?: boolean;
  onAgentSwitch?: (agent: AgentType) => void;
  onDiscussionUpdated?: () => void;
  onOpenDetails?: () => void;
  detailsOpen?: boolean;
  toast?: ToastFn;
  modelTiers?: ModelTiersConfig;
  discussion?: Discussion;
  externalConnections?: ExternalApiConnectionView[];
  isMobile?: boolean;
  onToggleSidebar?: () => void;
  onExport?: () => void;
  onArchive?: () => void;
  onDelete?: () => void;
} = {}) {
  const sending = options.sending ?? false;
  const onAgentSwitch = options.onAgentSwitch ?? vi.fn<(agent: AgentType) => void>();
  const onDiscussionUpdated = options.onDiscussionUpdated ?? vi.fn();
  const toast = options.toast ?? vi.fn<ToastFn>();
  const header = (discussion: Discussion) => (
    <ChatHeader
      discussion={discussion}
      agents={[
        makeAgent('ClaudeCode'),
        makeAgent('Codex'),
        makeAgent('GeminiCli', false),
      ]}
      {...(options.modelTiers === undefined ? {} : { modelTiers: options.modelTiers })}
      {...(options.externalConnections === undefined ? {} : { externalConnections: options.externalConnections })}
      isMobile={options.isMobile ?? false}
      sending={sending}
      onOpenDetails={options.onOpenDetails ?? noop}
      {...(options.detailsOpen === undefined ? {} : { detailsOpen: options.detailsOpen })}
      onToggleSidebar={options.onToggleSidebar ?? noop}
      {...(options.onExport === undefined ? {} : { onExport: options.onExport })}
      {...(options.onArchive === undefined ? {} : { onArchive: options.onArchive })}
      onDelete={options.onDelete ?? noop}
      onDiscussionUpdated={onDiscussionUpdated}
      onAgentSwitch={onAgentSwitch}
      toast={toast}
      t={t}
    />
  );
  const view = render(header(options.discussion ?? makeDiscussion()));
  return {
    onAgentSwitch, onDiscussionUpdated, toast,
    /** The same header, after the discussion was saved. */
    rerender: (discussion: Discussion) => view.rerender(header(discussion)),
  };
}

describe('ChatHeader — shared agent switcher', () => {
  beforeEach(() => {
    vi.mocked(discussionsApi.update).mockReset().mockResolvedValue(undefined);
    vi.mocked(discussionsApi.nativeAgentMode).mockReset().mockResolvedValue({ disabled: false });
    vi.mocked(discussionsApi.workspaces).mockReset().mockResolvedValue([]);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  // KT-1898 — the title is the page's h1; Rename moved from a pencil beside it to
  // the "…" menu, and a double click on the title still renames in place.
  it('names the discussion as the h1 and renames it from the menu or a double click', async () => {
    const onDiscussionUpdated = vi.fn();
    renderHeader({ onDiscussionUpdated });
    const heading = screen.getByRole('heading', { level: 1 });
    expect(heading).toHaveTextContent('Agent picker');
    expect(screen.queryByRole('button', { name: 'disc.editTitle' })).toBeNull();

    fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
    fireEvent.click(screen.getByRole('menuitem', { name: 'disc.editTitle' }));
    const input = within(heading).getByRole('textbox', { name: 'disc.editTitle' });
    fireEvent.change(input, { target: { value: 'Renamed' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => expect(discussionsApi.update).toHaveBeenCalledWith('disc-agent-switch', { title: 'Renamed' }));

    fireEvent.doubleClick(screen.getByText('Agent picker'));
    expect(within(heading).getByRole('textbox', { name: 'disc.editTitle' })).toBeInTheDocument();
  });

  it('renders the durable OpenRouter alias instead of the Custom wire type', async () => {
    const discussion = makeDiscussion() as Discussion & {
      message_targets: Record<string, Array<{
        kind: 'discussion_agent';
        agent_type: 'Custom';
        connection_id: string;
        tier: 'default';
      }>>;
    };
    discussion.agent = 'Custom';
    discussion.messages = [{
      id: 'initial-message',
      role: 'User',
      channel: 'main',
      content: '@openrouter translate this',
      agent_type: null,
      timestamp: '2026-08-30T12:00:00Z',
      tokens_used: 0,
      auth_mode: null,
    }];
    discussion.message_targets = {
      'initial-message': [{
        kind: 'discussion_agent',
        agent_type: 'Custom',
        connection_id: 'conn-openrouter',
        tier: 'default',
      }],
    };
    renderHeader({
      discussion,
      externalConnections: [{
        id: 'conn-openrouter',
        display_name: 'OpenRouter',
        mention_alias: 'openrouter',
        endpoint: 'https://openrouter.ai/api/v1',
        credential_slug: 'openrouter',
        origin_preset: 'open_router',
        economy_model: 'qwen/qwen3.8-flash',
        default_model: 'z-ai/glm-5.3',
        reasoning_model: 'z-ai/glm-5.3',
        created_at: '2026-08-30T12:00:00Z',
        updated_at: '2026-08-30T12:00:00Z',
        has_credential: true,
      }],
    });

    const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
    await waitFor(() => expect(trigger).toBeEnabled());
    expect(trigger).toHaveTextContent('@openrouter');
    expect(trigger).not.toHaveTextContent('Custom');
  });

  // KT-2453 — the discussion's own connection is the one its next turn runs on:
  // the header names it and its model, like the picker, among two Custom connections.
  describe('a room switched to another Custom connection', () => {
    const connection = (id: string, name: string, alias: string, model: string): ExternalApiConnectionView => ({
      id, display_name: name, mention_alias: alias, endpoint: 'https://example.invalid/v1',
      credential_slug: alias, origin_preset: 'open_router',
      economy_model: null, default_model: model, reasoning_model: null,
      created_at: '', updated_at: '', has_credential: true,
    });
    const connections = [
      connection('conn-openrouter', 'OpenRouter', 'openrouter', 'openrouter/auto'),
      connection('conn-mistral', 'Mistral', 'mistral', 'mistral/medium'),
    ];
    const header = async () => {
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      return trigger;
    };

    it('names the connection before any turn ran on it', async () => {
      renderHeader({
        discussion: { ...makeDiscussion(), agent: 'Custom', participants: ['Custom'], connection_id: 'conn-openrouter' },
        externalConnections: connections,
      });
      const trigger = await header();
      expect(trigger).toHaveTextContent('@openrouter');
      expect(trigger).not.toHaveTextContent('Custom');
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('openrouter/auto');
    });

    it('names the new connection, not the one an earlier turn targeted', async () => {
      const discussion = makeDiscussion() as Discussion & { message_targets: Record<string, Array<{
        kind: 'discussion_agent'; agent_type: 'Custom'; connection_id: string;
      }>> };
      discussion.agent = 'Custom';
      discussion.connection_id = 'conn-mistral';
      discussion.messages = [{
        id: 'ask-1', role: 'User', channel: 'main', content: '@openrouter hello', agent_type: null,
        timestamp: '2026-12-17T09:00:00Z', tokens_used: 0, auth_mode: null,
      }];
      discussion.message_targets = {
        'ask-1': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: 'conn-openrouter' }],
      };
      renderHeader({ discussion, externalConnections: connections });
      const trigger = await header();
      expect(trigger).toHaveTextContent('@mistral');
      expect(trigger).not.toHaveTextContent('@openrouter');
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('mistral/medium');

      fireEvent.click(trigger);
      expect(screen.getByRole('menuitem', { name: 'Mistral · disc.tier.default' })).toBeDisabled();
      expect(screen.getByRole('menuitem', { name: 'OpenRouter · disc.tier.default' })).toBeEnabled();
    });
  });

  it('persists an agent and AI mode together from the quick picker', async () => {
    const { onAgentSwitch } = renderHeader();
    const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });

    expect(trigger).toHaveClass('kr-agent-switch-btn');
    expect(trigger).toHaveTextContent('@claude');
    expect(trigger).toHaveTextContent('disc.targetDiscussionAgent');
    expect(trigger).toHaveTextContent('🎯');
    await waitFor(() => expect(trigger).toBeEnabled());
    fireEvent.click(trigger);
    const menu = screen.getByRole('menu');
    const picker = screen.getByRole('dialog', { name: 'disc.switchAgentAndTier' });
    expect(picker.parentElement).toBe(document.body);
    expect(picker).toContainElement(menu);
    expect(menu).not.toContainElement(screen.getByRole('searchbox', { name: 'agentPicker.search' }));
    expect(screen.getByRole('menuitem', { name: 'Claude Code · disc.tier.default' })).toBeDisabled();
    expect(screen.getByRole('menuitem', { name: 'Codex · disc.tier.reasoning' })).toBeEnabled();
    expect(screen.queryByRole('group', { name: 'Gemini CLI' })).toBeNull();

    const codexOption = screen.getByRole('menuitem', { name: 'Codex · disc.tier.reasoning' });
    fireEvent.mouseDown(codexOption);
    fireEvent.click(codexOption);
    fireEvent.click(codexOption);

    await waitFor(() => {
      expect(discussionsApi.update).toHaveBeenCalledTimes(1);
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { agent: 'Codex', tier: 'reasoning', connection_id: null },
      );
      expect(onAgentSwitch).toHaveBeenCalledTimes(1);
      expect(onAgentSwitch).toHaveBeenCalledWith('Codex');
    });
    expect(screen.queryByRole('menu')).toBeNull();
  });

  it('changes only the AI mode without forcing an agent switch', async () => {
    const { onAgentSwitch } = renderHeader();
    const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
    await waitFor(() => expect(trigger).toBeEnabled());
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole('menuitem', {
      name: 'Claude Code · disc.tier.economy',
    }));

    await waitFor(() => {
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { agent: 'ClaudeCode', tier: 'economy', connection_id: null },
      );
      expect(onAgentSwitch).toHaveBeenCalledWith('ClaudeCode');
    });
  });

  it('shows the resolved concrete model in hover titles', async () => {
    const blank = { economy: null, default: null, reasoning: null };
    renderHeader({
      modelTiers: {
        claude_code: { ...blank, default: 'sonnet' },
        codex: { ...blank, reasoning: 'gpt-company-review' },
        open_code: { ...blank },
        gemini_cli: { ...blank },
        kiro: { ...blank },
        vibe: { ...blank },
        copilot_cli: { ...blank },
        ollama: { ...blank },
        lite_llm: { ...blank },
        nvidia: { ...blank },
      },
    });
    const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
    await waitFor(() => expect(trigger).toBeEnabled());
    expect(trigger).toHaveAttribute(
      'title',
      'disc.switchAgentAndTier · disc.tier.default · sonnet',
    );

    fireEvent.click(trigger);
    // KT-1885 — the tooltip names the model, then the tier's catalogue state.
    expect(screen.getByRole('menuitem', {
      name: 'Codex · disc.tier.reasoning',
    }).getAttribute('title')).toMatch(/^disc\.tier\.reasoning · gpt-company-review(?: — |$)/);
  });

  /// KT-1935 — the role used to replace the model on the button. Now the
  /// agent, its role and the concrete model are visible together.
  describe('agent, role and model together', () => {
    const blank = { economy: null, default: null, reasoning: null };
    const tiers: ModelTiersConfig = {
      claude_code: { ...blank, default: 'sonnet' },
      codex: { ...blank },
      open_code: { ...blank },
      gemini_cli: { ...blank },
      kiro: { ...blank },
      vibe: { ...blank },
      copilot_cli: { ...blank },
      ollama: { ...blank },
      lite_llm: { ...blank },
      nvidia: { ...blank },
    };
    const agentReply = (id: string, model: string | null, extra: Partial<Discussion['messages'][number]> = {}) => ({
      id,
      role: 'Agent' as const,
      channel: 'main' as const,
      content: 'reply',
      agent_type: 'ClaudeCode' as const,
      timestamp: '2026-11-20T10:00:00Z',
      tokens_used: 0,
      auth_mode: null,
      model,
      ...extra,
    });

    it('shows the agent, its role as its own label and the concrete model on the switchable button', async () => {
      renderHeader({ modelTiers: tiers });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());

      expect(trigger).toHaveTextContent('@claude');
      const role = within(trigger).getByText('disc.targetDiscussionAgent', { selector: '.ui-agent-identity-role span' });
      expect(role).toHaveTextContent(/^disc\.targetDiscussionAgent$/);
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('sonnet');
      // The tier stays an icon, its name its accessible name.
      expect(trigger.querySelector('.ui-agent-identity-tier')).toHaveAttribute(
        'aria-label', 'disc.tier.default · sonnet',
      );
    });

    it('shows the saved discussion model next to the role', async () => {
      renderHeader({ modelTiers: tiers, discussion: { ...makeDiscussion(), model: 'opus' } });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      expect(within(trigger).getByText('disc.targetDiscussionAgent', { selector: '.ui-agent-identity-role span' })).toBeInTheDocument();
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('opus');
    });

    it('falls back to the model of the last agent reply when nothing resolves one', async () => {
      const discussion = makeDiscussion();
      discussion.agent = 'Codex';
      discussion.messages = [
        { ...agentReply('older', 'gpt-old'), agent_type: 'Codex' },
        { ...agentReply('newer', 'gpt-5.5-codex'), agent_type: 'Codex' },
        // Another agent's reply, or one without a model, names nothing for Codex.
        agentReply('other-agent', 'sonnet'),
        { ...agentReply('no-model', null), agent_type: 'Codex' },
      ];
      renderHeader({ modelTiers: tiers, discussion });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());

      expect(within(trigger).getByText('disc.targetDiscussionAgent', { selector: '.ui-agent-identity-role span' })).toBeInTheDocument();
      const model = trigger.querySelector('[data-testid="agent-identity-model"]');
      expect(model).toHaveTextContent('gpt-5.5-codex');
      expect(model).not.toHaveTextContent('disc.targetDiscussionAgent');
      expect(model).not.toHaveTextContent('config.defaultModel');
      expect(trigger).toHaveAttribute('title', 'disc.switchAgentAndTier · disc.tier.default · gpt-5.5-codex');
    });

    it('names the default model of the agent when no reply recorded one', async () => {
      const discussion = makeDiscussion();
      discussion.agent = 'Codex';
      discussion.messages = [
        // Recorded on another tier: not what runs now.
        { ...agentReply('economy', 'gpt-mini', { model_tier: 'economy' }), agent_type: 'Codex' },
      ];
      renderHeader({ modelTiers: tiers, discussion });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());

      const model = trigger.querySelector('[data-testid="agent-identity-model"]');
      // KT-1936 — the explicit unknown state, not a blank or the tier.
      expect(model).toHaveTextContent('ui.agentIdentity.model.providerDefault');
      expect(model).toHaveAttribute('data-state', 'providerDefault');
      expect(model).not.toHaveTextContent('config.defaultModel');
      expect(model).not.toHaveTextContent('disc.tier.default');
    });

    // KT-2013 — a reply does not say it ran an exact model: once that model is
    // cleared on a mode that names none, the header does not fall back to it.
    it('names no exact model the discussion just cleared, on a mode without a configured model', async () => {
      const held = makeDiscussion();
      held.agent = 'Codex';
      held.model = 'gpt-exact-pin';
      held.messages = [
        { ...agentReply('mode-reply', 'gpt-5.5-codex'), agent_type: 'Codex' },
        { ...agentReply('exact-reply', 'gpt-exact-pin'), agent_type: 'Codex' },
      ];
      const { rerender } = renderHeader({ modelTiers: tiers, discussion: held });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('gpt-exact-pin');

      // The exact model is cleared: the next turn runs the mode, not the pin.
      rerender({ ...held, model: null });
      const model = trigger.querySelector('[data-testid="agent-identity-model"]');
      expect(model).not.toHaveTextContent('gpt-exact-pin');
      expect(model).toHaveTextContent('gpt-5.5-codex');
      expect(trigger.querySelector('.kr-agent-switch-custom')).toBeNull();
    });

    // KT-2013 — a reply of another connection is not the model of this one.
    it('names no reply of another connection of a Custom agent', async () => {
      const connection = (id: string, alias: string): ExternalApiConnectionView => ({
        id, display_name: alias, mention_alias: alias, endpoint: 'https://example.invalid/v1',
        credential_slug: alias, origin_preset: 'open_router',
        economy_model: null, default_model: null, reasoning_model: 'vendor/reasoner',
        created_at: '', updated_at: '', has_credential: true,
      });
      const discussion = makeDiscussion() as Discussion & { message_targets: Record<string, Array<{
        kind: 'discussion_agent'; agent_type: 'Custom'; connection_id: string;
      }>> };
      discussion.agent = 'Custom';
      const user = (id: string) => ({ ...agentReply(id, null), role: 'User' as const, agent_type: null });
      discussion.messages = [
        user('ask-a'),
        { ...agentReply('reply-a', 'vendor/model-of-a'), agent_type: 'Custom', reply_to_message_id: 'ask-a' },
        user('ask-b'),
        { ...agentReply('reply-b', 'vendor/model-of-b'), agent_type: 'Custom', reply_to_message_id: 'ask-b' },
      ];
      discussion.message_targets = {
        'ask-a': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: 'conn-a' }],
        'ask-b': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: 'conn-b' }],
      };
      renderHeader({ modelTiers: tiers, discussion, externalConnections: [connection('conn-a', 'alpha'), connection('conn-b', 'beta')] });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      // The discussion runs on conn-a (its first turn's target): conn-b's reply is not its model.
      expect(trigger).toHaveTextContent('@alpha');
      const model = trigger.querySelector('[data-testid="agent-identity-model"]');
      expect(model).toHaveTextContent('vendor/model-of-a');
      expect(model).not.toHaveTextContent('vendor/model-of-b');
    });

    // KT-2013 (review) — an ordinary turn names no connection: it inherits the
    // discussion's, so its reply is this connection's model.
    it('names the reply of an ordinary turn of a connection-backed discussion', async () => {
      const connection = (id: string, alias: string): ExternalApiConnectionView => ({
        id, display_name: alias, mention_alias: alias, endpoint: 'https://example.invalid/v1',
        credential_slug: alias, origin_preset: 'open_router',
        economy_model: null, default_model: null, reasoning_model: 'vendor/reasoner',
        created_at: '', updated_at: '', has_credential: true,
      });
      const discussion = makeDiscussion() as Discussion & { message_targets: Record<string, Array<{
        kind: 'discussion_agent'; agent_type: 'Custom'; connection_id?: string | null;
      }>> };
      discussion.agent = 'Custom';
      const user = (id: string) => ({ ...agentReply(id, null), role: 'User' as const, agent_type: null });
      discussion.messages = [
        user('ask-a'),
        { ...agentReply('reply-a', 'vendor/model-of-a'), agent_type: 'Custom', reply_to_message_id: 'ask-a' },
        user('ask-plain'),
        { ...agentReply('reply-plain', 'vendor/model-ordinary'), agent_type: 'Custom', reply_to_message_id: 'ask-plain' },
        user('ask-no-connection'),
        { ...agentReply('reply-no-connection', 'vendor/model-ordinary-2'), agent_type: 'Custom', reply_to_message_id: 'ask-no-connection' },
        user('ask-b'),
        { ...agentReply('reply-b', 'vendor/model-of-b'), agent_type: 'Custom', reply_to_message_id: 'ask-b' },
      ];
      discussion.message_targets = {
        'ask-a': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: 'conn-a' }],
        // `ask-plain` has no target; this one a discussion-agent target without a connection.
        'ask-no-connection': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: null }],
        'ask-b': [{ kind: 'discussion_agent', agent_type: 'Custom', connection_id: 'conn-b' }],
      };
      renderHeader({ modelTiers: tiers, discussion, externalConnections: [connection('conn-a', 'alpha'), connection('conn-b', 'beta')] });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      expect(trigger).toHaveTextContent('@alpha');
      const model = trigger.querySelector('[data-testid="agent-identity-model"]');
      // The mention of conn-b is skipped; the ordinary turn before it is read.
      expect(model).toHaveTextContent('vendor/model-ordinary-2');
      expect(model).toHaveAttribute('data-state', 'id');
    });

    it('keeps the role and the model together in the static form', () => {
      render(
        <AgentSwitchPicker
          currentAgent="ClaudeCode"
          availableAgents={['ClaudeCode']}
          title="disc.switchAgentAndTier"
          ariaLabel="disc.switchAgentAndTier"
          displayName="@claude"
          role="disc.targetDiscussionAgent"
          currentTier="default"
          modelTiers={tiers}
          defaultModelLabel="config.defaultModel"
          currentModelFallback="claude-sonnet-4-5"
        />,
      );
      expect(screen.queryByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ })).toBeNull();
      const label = document.querySelector('.kr-agent-switch-static')!;
      expect(label).toHaveTextContent('@claude');
      expect(within(label as HTMLElement).getByText('disc.targetDiscussionAgent', { selector: '.ui-agent-identity-role span' }))
        .toHaveTextContent('disc.targetDiscussionAgent');
      expect(label.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('sonnet');
    });

    it('names the fallback model, not the role, in the static form', () => {
      render(
        <AgentSwitchPicker
          currentAgent="Codex"
          availableAgents={['Codex']}
          title="disc.switchAgentAndTier"
          ariaLabel="disc.switchAgentAndTier"
          role="disc.targetDiscussionAgent"
          currentTier="default"
          modelTiers={tiers}
          defaultModelLabel="config.defaultModel"
          currentModelFallback="gpt-5.5-codex"
        />,
      );
      const model = document.querySelector('.kr-agent-switch-static [data-testid="agent-identity-model"]');
      expect(model).toHaveTextContent('gpt-5.5-codex');
    });
  });

  it('is disabled while the discussion is sending', () => {
    renderHeader({ sending: true });
    expect(screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ })).toBeDisabled();
  });

  // KT-1994 — the discussion's exact model (KT-1993) is « Personnalisé », not the mode's model.
  it('shows a saved discussion model before the catalogue is opened, as a custom model', async () => {
    renderHeader({ discussion: { ...makeDiscussion(), model: 'explicit-disc-model' } });
    const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
    await waitFor(() => expect(trigger).toBeEnabled());
    expect(trigger).toHaveAttribute('title', 'disc.switchAgentAndTier · agentPicker.custom · explicit-disc-model');
  });

  describe('a custom model (KT-1994)', () => {
    beforeEach(() => localStorage.clear());

    // KT-1994 review — the typed id is offered once, for the discussion's agent.
    it('a typed model id is saved as the discussion’s exact model, with its agent and connection', async () => {
      const { onAgentSwitch } = renderHeader();
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      fireEvent.click(trigger);
      fireEvent.change(screen.getByRole('searchbox', { name: 'agentPicker.search' }), { target: { value: 'claude-next-preview' } });
      const free = document.querySelectorAll<HTMLElement>('[data-kind="free"]');
      expect(free).toHaveLength(1);
      await act(async () => { fireEvent.click(free[0]); });
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { agent: 'ClaudeCode', connection_id: null, model: 'claude-next-preview' },
      );
      expect(onAgentSwitch).toHaveBeenCalledWith('ClaudeCode');
      expect(screen.queryByRole('menu')).toBeNull();
    });

    it('a refused id is reported next to the entry and the discussion keeps its choice', async () => {
      vi.mocked(discussionsApi.update).mockRejectedValue(new Error('model id must not start with "-"'));
      const { onAgentSwitch, toast } = renderHeader();
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      fireEvent.click(trigger);
      fireEvent.change(screen.getByRole('searchbox', { name: 'agentPicker.search' }), { target: { value: '-c' } });
      const free = document.querySelector<HTMLElement>('[data-kind="free"]')!;
      await act(async () => { fireEvent.click(free); });
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { agent: 'ClaudeCode', connection_id: null, model: '-c' },
      );
      const alert = screen.getByRole('alert');
      expect(alert).toHaveTextContent('model id must not start with "-"');
      expect(free.nextElementSibling).toBe(alert);
      expect(onAgentSwitch).not.toHaveBeenCalled();
      expect(toast).not.toHaveBeenCalled();
      expect(screen.getByRole('menu')).toBeInTheDocument();
    });

    it('after a reload the stored model is still « Personnalisé », checked under its agent; a mode leaves it', async () => {
      renderHeader({ discussion: { ...makeDiscussion(), model: 'claude-fable-b' } });
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      expect(trigger.querySelector('.kr-agent-switch-custom')).toHaveTextContent('agentPicker.custom');
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('claude-fable-b');
      fireEvent.click(trigger);
      const custom = screen.getByRole('menuitem', { name: 'Claude Code · agentPicker.custom · claude-fable-b' });
      expect(custom).toHaveAttribute('data-current', 'true');
      // The current mode clears it: sent as a tier, without a model.
      await act(async () => {
        fireEvent.click(screen.getByRole('menuitem', { name: 'Claude Code · disc.tier.default' }));
      });
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { agent: 'ClaudeCode', tier: 'default', connection_id: null },
      );
    });
  });

  it('keeps a refused title available to edit and explains the refusal once', async () => {
    vi.mocked(discussionsApi.update).mockRejectedValueOnce(new ApiRequestError('DB error', 'discussion_update'));
    const { toast } = renderHeader();
    fireEvent.doubleClick(screen.getByText('Agent picker'));
    const title = screen.getByRole('textbox', { name: 'disc.editTitle' });
    fireEvent.change(title, { target: { value: 'Draft title' } });
    fireEvent.keyDown(title, { key: 'Enter' });
    fireEvent.blur(title);
    await waitFor(() => expect(toast).toHaveBeenCalledWith('refusal.discussionUpdate', 'error'));
    expect(toast).toHaveBeenCalledTimes(1);
    expect(title).toHaveValue('Draft title');
  });

  it('keeps the choices open and reports the API error', async () => {
    vi.mocked(discussionsApi.update).mockRejectedValue(new Error('offline'));
    const { toast, onAgentSwitch } = renderHeader();

    const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
    await waitFor(() => expect(trigger).toBeEnabled());
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · disc.tier.default' }));

    await waitFor(() => expect(toast).toHaveBeenCalledWith('Error: offline', 'error'));
    expect(onAgentSwitch).not.toHaveBeenCalled();
    expect(screen.getByRole('menu')).toBeInTheDocument();
  });

  it('loads a persistent peer-only mode and can reactivate the native agent', async () => {
    vi.mocked(discussionsApi.nativeAgentMode).mockResolvedValue({ disabled: true });
    const { onDiscussionUpdated } = renderHeader();

    const enable = await screen.findByRole('button', { name: 'disc.nativeAgentEnable' });
    expect(enable).toHaveTextContent('disc.nativeAgentDisabled');
    expect(screen.queryByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ })).toBeNull();

    await act(async () => {
      fireEvent.click(enable);
      fireEvent.click(enable);
    });

    await waitFor(() => {
      expect(discussionsApi.update).toHaveBeenCalledTimes(1);
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { no_agent: false },
      );
      expect(onDiscussionUpdated).toHaveBeenCalledTimes(1);
    });
    expect(screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ })).toBeInTheDocument();
  });

  it('keeps the native control disabled until a failed mode read can be retried', async () => {
    vi.useFakeTimers();
    vi.mocked(discussionsApi.nativeAgentMode)
      .mockRejectedValueOnce(new Error('backend restarting'))
      .mockResolvedValueOnce({ disabled: true });
    renderHeader();

    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ })).toBeDisabled();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    expect(screen.getByRole('button', { name: 'disc.nativeAgentEnable' })).toHaveTextContent(
      'disc.nativeAgentDisabled',
    );
    expect(discussionsApi.nativeAgentMode).toHaveBeenCalledTimes(2);
  });

  it('disables the native fallback without changing the configured agent', async () => {
    const { onAgentSwitch } = renderHeader();
    const disable = await screen.findByRole('button', { name: 'disc.nativeAgentDisable' });
    await waitFor(() => expect(disable).toBeEnabled());

    await act(async () => {
      fireEvent.click(disable);
      fireEvent.click(disable);
    });

    await waitFor(() => {
      expect(discussionsApi.update).toHaveBeenCalledTimes(1);
      expect(discussionsApi.update).toHaveBeenCalledWith(
        'disc-agent-switch',
        { no_agent: true },
      );
    });
    expect(screen.getByTestId('disc-native-agent-disabled')).toHaveTextContent(
      'disc.nativeAgentDisabled',
    );
    expect(onAgentSwitch).not.toHaveBeenCalled();
  });
  /// KT-1898 — the discussion header is the shared DetailHeader: identity on
  /// the title row, the agent line under it, then Invite (neutral), Details and
  /// the "…" menu whose last item is Delete.
  describe('detail header slots (KT-1898)', () => {
    it('keeps the favourite, the id and the help on the title row', () => {
      renderHeader();
      const row = document.querySelector('.ui-header-title-row')!;
      expect(within(row as HTMLElement).getByRole('button', { name: 'disc.pin' })).toHaveAttribute('aria-pressed', 'false');
      const pill = row.querySelector('.disc-id-pill');
      expect(pill).toHaveAttribute('data-tour-id', 'discussion-id-pill');
      expect(within(row as HTMLElement).getByRole('button', { name: 'contextHelp.discussion.title' })).toBeInTheDocument();
      expect(document.querySelector('.disc-chat-context-project')).toBeNull();
      expect(document.querySelector('.disc-worktree-badge')).toBeNull();
    });

    it('pins the discussion from the star', async () => {
      const onDiscussionUpdated = vi.fn();
      renderHeader({ onDiscussionUpdated });
      fireEvent.click(screen.getByRole('button', { name: 'disc.pin' }));
      await waitFor(() => expect(discussionsApi.update).toHaveBeenCalledWith('disc-agent-switch', { pinned: true }));
      expect(onDiscussionUpdated).toHaveBeenCalled();
    });

    it('orders the actions Invite, Details, "…" with no solid primary button', () => {
      renderHeader();
      const actions = document.querySelector('.ui-header-actions')!;
      const buttons = [...actions.querySelectorAll('button')];
      const invite = document.querySelector('.disc-participants-invite-btn')!;
      const details = screen.getByTestId('disc-header-details-btn');
      const menu = screen.getByTestId('disc-header-menu-btn');
      expect(buttons).toEqual([invite, details, menu]);
      expect(invite).toHaveAttribute('data-variant', 'neutral');
      expect(actions.querySelector('[data-variant="primary"]')).toBeNull();
    });

    it('keeps the agent on/off control first in the scrolling track', async () => {
      renderHeader();
      const line = document.querySelector('.ui-header-description > .kr-header-line')!;
      expect(line).toHaveClass('disc-room-header-line');
      const track = line.querySelector('.kr-header-line-scroller > .kr-header-line-track')!;
      await waitFor(() => {
        expect(track.firstElementChild?.classList.contains('disc-native-agent-control')).toBe(true);
      });
      const order = Array.from(track.children).map(child => child.className);
      expect(order.indexOf('disc-participants-row')).toBeGreaterThan(0);
      expect(line.lastElementChild).toHaveClass('kr-header-line-end');
    });

    it('pins one access chip first under the title, before the scrolling agents: the level in force and the requests waiting (KT-2103)', async () => {
      vi.mocked(trustApi.get).mockResolvedValue({
        setting: { scope: 'room', scope_id: 'disc-1', grants: true },
        effective: { level: 'trusted', source: 'instance', explicit: true },
        agents: [],
        instance_level_explicit: true,
        migration_rows: [],
      });
      vi.mocked(discussionsApi.scope).mockResolvedValue({
        discussion_id: 'disc-1', primary_project_id: null, grants: [], revoked: [], fingerprint: 'fp', requestable: [], code_access: [],
        requests: [{
          id: 'r1', discussion_id: 'disc-1', project_id: 'p2', project_name: 'api', requested_name: 'api', access: 'read',
          reason: 'docs', requested_by: '@Codex', status: 'pending', decided_by: null, decided_at: null, granted_access: null,
          created_at: '2026-11-29T10:00:00Z',
        }],
      });
      const onOpenDetails = vi.fn();
      renderHeader({ onOpenDetails });
      const chips = await screen.findAllByTestId('access-chip');
      expect(chips).toHaveLength(1);
      const line = document.querySelector('.ui-header-description > .kr-header-line')!;
      expect(line.firstElementChild).toBe(chips[0]);
      expect(chips[0].nextElementSibling).toHaveClass('kr-header-line-scroller');
      expect(line.lastElementChild).toHaveClass('kr-header-line-end');
      expect(within(chips[0]).getByText('trust.level.trusted')).toBeTruthy();
      expect((await within(chips[0]).findByTestId('access-chip-pending')).textContent).toBe('access.chip.pending:1');
      expect(screen.queryByTestId('disc-scope-chip')).toBeNull();
      expect(screen.queryByTestId('trust-badge-room')).toBeNull();
      fireEvent.click(chips[0]);
      expect(onOpenDetails).toHaveBeenCalledTimes(1);
      vi.mocked(trustApi.get).mockReset().mockResolvedValue(null as never);
      vi.mocked(discussionsApi.scope).mockReset().mockResolvedValue(null as never);
    });

    it('has one Details button, among the actions, with the open-side-panel icon', () => {
      renderHeader();
      const buttons = screen.getAllByTestId('disc-header-details-btn');
      expect(buttons).toHaveLength(1);
      const button = buttons[0];
      expect(button.closest('.ui-header-actions')).not.toBeNull();
      expect(button.closest('.ui-header-description')).toBeNull();
      expect(button).toHaveTextContent('ui.detail.details');
      expect(button).toHaveAttribute('aria-controls', 'detail-panel-discussion');
      expect(button.querySelector('svg.lucide-panel-right-open')).not.toBeNull();
    });

    it('opens the side panel instead of unfolding a third row', () => {
      const onOpenDetails = vi.fn();
      renderHeader({ onOpenDetails });
      fireEvent.click(screen.getByTestId('disc-header-details-btn'));
      expect(onOpenDetails).toHaveBeenCalledTimes(1);
      expect(document.querySelector('.disc-chat-header-details')).toBeNull();
    });

    it('reads as expanded while the panel is showing', () => {
      renderHeader({ detailsOpen: true });
      expect(screen.getByTestId('disc-header-details-btn')).toHaveAttribute('aria-expanded', 'true');
    });

    it('ends the "…" menu with Delete: Rename, Export, Archive, then Delete in danger', () => {
      const onExport = vi.fn();
      const onArchive = vi.fn();
      const onDelete = vi.fn();
      renderHeader({ onExport, onArchive, onDelete });
      fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
      const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
      expect(items.map(item => item.textContent)).toEqual([
        'disc.editTitle', 'disc.portability.export', 'disc.archive', 'disc.panelRail.delete',
      ]);
      expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
      fireEvent.click(items[1]);
      expect(onExport).toHaveBeenCalledTimes(1);
      fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
      fireEvent.click(screen.getByRole('menuitem', { name: 'disc.archive' }));
      expect(onArchive).toHaveBeenCalledTimes(1);
      fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
      fireEvent.click(screen.getByRole('menuitem', { name: 'disc.panelRail.delete' }));
      expect(onDelete).toHaveBeenCalledTimes(1);
    });

    it('offers no Rename on a validation discussion, Delete still last', () => {
      renderHeader({ discussion: { ...makeDiscussion(), title: 'Validation audit AI' } });
      fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
      const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
      expect(items.map(item => item.textContent)).not.toContain('disc.editTitle');
      expect(items[items.length - 1]).toHaveTextContent('disc.panelRail.delete');
    });

    it('opens the sidebar from the back arrow and, from 640 to 767 px, from the sidebar button', () => {
      const onToggleSidebar = vi.fn();
      renderHeader({ isMobile: true, onToggleSidebar });
      fireEvent.click(screen.getByRole('button', { name: 'ui.detail.back' }));
      fireEvent.click(screen.getByRole('button', { name: 'disc.openSidebar' }));
      expect(onToggleSidebar).toHaveBeenCalledTimes(2);
    });

    it('draws neither on a wide screen', () => {
      renderHeader();
      expect(screen.queryByRole('button', { name: 'ui.detail.back' })).toBeNull();
      expect(screen.queryByRole('button', { name: 'disc.openSidebar' })).toBeNull();
    });
  });

  /// KT-1898 — at 400 px the header stays compact (it grew to 540 px when the
  /// agent line wrapped): the full title, one scrolling agent line, icon-only
  /// actions. jsdom does not lay out, so the narrow rules are read from the stylesheet.
  describe('at 400 px (KT-1898)', () => {
    const css = readFileSync('src/pages/DiscussionsPage.css', 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
    const narrow = (() => {
      const blocks: string[] = [];
      for (let at = css.indexOf('@media (max-width: 639px)'); at >= 0; at = css.indexOf('@media (max-width: 639px)', at + 1)) {
        let depth = 0;
        for (let i = css.indexOf('{', at); i < css.length; i += 1) {
          if (css[i] === '{') depth += 1;
          if (css[i] === '}' && --depth === 0) { blocks.push(css.slice(at, i)); break; }
        }
      }
      return blocks.join('\n');
    })();
    const rule = (selector: string) => {
      const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      return narrow.match(new RegExp(`${escaped}\\s*[,{][^}]*\\}`))?.[0] ?? '';
    };

    it('keeps the agent line one line that scrolls sideways, as on a wide screen', () => {
      expect(rule('.kr-header-line.disc-room-header-line .kr-header-line-scroller')).toBe('');
      expect(rule('.kr-header-line.disc-room-header-line .kr-header-line-track')).toBe('');
      expect(narrow).not.toMatch(/flex-wrap:\s*wrap/);
    });

    it('draws the agent on one row: its role is read, not shown, and its model keeps the wide floor', () => {
      const role = rule('.kr-header-line.disc-room-header-line .kr-agent-switch-identity.ui-agent-identity .ui-agent-identity-role');
      expect(role).toMatch(/position:\s*absolute/);
      expect(role).toMatch(/clip-path:\s*inset\(50%\)/);
      expect(rule('.kr-header-line.disc-room-header-line .kr-agent-switch-identity.ui-agent-identity .ui-agent-identity-model')).toBe('');
    });

    it('hides the empty-participants hint and the icon tile, and folds the actions to their icon', () => {
      expect(rule('.disc-room-header .disc-participants-empty')).toMatch(/display:\s*none/);
      expect(rule('.disc-room-header .ui-detail-header-icon')).toMatch(/display:\s*none/);
      const label = rule('.disc-room-header .ui-header-actions .ui-button-label');
      expect(label).toMatch(/position:\s*absolute/);
      expect(label).toMatch(/clip-path:\s*inset\(50%\)/);
    });

    it('renders the full title, the agent, its role and its model, and names every action', async () => {
      const long = 'Migration of the blog to Astro with every article and its images';
      renderHeader({ isMobile: true, discussion: { ...makeDiscussion(), title: long, model: 'claude-sonnet-4-5-20250929' } });
      expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent(long);
      const trigger = screen.getByRole('button', { name: /^disc\.switchAgentAndTier( — |$)/ });
      await waitFor(() => expect(trigger).toBeEnabled());
      expect(trigger).toHaveTextContent('@claude');
      expect(within(trigger).getByText('disc.targetDiscussionAgent', { selector: '.ui-agent-identity-role span' })).toBeVisible();
      expect(trigger.querySelector('[data-testid="agent-identity-model"]')).toHaveTextContent('claude-sonnet-4-5-20250929');
      expect(trigger.closest('.ui-visually-hidden')).toBeNull();
      // Folded to their icon, the actions keep their name and their tooltip.
      for (const name of ['disc.invitePeer', 'ui.detail.details']) {
        expect(screen.getByRole('button', { name })).toHaveAttribute('title');
      }
      expect(screen.getByRole('button', { name: 'ui.detail.more' })).toBeInTheDocument();
    });
  });
});
