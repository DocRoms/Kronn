import { afterEach, beforeEach, describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, act, waitFor } from '@testing-library/react';
import { NewDiscussionForm } from '../NewDiscussionForm';
import { InContainerContext } from '../../lib/hostContext';
import type { Project, AgentDetection, AgentReadiness, AgentType, AgentsConfig } from '../../types/generated';
import { loadDraft, NEW_DISCUSSION_DRAFT_ID } from '../../lib/chat-drafts';
import type { ExternalApiConnectionView } from '../../lib/api';
import { expectPopoverAboveOverlay } from '../../test/zIndexLayers';

vi.mock('../../lib/api', () => ({
  skills: { list: vi.fn().mockResolvedValue([]) },
  // KT-923 — the skill picker reads what each project uses when it opens.
  projects: { usedSkills: vi.fn().mockResolvedValue([]) },
  profiles: { list: vi.fn().mockResolvedValue([]) },
  directives: { list: vi.fn().mockResolvedValue([]) },
  // 0.8.6 phase 4 — NewDiscussionForm reads the saved default tier on
  // mount. Tests don't care about the value (the form still passes its
  // 'default' fallback if the API throws), but the import must resolve.
  config: { getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }) },
  // KT-531 — AgentSwitchPicker reads the dynamic model catalog when its
  // popover opens.
  modelCatalogApi: { list: vi.fn().mockResolvedValue({ targets: [] }) },
  // KT-1107 — a multi-agent start checks its agents first.
  agents: { readiness: vi.fn().mockResolvedValue([]) },
  // KT-2103 — a new discussion starts at the default access.
  trust: { instance: vi.fn().mockResolvedValue({ setting: { scope: 'instance' }, effective: { level: 'standard', source: 'instance', explicit: true }, agents: [] }) },
  media: {
    capabilities: vi.fn().mockResolvedValue({ model: 'image-model', capabilities: null }),
    usableModels: vi.fn().mockResolvedValue({ configured: 'image-model', models: ['image-model'] }),
    estimate: vi.fn().mockResolvedValue({ model: 'image-model', estimated_usd: null, samples: 0 }),
    generate: vi.fn(),
  },
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({ t: (key: string) => key }),
}));

const PROJECT_WITH_REPO: Project = {
  id: 'proj-git', name: 'acme-frontend',
  path: '/repos/acme-frontend',
  repo_url: 'git@github.com:acme-org/acme-frontend.git',
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

const PROJECT_WITHOUT_REPO: Project = {
  id: 'proj-local', name: 'local-notes',
  path: '/repos/local-notes',
  repo_url: null,
  token_override: null,
  ai_config: { detected: false, configs: [] },
  audit_status: 'NoTemplate',
  ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
  pinned: false, created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

const AGENT: AgentDetection = {
  name: 'Claude Code',
  agent_type: 'ClaudeCode',
  installed: true,
  enabled: true,
  path: '/usr/bin/claude',
  version: '1.0.0',
  latest_version: null,
  origin: 'host',
  install_command: null,
  host_managed: false,
  host_label: null,
  runtime_available: false, rtk_available: false, rtk_hook_configured: false,
};

const CODEX_AGENT: AgentDetection = {
  ...AGENT,
  name: 'Codex',
  agent_type: 'Codex',
  path: '/usr/bin/codex',
};

const OPENCODE_AGENT: AgentDetection = {
  ...AGENT,
  name: 'OpenCode',
  agent_type: 'OpenCode',
  path: '/usr/bin/opencode',
};

const OPENROUTER_CONNECTION: ExternalApiConnectionView = {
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
};

const MEDIA_CONNECTION: ExternalApiConnectionView = {
  ...OPENROUTER_CONNECTION,
  image_model: 'google/gemini-2.5-flash-image',
  video_model: null,
};

const mount = (projects: Project[]) => {
  const onSubmit = vi.fn();
  return render(
    <NewDiscussionForm
      projects={projects}
      agents={[AGENT]}
      configLanguage="fr"
      agentAccess={null}
      onSubmit={onSubmit}
      onClose={vi.fn()}
      onNavigate={vi.fn()}
      t={(key: string) => key}
    />
  );
};

beforeEach(() => {
  localStorage.clear();
});

describe('NewDiscussionForm — creation flow layout', () => {
  // KT-1381 — the local ComfyUI alone is enough to offer media, and it is
  // never offered as an agent.
  it('offers media mode when the local ComfyUI is the only media source', () => {
    const local = {
      id: 'local:comfyui', display_name: 'ComfyUI (local)', mention_alias: 'comfyui',
      endpoint: 'http://127.0.0.1:8188', credential_slug: '', origin_preset: 'other',
      has_credential: false, economy_model: null, default_model: null, reasoning_model: null,
      image_model: 'RealVisXL_V5.0_fp16.safetensors', video_model: null,
      created_at: '2026-10-19T10:00:00Z', updated_at: '2026-10-19T10:00:00Z',
    } as unknown as NonNullable<Parameters<typeof NewDiscussionForm>[0]['externalConnections']>[number];
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        externalConnections={[]}
        mediaConnections={[local]}
        onSubmit={vi.fn()}
        onCreateMediaDiscussion={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    expect(screen.getByTestId('new-disc-media-mode')).toBeInTheDocument();
    expect(screen.queryByText('ComfyUI (local)')).toBeNull();
  });

  it('only offers media mode for configured image or video slots, and cancel creates no room', async () => {
    const onCreateMediaDiscussion = vi.fn().mockResolvedValue('d-media');
    const onClose = vi.fn();
    const { rerender } = render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        externalConnections={[]}
        onSubmit={vi.fn()}
        onCreateMediaDiscussion={onCreateMediaDiscussion}
        onClose={onClose}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    expect(screen.queryByTestId('new-disc-media-mode')).toBeNull();

    rerender(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        externalConnections={[MEDIA_CONNECTION]}
        onSubmit={vi.fn()}
        onCreateMediaDiscussion={onCreateMediaDiscussion}
        onClose={onClose}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    fireEvent.click(screen.getByTestId('new-disc-media-mode'));
    expect(await screen.findByTestId('media-generate-form')).toBeInTheDocument();
    expect(document.querySelector('.disc-create-btn')).toBeNull();
    expect(onCreateMediaDiscussion).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: 'common.close' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onCreateMediaDiscussion).not.toHaveBeenCalled();
  });

  it('uses a no-agent placeholder for a media-only connection and hides chat launch controls', async () => {
    const onCreateMediaDiscussion = vi.fn().mockResolvedValue('d-media');
    const apiMod = await import('../../lib/api');
    (apiMod.media.generate as ReturnType<typeof vi.fn>).mockResolvedValue({
      job_id: 'job-media',
      message_id: 'message-media',
      model: MEDIA_CONNECTION.image_model,
    });

    render(
      <NewDiscussionForm
        projects={[]}
        agents={[]}
        configLanguage="fr"
        agentAccess={null}
        externalConnections={[{
          ...MEDIA_CONNECTION,
          economy_model: null,
          default_model: null,
          reasoning_model: null,
        }]}
        onSubmit={vi.fn()}
        onCreateMediaDiscussion={onCreateMediaDiscussion}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    fireEvent.click(screen.getByTestId('new-disc-media-mode'));
    expect(screen.queryByRole('checkbox', { name: 'disc.launchAgentNow' })).toBeNull();
    fireEvent.change(document.querySelector('.media-generate-form textarea') as HTMLTextAreaElement, {
      target: { value: 'an ink wash landscape' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'disc.media.generate' }));

    await waitFor(() => expect(onCreateMediaDiscussion).toHaveBeenCalledWith({
      title: 'disc.media.newDiscussionTitle',
      agent: 'ClaudeCode',
      projectId: null,
      tier: 'default',
      connectionId: null,
    }));
  });

  it('offers @openrouter with its configured models and submits the durable connection target', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        externalConnections={[OPENROUTER_CONNECTION]}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string, ...args) => `${key}${args.length ? ` ${args.join(' ')}` : ''}`}
      />,
    );

    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' });
    fireEvent.change(prompt, { target: { value: '@open', selectionStart: 5 } });

    expect(await screen.findByText('@openrouter')).toBeInTheDocument();
    expect(screen.getByText('OpenRouter')).toBeInTheDocument();
    expect(screen.getAllByTitle(/z-ai\/glm-5\.3/)).not.toHaveLength(0);

    const reasoningChoice = screen.getByRole('button', {
      name: /@openrouter · disc\.routingInvokeTier disc\.tier\.reasoning z-ai\/glm-5\.3/,
    });
    fireEvent.mouseDown(reasoningChoice);
    expect(prompt).toHaveValue('@openrouter ');

    await act(async () => {
      fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    });
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({
      agent: 'Custom',
      tier: 'reasoning',
      targetAgents: ['Custom'],
      initialTargets: [{
        kind: 'discussion_agent',
        agent_type: 'Custom',
        connection_id: 'conn-openrouter',
        tier: 'reasoning',
      }],
    }));
  });

  it('restores an unsent starting brief after the form remounts', () => {
    const first = mount([PROJECT_WITH_REPO]);
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Ne perds pas ce brief.' },
    });
    first.unmount();

    mount([PROJECT_WITH_REPO]);
    expect(screen.getByRole('textbox', { name: 'disc.prompt' })).toHaveValue(
      'Ne perds pas ce brief.',
    );
  });

  it('clears the stored starting brief after a successful creation', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Créer cette discussion.' },
    });
    await act(async () => {
      fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    });
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(loadDraft(NEW_DISCUSSION_DRAFT_ID)).toBeNull();
  });

  it('filters projects by name and path, then supports keyboard and mouse selection', () => {
    const manyProjects = Array.from({ length: 250 }, (_, index) => ({
      ...PROJECT_WITH_REPO,
      id: `project-${index}`,
      name: `Project ${index}`,
      path: `/repos/project-${index}`,
    }));
    mount(manyProjects);

    const picker = screen.getByRole('combobox', { name: 'disc.project' });
    fireEvent.focus(picker);
    fireEvent.change(picker, {
      target: { value: 'PROJECT 249' },
    });

    expect(screen.getByRole('option', { name: 'Project 249' })).toBeInTheDocument();
    expect(screen.queryByRole('option', { name: 'Project 17' })).toBeNull();
    fireEvent.keyDown(picker, { key: 'Enter' });
    expect(picker).toHaveValue('Project 249');

    fireEvent.focus(picker);
    fireEvent.change(picker, { target: { value: '/REPOS/PROJECT-248' } });
    expect(screen.getByRole('option', { name: 'Project 248' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('option', { name: 'Project 248' }));
    expect(picker).toHaveValue('Project 248');

    fireEvent.focus(picker);
    fireEvent.change(picker, { target: { value: 'not-a-project' } });
    expect(screen.getByRole('status')).toHaveTextContent('disc.noMatchingProjects');
  });

  it('persists an explicitly selected default project across form mounts', async () => {
    const first = mount([PROJECT_WITH_REPO, PROJECT_WITHOUT_REPO]);
    fireEvent.focus(screen.getByRole('combobox', { name: 'disc.project' }));
    fireEvent.click(screen.getByRole('option', { name: PROJECT_WITHOUT_REPO.name }));
    fireEvent.click(screen.getByRole('checkbox', { name: 'disc.defaultProject' }));
    first.unmount();

    mount([PROJECT_WITH_REPO, PROJECT_WITHOUT_REPO]);
    await waitFor(() => {
      expect(screen.getByRole('combobox', { name: 'disc.project' })).toHaveValue(
        PROJECT_WITHOUT_REPO.name,
      );
      expect(screen.getByRole('checkbox', { name: 'disc.defaultProject' })).toBeChecked();
    });
  });

  it('separates the starting brief from launch configuration', () => {
    mount([PROJECT_WITH_REPO]);

    const brief = document.querySelector('.disc-new-brief');
    const configuration = document.querySelector('.disc-new-configuration');
    const footer = document.querySelector('.disc-new-footer');

    expect(brief).not.toBeNull();
    expect(configuration).not.toBeNull();
    expect(footer).not.toBeNull();
    expect(brief?.querySelector('textarea')).not.toBeNull();
    expect(configuration?.querySelector('[data-testid="new-disc-agent-picker"]')).not.toBeNull();
    if (!brief || !configuration) throw new Error('expected both creation-flow panels');
    expect(brief.compareDocumentPosition(configuration) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it('previews the Markdown currently entered in the starting brief', () => {
    mount([PROJECT_WITH_REPO]);

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '# Objectif\n\n> Vérifier le parcours.' },
    });
    fireEvent.click(screen.getByRole('tab', { name: 'markdown.preview' }));

    expect(screen.getByRole('heading', { name: 'Objectif' })).toBeInTheDocument();
    expect(screen.getByText('Vérifier le parcours.').closest('blockquote')).not.toBeNull();
  });

  it('chooses the starting agent and reasoning mode in one picker', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const picker = await screen.findByTestId('new-disc-agent-picker');
    fireEvent.click(screen.getByRole('button', { name: /^disc\.agentAndMode( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', {
      name: 'Codex · disc.tier.reasoning',
    }));
    expect(picker).toHaveTextContent('Codex');
    expect(picker.querySelector('[data-tier="reasoning"]')).not.toBeNull();

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Analyse ce changement.' },
    });
    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);

    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({ agent: 'Codex', tier: 'reasoning' }),
    ));
  });

  // KT-1994 — a model outside the modes is sent as the discussion's exact model; a mode clears it.
  it('starts on a custom model typed in the picker, labelled « Personnalisé », and a mode clears it', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const picker = await screen.findByTestId('new-disc-agent-picker');
    // The typed id is offered for the current agent: Codex first.
    fireEvent.click(screen.getByRole('button', { name: /^disc\.agentAndMode( — |$)/ }));
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · disc.tier.economy' }));
    });
    fireEvent.click(screen.getByRole('button', { name: /^disc\.agentAndMode( — |$)/ }));
    fireEvent.change(screen.getByRole('searchbox', { name: 'agentPicker.search' }), { target: { value: 'gpt-5.5-codex-max' } });
    const free = document.querySelectorAll<HTMLElement>('[data-kind="free"]');
    expect(free).toHaveLength(1);
    await act(async () => { fireEvent.click(free[0]); });
    expect(picker.querySelector('.kr-agent-switch-custom')).toHaveTextContent('agentPicker.custom');
    expect(picker).toHaveTextContent('gpt-5.5-codex-max');

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), { target: { value: 'Analyse ce changement.' } });
    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(
      expect.objectContaining({ agent: 'Codex', model: 'gpt-5.5-codex-max' }),
    ));

    fireEvent.click(screen.getByRole('button', { name: /^disc\.agentAndMode( — |$)/ }));
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · disc.tier.economy' }));
    });
    expect(picker.querySelector('.kr-agent-switch-custom')).toBeNull();
    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(2));
    expect(onSubmit.mock.calls[1][0]).toEqual(expect.objectContaining({ agent: 'Codex', tier: 'economy' }));
    expect(onSubmit.mock.calls[1][0]).not.toHaveProperty('model');
  });

  it('selects usable OpenCode and preserves its native identity in the discussion payload', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, OPENCODE_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: /^disc\.agentAndMode( — |$)/ }));
    fireEvent.click(await screen.findByRole('menuitem', {
      name: 'OpenCode · disc.tier.reasoning',
    }));
    expect(screen.getByTestId('new-disc-agent-picker')).toHaveTextContent('OpenCode');

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Review this change.' },
    });
    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);

    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({
      agent: 'OpenCode',
      tier: 'reasoning',
      targetAgents: [],
    })));
  });

  it('keeps the prepare-without-agent path explicit and hides the agent picker', async () => {
    mount([]);

    const launchCheckbox = screen.getByRole('checkbox', { name: 'disc.launchAgentNow' });
    expect(launchCheckbox).toBeChecked();

    await act(async () => {
      fireEvent.click(launchCheckbox);
    });

    expect(launchCheckbox).not.toBeChecked();
    expect(screen.queryByTestId('new-disc-agent-picker')).toBeNull();
    expect(screen.getByText('disc.discFirstHint')).toBeTruthy();
  });

  it('auto-selects prompt-driven launch and submits every mentioned installed agent', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' });
    await act(async () => {
      fireEvent.change(prompt, {
        target: { value: '@codex et @claude, donnez-moi vos avis.' },
      });
    });

    expect(screen.getByTestId('new-disc-agent-picker')).toHaveTextContent(
      'disc.agentFromPrompt',
    );
    const promptRouting = screen.getByRole('button', { name: /disc\.agentFromPrompt/ });
    expect(promptRouting).toBeDisabled();
    fireEvent.click(promptRouting);
    expect(screen.getByTestId('new-disc-agent-picker')).toHaveTextContent('disc.agentFromPrompt');
    expect(screen.getByTestId('prompt-agent-summary')).toHaveTextContent('@codex');
    expect(screen.getByTestId('prompt-agent-summary')).toHaveTextContent('@claude');
    await waitFor(() => {
      const mode = screen.getByTestId('prompt-multi-agent-mode');
      expect(mode).toHaveAttribute('data-collaboration', 'disabled');
      expect(mode).toHaveTextContent('disc.multiAgentIndependentTitle');
      expect(mode).toHaveTextContent('disc.multiAgentCollaborationDisabled');
    });

    const create = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(create.disabled).toBe(false);
    await act(async () => { fireEvent.click(create); });
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));

    expect(onSubmit.mock.calls[0][0]).toEqual(expect.objectContaining({
      agent: 'Codex',
      targetAgents: ['Codex', 'ClaudeCode'],
      targetTiers: { Codex: 'default', ClaudeCode: 'default' },
      launchAgentNow: true,
    }));
  });

  it('shows when agent-to-agent collaboration remains available after independent replies', async () => {
    const apiMod = await import('../../lib/api');
    (apiMod.config.getServerConfig as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
      default_model_tier: 'default',
      agent_handoffs_enabled: true,
    });
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '@codex @claude répondez à cette question.' },
    });

    await waitFor(() => {
      const mode = screen.getByTestId('prompt-multi-agent-mode');
      expect(mode).toHaveAttribute('data-collaboration', 'enabled');
      expect(mode).toHaveTextContent('disc.multiAgentCollaborationEnabled');
    });
  });

  it('opens settings directly on the agent collaboration control', async () => {
    const onClose = vi.fn();
    const onNavigate = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={onClose}
        onNavigate={onNavigate}
        t={(key: string) => key}
      />,
    );

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '@codex @claude répondez à cette question.' },
    });
    fireEvent.click(await screen.findByText('disc.multiAgentCollaborationSettings'));

    expect(onClose).toHaveBeenCalledOnce();
    expect(onNavigate).toHaveBeenCalledWith('settings', {
      scrollTo: 'settings-agent-handoffs',
    });
  });

  it('selects and submits the reasoning level beside each prompt alias', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' });
    fireEvent.change(prompt, { target: { value: 'Avis de @co' } });
    const codexOption = await screen.findByRole('option', { name: /@codex Codex/ });
    fireEvent.mouseDown(codexOption.querySelector('[data-tier="reasoning"]') as HTMLButtonElement);

    expect(prompt).toHaveValue('Avis de @codex ');
    const summary = screen.getByTestId('prompt-agent-summary');
    expect(summary).toHaveTextContent('@codex');
    expect(summary).toHaveTextContent('disc.tier.reasoning');
    expect(document.querySelector('.disc-new-prompt-tier-choices')).toBeNull();

    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({
      agent: 'Codex',
      tier: 'reasoning',
      targetAgents: ['Codex'],
      targetTiers: { Codex: 'reasoning' },
    })));
  });

  it('blocks prompt-driven launch when a mentioned agent is unavailable', async () => {
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    await act(async () => {
      fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
        target: { value: '@claude et @codex, vérifiez ceci.' },
      });
    });

    expect(screen.getByText('disc.promptAgentsUnavailable')).toBeTruthy();
    expect((document.querySelector('.disc-create-btn') as HTMLButtonElement).disabled).toBe(true);
  });

  it('groups agent, Markdown, and emoji guidance in the shared composer help', () => {
    mount([]);

    fireEvent.click(screen.getByRole('button', { name: 'disc.composerHelpTitle' }));
    const help = screen.getByRole('dialog', { name: 'disc.composerHelpTitle' });
    expect(help).toHaveTextContent('disc.mentionAgentsHelp');
    expect(help).toHaveTextContent('markdown.emojiHint');
    expect(help).toHaveTextContent('markdown.helpTitle');
    expect(screen.queryByRole('button', { name: 'disc.addEmoji' })).toBeNull();
  });

  it('autocompletes an installed @alias from the initial-message composer', async () => {
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' }) as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: 'Avis de @co' } });
    const popover = await screen.findByRole('listbox', { name: 'disc.mentionAgents' });
    expect(popover).toHaveAttribute('data-placement');
    expect(popover.style.maxHeight).not.toBe('');
    const option = await screen.findByRole('option', { name: /@codex Codex/ });
    fireEvent.mouseDown(option);

    expect(prompt.value).toBe('Avis de @codex ');
    expect(screen.getByTestId('prompt-agent-summary')).toHaveTextContent('@codex');
  });

  it('selects an agent tier with Left/Right before validating the @alias', async () => {
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' }) as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: 'Avis de @co' } });
    await screen.findByRole('option', { name: /@codex Codex/ });

    fireEvent.keyDown(prompt, { key: 'ArrowRight' });
    fireEvent.keyUp(prompt, { key: 'ArrowRight' });
    const reasoningChoice = screen
      .getByRole('option', { name: /@codex Codex/ })
      .querySelector('[data-tier="reasoning"]') as HTMLButtonElement;
    expect(reasoningChoice).toHaveAttribute('data-keyboard-selected', 'true');

    fireEvent.keyDown(prompt, { key: 'Enter' });
    expect(prompt.value).toBe('Avis de @codex ');
    expect(screen.getByTestId('prompt-agent-summary')).toHaveTextContent(
      'disc.tier.reasoning',
    );
  });

  it('uses the same :emoji: autocomplete and exposes Markdown support', async () => {
    mount([]);
    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' }) as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: 'Bravo :ta' } });

    const tada = await screen.findByText(':tada:');
    fireEvent.mouseDown(tada.closest('button') as HTMLButtonElement);

    expect(prompt.value).toBe('Bravo 🎉 ');
    expect(screen.getByRole('button', { name: 'disc.composerHelpTitle' })).toBeInTheDocument();
  });

  it('keeps multiline pastes inside a blockquote without double-quoting', async () => {
    mount([]);
    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' }) as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: '> ' } });
    prompt.setSelectionRange(2, 2);

    const dispatched = fireEvent.paste(prompt, {
      clipboardData: { getData: () => 'first\r\n\r\n>\r\n> already quoted' },
    });

    expect(dispatched).toBe(false);
    await waitFor(() => expect(prompt).toHaveValue('> first\n> \n>\n> already quoted'));
  });

  it('leaves single-line pastes to the browser', () => {
    mount([]);
    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' }) as HTMLTextAreaElement;
    fireEvent.change(prompt, { target: { value: '> ' } });
    prompt.setSelectionRange(2, 2);

    expect(fireEvent.paste(prompt, {
      clipboardData: { getData: () => 'one line' },
    })).toBe(true);
  });

  it('turns a pasted image into a pending attachment before creation', () => {
    mount([]);
    const prompt = screen.getByRole('textbox', { name: 'disc.prompt' });
    const image = new File(['image-bytes'], 'clipboard-image.png', { type: 'image/png' });

    const dispatched = fireEvent.paste(prompt, {
      clipboardData: {
        items: [{ kind: 'file', getAsFile: () => image }],
        getData: () => '',
      },
    });

    expect(dispatched).toBe(false);
    expect(screen.getByText('clipboard-image.png')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /1 disc\.attachFile/ })).toBeInTheDocument();
  });
});

describe('NewDiscussionForm — no-RTK cost warning', () => {
  const renderForm = (agents: AgentDetection[]) => render(
    <NewDiscussionForm
      projects={[]}
      agents={agents}
      configLanguage="fr"
      agentAccess={null}
      onSubmit={vi.fn()}
      onClose={vi.fn()}
      onNavigate={vi.fn()}
      t={(key: string) => key}
    />
  );

  it('shows the red no-RTK warning when the selected agent has no active RTK', () => {
    renderForm([{ ...AGENT, rtk_available: false, rtk_hook_configured: false }]);
    const warn = screen.getByTestId('disc-rtk-warn');
    expect(warn).toBeTruthy();
    expect(warn.textContent).toContain('disc.rtkWarn');
  });

  it('hides the warning when RTK is active (binary + hook) for the agent', () => {
    renderForm([{ ...AGENT, rtk_available: true, rtk_hook_configured: true }]);
    expect(screen.queryByTestId('disc-rtk-warn')).toBeNull();
  });

  it('hides the warning for a non-RTK-applicable agent (Kiro)', () => {
    renderForm([{ ...AGENT, name: 'Kiro', agent_type: 'Kiro', rtk_available: false, rtk_hook_configured: false }]);
    expect(screen.queryByTestId('disc-rtk-warn')).toBeNull();
  });
});

describe('NewDiscussionForm — workspace toggle', () => {
  it('shows the workspace toggle (Direct / Isolated) when the selected project has a repo_url', async () => {
    // Regression guard for 2026-04-13: user reported the Isolated option
    // disappeared. Root cause would be either the `selectedProj?.repo_url`
    // check or the condition wrapping the whole block — both are tested here.
    mount([PROJECT_WITH_REPO]);

    // Project dropdown shows our repo-backed project — select it
    const projectSelect = screen.getByRole('combobox', { name: 'disc.project' });
    fireEvent.focus(projectSelect);
    fireEvent.click(screen.getByRole('option', { name: PROJECT_WITH_REPO.name }));

    // The workspace-toggle container renders with both buttons (data-mode)
    await waitFor(() => {
      expect(document.querySelector('.disc-workspace-toggle')).not.toBeNull();
      expect(document.querySelector('.disc-workspace-btn[data-mode="direct"]')).not.toBeNull();
      expect(document.querySelector('.disc-workspace-btn[data-mode="isolated"]')).not.toBeNull();
    });
  });

  it('shows the toggle but disables Isolated for projects without a repo_url', async () => {
    // Non-regression: for non-git projects we still display the toggle
    // so users see the option exists — but Isolated is disabled with a
    // tooltip explaining why. Hiding it silently was the bug that made
    // Marie think the feature vanished.
    mount([PROJECT_WITHOUT_REPO]);
    const projectSelect = screen.getByRole('combobox', { name: 'disc.project' });
    fireEvent.focus(projectSelect);
    fireEvent.click(screen.getByRole('option', { name: PROJECT_WITHOUT_REPO.name }));
    expect(document.querySelector('.disc-workspace-toggle')).not.toBeNull();
    const isolatedBtn = document.querySelector('.disc-workspace-btn[data-mode="isolated"]') as HTMLButtonElement;
    expect(isolatedBtn).not.toBeNull();
    expect(isolatedBtn.disabled).toBe(true);
  });

  it('reveals the base-branch input, alone, when the user picks Isolated', async () => {
    mount([PROJECT_WITH_REPO]);
    const projectSelect = screen.getByRole('combobox', { name: 'disc.project' });
    fireEvent.focus(projectSelect);
    fireEvent.click(screen.getByRole('option', { name: PROJECT_WITH_REPO.name }));
    await waitFor(() => {
      expect(document.querySelector('.disc-workspace-btn[data-mode="isolated"]')).not.toBeNull();
    });
    const isolatedBtn = document.querySelector('.disc-workspace-btn[data-mode="isolated"]') as HTMLButtonElement;
    await act(async () => {
      fireEvent.click(isolatedBtn);
    });
    await waitFor(() => {
      expect(document.querySelector('.disc-workspace-branch-row')).not.toBeNull();
    });
    // KT-2209 — no "branch name" field: it was never sent, Kronn names the branch.
    expect(screen.queryByRole('textbox', { name: 'disc.branchName' })).toBeNull();
    // KT-2209 — the base starts empty: the backend then uses the project's
    // default branch (main, master, develop…) instead of a hard-coded `main`.
    const base = screen.getByRole('textbox', { name: 'disc.baseBranch' }) as HTMLInputElement;
    expect(base.value).toBe('');
    expect(base.placeholder).toBe('disc.baseBranchPlaceholder');
  });
});

describe('NewDiscussionForm — prefill profile auto-select', () => {
  it('does NOT pre-select validation profiles for an unlocked prefill', async () => {
    // Pre-fix: every prefill triggered the architect/tech-lead/qa-engineer
    // auto-select, including the unlocked "New discussion" button and the
    // "Discuss this file" CTA from the AI doc viewer. Users discovered
    // their unrelated chats were silently using validator profiles. The
    // submit payload is the cleanest observable — assert profileIds is
    // empty for unlocked prefill.
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        prefill={{ projectId: PROJECT_WITH_REPO.id, title: 'Discuss file', prompt: 'go' }}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        onPrefillConsumed={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn).not.toBeNull();
    await act(async () => { fireEvent.click(createBtn); });
    await act(async () => { await Promise.resolve(); });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].profileIds).toEqual([]);
  });

  it('pre-selects the validation triplet when prefill is locked', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        prefill={{ projectId: PROJECT_WITH_REPO.id, title: 'Validation', prompt: 'check', locked: true }}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        onPrefillConsumed={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn).not.toBeNull();
    await act(async () => { fireEvent.click(createBtn); });
    await act(async () => { await Promise.resolve(); });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].profileIds).toEqual(
      ['architect', 'tech-lead', 'qa-engineer'],
    );
  });
});

describe('NewDiscussionForm — create shortcut hint (KT-1872)', () => {
  afterEach(() => {
    delete (navigator as unknown as Record<string, unknown>)['platform'];
  });

  const renderWithArgs = () => render(
    <NewDiscussionForm
      projects={[PROJECT_WITHOUT_REPO]}
      agents={[AGENT]}
      configLanguage="fr"
      agentAccess={null}
      onSubmit={vi.fn()}
      onClose={vi.fn()}
      onNavigate={vi.fn()}
      t={(key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key)}
    />,
  );

  it.each([['MacIntel', 'Cmd'], ['Win32', 'Ctrl']])('on %s, names %s through the locale', async (platform, modifier) => {
    Object.defineProperty(navigator, 'platform', { value: platform, configurable: true });
    renderWithArgs();
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    expect(document.querySelector('.disc-create-shortcut')).toHaveTextContent(`${modifier}+keys.enter`);
  });
});

describe('NewDiscussionForm — Ctrl+Enter submit', () => {
  it('Ctrl+Enter on the prompt textarea submits without inserting a newline', async () => {
    // Pre-fix: the card-level keyDown caught Ctrl+Enter and called
    // `handleCreate()` but did NOT call `e.preventDefault()`, so the
    // textarea also processed the keypress and inserted a literal "\n"
    // into the prompt. The submitted message ended with a stray
    // newline (visible as a blank line in agent transcripts).
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITHOUT_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const promptInput = document.querySelector('textarea') as HTMLTextAreaElement;
    expect(promptInput).not.toBeNull();
    await act(async () => {
      fireEvent.change(promptInput, { target: { value: 'Hello world' } });
    });
    const agentBtn = document.querySelector('.disc-agent-btn') as HTMLButtonElement | null;
    if (agentBtn) await act(async () => { fireEvent.click(agentBtn); });

    // Fire Ctrl+Enter on the wrapping card so the form-level handler
    // catches it (matches what happens in the browser when the textarea
    // is focused and the user presses Ctrl+Enter — bubbles up to the
    // card). preventDefault must keep the textarea value clean.
    const card = document.querySelector('.disc-new-card') as HTMLElement;
    expect(card).not.toBeNull();
    await act(async () => {
      fireEvent.keyDown(card, { key: 'Enter', ctrlKey: true });
      await Promise.resolve();
    });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].prompt).toBe('Hello world');
    // The submitted prompt must NOT end with a stray newline.
    expect(onSubmit.mock.calls[0][0].prompt).not.toMatch(/\n$/);
  });

  it('Ctrl+Enter is ignored while an IME composition is active', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITHOUT_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const promptInput = document.querySelector('textarea') as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(promptInput, { target: { value: '日本語' } });
    });
    const agentBtn = document.querySelector('.disc-agent-btn') as HTMLButtonElement | null;
    if (agentBtn) await act(async () => { fireEvent.click(agentBtn); });

    const card = document.querySelector('.disc-new-card') as HTMLElement;
    // Simulate the IME composition state: the keydown event flags
    // `nativeEvent.isComposing` while the IME is composing a candidate.
    // React's SyntheticEvent forwards `isComposing` from the native
    // KeyboardEvent.
    await act(async () => {
      const ev = new KeyboardEvent('keydown', { key: 'Enter', ctrlKey: true, bubbles: true });
      Object.defineProperty(ev, 'isComposing', { get: () => true });
      card.dispatchEvent(ev);
      await Promise.resolve();
    });

    expect(onSubmit).not.toHaveBeenCalled();
  });
});

describe('NewDiscussionForm — re-entry guard', () => {
  it('re-enables the Create button after onSubmit rejects (no permanent wedge)', async () => {
    // Pre-fix the form set `creating=true` and never reset it because
    // onSubmit was typed `=> void` and not awaited. If `discussions.create`
    // failed (auth error, validation, network), the button stayed disabled
    // forever and the user had to close+reopen the form to retry.
    const onSubmit = vi.fn().mockRejectedValue(new Error('boom'));
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITHOUT_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    // Fill the prompt textarea + pick the agent so handleCreate proceeds.
    const promptInput = screen.getByPlaceholderText(/disc\.promptPlaceholder|Promptez/i)
      ?? document.querySelector('textarea')!;
    await act(async () => {
      fireEvent.change(promptInput, { target: { value: 'Hello' } });
    });
    const agentBtn = document.querySelector('.disc-agent-btn') as HTMLButtonElement | null;
    if (agentBtn) await act(async () => { fireEvent.click(agentBtn); });

    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn).not.toBeNull();
    expect(createBtn.disabled).toBe(false);

    await act(async () => { fireEvent.click(createBtn); });
    // Allow the awaited rejection to flush.
    await act(async () => { await Promise.resolve(); });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    // After failure, button must be clickable again.
    expect(createBtn.disabled).toBe(false);
  });

  it('does not call onSubmit twice on two synchronous clicks', async () => {
    const onSubmit = vi.fn().mockImplementation(() => new Promise(() => { /* hold */ }));
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITHOUT_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );

    const promptInput = document.querySelector('textarea')!;
    await act(async () => {
      fireEvent.change(promptInput, { target: { value: 'Hello' } });
    });
    const agentBtn = document.querySelector('.disc-agent-btn') as HTMLButtonElement | null;
    if (agentBtn) await act(async () => { fireEvent.click(agentBtn); });

    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn).not.toBeNull();

    await act(async () => {
      fireEvent.click(createBtn);
      fireEvent.click(createBtn);
    });

    // Ref-based guard inside handleCreate must short-circuit the second click
    // synchronously, even before React re-renders the disabled state.
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
});

describe('NewDiscussionForm — 0.8.6 disc-first refactor', () => {
  // The checkbox "Launch an agent right away" (default ON) gates the
  // agent picker + the auto-runAgent flow. Unchecking lets the user
  // create an empty disc that they invite agents into later. These
  // tests lock the contract :
  //   * checkbox checked → agent picker visible, legacy submit
  //   * checkbox unchecked → picker hidden, submit emits
  //     launchAgentNow=false, prompt becomes optional
  //   * tooltip carries the 23-word hint validated 2026-05-20

  const findLaunchCheckbox = () =>
    document.querySelector(
      'input[aria-label="disc.launchAgentNow"]',
    ) as HTMLInputElement | null;

  it('shows the launch-agent checkbox checked by default + the legacy agent picker', async () => {
    mount([PROJECT_WITH_REPO]);
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const checkbox = findLaunchCheckbox();
    expect(checkbox).not.toBeNull();
    expect(checkbox!.checked).toBe(true);

    // 0.8.6 (#62) — picker migrated to <Dropdown>: query by testId.
    const agentPicker = document.querySelector(
      '[data-testid="new-disc-agent-picker"]',
    );
    expect(agentPicker).not.toBeNull();
  });

  it('hides the agent picker + shows the disc-first hint when the checkbox is unchecked', async () => {
    mount([PROJECT_WITH_REPO]);
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const checkbox = findLaunchCheckbox();
    await act(async () => { fireEvent.click(checkbox!); });

    expect(checkbox!.checked).toBe(false);
    expect(
      document.querySelector('[data-testid="new-disc-agent-picker"]'),
    ).toBeNull();
    // Hint copy fragment from disc.discFirstHint is present.
    expect(document.body.textContent).toContain('disc.discFirstHint');
  });

  it('tooltip ⓘ carries the validated 23-word hint as `title`', async () => {
    mount([PROJECT_WITH_REPO]);
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const infoIcon = document.querySelector(
      '.disc-form-info-icon',
    ) as HTMLElement | null;
    expect(infoIcon).not.toBeNull();
    expect(infoIcon!.title).toBe('disc.launchAgentNowHint');
  });

  it('submit emits launchAgentNow=true with the legacy payload when checkbox stays ON', async () => {
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const textarea = document.querySelector(
      'textarea[aria-label="disc.prompt"]',
    ) as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(textarea, { target: { value: 'investigate the bug' } });
    });
    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    await act(async () => { fireEvent.click(createBtn); });
    await act(async () => { await Promise.resolve(); });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].launchAgentNow).toBe(true);
    expect(onSubmit.mock.calls[0][0].agent).toBe('ClaudeCode');
    expect(onSubmit.mock.calls[0][0].prompt).toBe('investigate the bug');
  });

  it('submit emits launchAgentNow=false when checkbox is unchecked, even with no agent installed', async () => {
    // Disc-first scenario : user opens the form on a fresh machine
    // without any CLI installed, types a brief, submits → disc gets
    // created, no runAgent kick-off. The parent (DiscussionsPage)
    // will short-circuit the streaming flow on launchAgentNow=false.
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const checkbox = findLaunchCheckbox();
    await act(async () => { fireEvent.click(checkbox!); });

    const textarea = document.querySelector(
      'textarea[aria-label="disc.prompt"]',
    ) as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(textarea, { target: { value: 'topic for later' } });
    });
    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn.disabled).toBe(false);
    await act(async () => { fireEvent.click(createBtn); });
    await act(async () => { await Promise.resolve(); });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    const payload = onSubmit.mock.calls[0][0];
    expect(payload.launchAgentNow).toBe(false);
    expect(payload.prompt).toBe('topic for later');
    // The agent field still carries a placeholder (the form doesn't
    // know how to send `null` — it just sends the first installed
    // agent or 'ClaudeCode'). The parent uses launchAgentNow=false
    // to skip runAgent regardless.
    expect(payload.agent).toBe('ClaudeCode');
  });

  it('disc-first mode lets the user submit with ONLY a title (no prompt)', async () => {
    // The MVP intent : create an empty topic, fill in the brief later
    // when an agent is invited. Title alone is enough.
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const checkbox = findLaunchCheckbox();
    await act(async () => { fireEvent.click(checkbox!); });

    const titleInput = document.querySelector(
      'input[aria-label="disc.title"]',
    ) as HTMLInputElement;
    await act(async () => {
      fireEvent.change(titleInput, { target: { value: 'RGPD audit room' } });
    });
    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn.disabled).toBe(false);
    await act(async () => { fireEvent.click(createBtn); });
    await act(async () => { await Promise.resolve(); });

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit.mock.calls[0][0].title).toBe('RGPD audit room');
    expect(onSubmit.mock.calls[0][0].prompt).toBe('');
  });

  it('disc-first mode keeps submit DISABLED when both title AND prompt are blank', async () => {
    mount([PROJECT_WITH_REPO]);
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const checkbox = findLaunchCheckbox();
    await act(async () => { fireEvent.click(checkbox!); });

    const createBtn = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    expect(createBtn.disabled).toBe(true);
  });
});

// 0.8.6 phase 4 — Default model tier consumption (audit gap #1, 2026-05-22).
// Pre-existing tests confirm the form RENDERS the tier picker, but none
// asserted it actually picks up `ServerConfig.default_model_tier` from the
// config endpoint on mount. A refactor of the load effect could silently
// fall back to the hardcoded 'default', and the feature would be invisibly
// broken (no error, just wrong initial state).
describe('NewDiscussionForm — default model tier (0.8.6 phase 4)', () => {
  // Stage a skill so the advanced toggle button renders (it's gated
  // on `availableSkills.length > 0 || profiles > 0 || directives > 0`).
  // Without ONE of these, the tier picker stays off-DOM and we can't
  // assert against it.
  const mountWithSkills = (defaultTier: 'economy' | 'default' | 'reasoning') => {
    return import('../../lib/api').then(apiMod => {
      (apiMod.skills.list as ReturnType<typeof vi.fn>).mockResolvedValueOnce([
        { id: 'sk-test', name: 'Security', description: 's',
          icon: '🔒', category: 'Domain', content: '', is_builtin: true,
          token_estimate: 100, license: null } as never,
      ]);
      (apiMod.config.getServerConfig as ReturnType<typeof vi.fn>).mockResolvedValueOnce({
        default_model_tier: defaultTier,
      });
      const onSubmit = vi.fn();
      render(
        <NewDiscussionForm
          projects={[PROJECT_WITH_REPO]}
          agents={[AGENT]}
          configLanguage="fr"
          agentAccess={null}
          onSubmit={onSubmit}
          onClose={vi.fn()}
          onNavigate={vi.fn()}
          t={(key: string) => key}
        />
      );
    });
  };

  it('initial tier matches ServerConfig.default_model_tier on mount', async () => {
    await mountWithSkills('reasoning');
    // Wait for both effects : skills.list + getServerConfig.
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const advancedToggle = await waitFor(() => {
      const el = document.querySelector('.disc-advanced-toggle') as HTMLElement | null;
      if (!el) throw new Error('advanced toggle not rendered yet');
      return el;
    });
    await act(async () => { fireEvent.click(advancedToggle); });

    await waitFor(() => {
      const currentTier = document.querySelector('.ui-agent-identity-tier') as HTMLElement;
      expect(currentTier).toBeTruthy();
      expect(currentTier.getAttribute('data-tier')).toBe('reasoning');
    });
  });

  it('falls back to "default" tier when ServerConfig fetch fails (network error)', async () => {
    // Defensive : the user offline / backend booting / network blip MUST
    // NOT crash the form — we silently keep the 'default' fallback so
    // the user can still create a disc.
    const apiMod = await import('../../lib/api');
    (apiMod.skills.list as ReturnType<typeof vi.fn>).mockResolvedValueOnce([
      { id: 'sk-test', name: 'Security', description: 's',
        icon: '🔒', category: 'Domain', content: '', is_builtin: true,
        token_estimate: 100, license: null } as never,
    ]);
    (apiMod.config.getServerConfig as ReturnType<typeof vi.fn>).mockRejectedValueOnce(
      new Error('network down'),
    );
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const advancedToggle = await waitFor(() => {
      const el = document.querySelector('.disc-advanced-toggle') as HTMLElement | null;
      if (!el) throw new Error('advanced toggle not rendered yet');
      return el;
    });
    await act(async () => { fireEvent.click(advancedToggle); });

    await waitFor(() => {
      const currentTier = document.querySelector('.ui-agent-identity-tier') as HTMLElement;
      expect(currentTier.getAttribute('data-tier')).toBe('default');
    });
  });
});

// KT-923 — the skill picker of the form: the project's own skills first (the
// native skills of its repository included), following the project chosen.
describe('NewDiscussionForm — skill picker', () => {
  const CATALOG = [
    { id: 'rust', name: 'Rust', description: 'Idiomatic Rust', icon: '🦀', category: 'Language', content: '', is_builtin: true, token_estimate: 0 },
    { id: 'security', name: 'Security', description: 'Threat modelling', icon: '🔒', category: 'Domain', content: '', is_builtin: true, token_estimate: 0 },
  ];
  const usedBy = (project_id: string, slug: string, name: string) => ({
    project_id, slug, name, root: '.agents/skills',
    relative_path: `.agents/skills/${slug}/SKILL.md`, referenced: true, published: false,
  });

  afterEach(async () => {
    const apiMod = await import('../../lib/api');
    (apiMod.skills.list as ReturnType<typeof vi.fn>).mockResolvedValue([]);
    (apiMod.projects.usedSkills as ReturnType<typeof vi.fn>).mockResolvedValue([]);
  });

  const translate = (key: string, ...args: (string | number)[]) => (args.length ? `${key}:${args.join(',')}` : key);

  const openSkillPicker = async (onSubmit = vi.fn()) => {
    const apiMod = await import('../../lib/api');
    (apiMod.skills.list as ReturnType<typeof vi.fn>).mockResolvedValue(CATALOG);
    (apiMod.projects.usedSkills as ReturnType<typeof vi.fn>).mockResolvedValue([
      usedBy('proj-git', 'block-migration', 'Block migration'),
      usedBy('proj-local', 'hero-banner', 'Hero banner'),
    ]);
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO, PROJECT_WITHOUT_REPO]}
        agents={[AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={translate}
      />,
    );
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    fireEvent.click(await waitFor(() => {
      const toggle = document.querySelector('.disc-advanced-toggle') as HTMLElement | null;
      if (!toggle) throw new Error('advanced toggle not rendered yet');
      return toggle;
    }));
    // KT-1924 — the shared picker opens with the panel, every kind in one place.
    expect(screen.getByTestId('context-picker')).toBeInTheDocument();
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
  };

  const chooseProject = (name: string) => {
    fireEvent.focus(screen.getByRole('combobox', { name: 'disc.project' }));
    fireEvent.click(screen.getByRole('option', { name }));
  };
  const usedSection = () => document.querySelector('[data-section="skills"]');

  it('shows the catalog by category before a project is chosen, then the project\'s skills first', async () => {
    await openSkillPicker();
    expect(screen.queryByText('disc.skillsUsedByProject')).toBeNull();
    expect([...document.querySelectorAll('.skill-picker-group')].map(group => group.getAttribute('data-category')))
      .toEqual(['Language', 'Domain']);

    chooseProject(PROJECT_WITH_REPO.name);
    expect(usedSection()).toHaveTextContent('disc.skillsUsedByProject');
    expect(usedSection()).toHaveTextContent('Block migration');
    expect(usedSection()).toHaveTextContent('automation.skill.originRepository:.agents/skills');
    // The rest of the catalog waits behind the fold.
    expect(screen.getByRole('button', { name: 'automation.skill.availableToggle:2' })).toHaveAttribute('aria-expanded', 'false');
  });

  it('follows the project as it changes', async () => {
    await openSkillPicker();
    chooseProject(PROJECT_WITH_REPO.name);
    expect(usedSection()).toHaveTextContent('Block migration');

    chooseProject(PROJECT_WITHOUT_REPO.name);
    expect(usedSection()).toHaveTextContent('Hero banner');
    expect(usedSection()).not.toHaveTextContent('Block migration');
  });

  it('submits the repository skill under its stable id, and drops it when the project changes', async () => {
    const onSubmit = vi.fn();
    await openSkillPicker(onSubmit);
    chooseProject(PROJECT_WITH_REPO.name);
    fireEvent.click(screen.getByRole('button', { name: /Block migration/ }));
    fireEvent.click(screen.getByRole('button', { name: 'automation.skill.availableToggle:2' }));
    fireEvent.click(screen.getByRole('button', { name: /Rust/ }));

    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), { target: { value: 'Migrate the hero.' } });
    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({
      projectId: 'proj-git',
      skillIds: ['repository:proj-git:block-migration', 'rust'],
    })));

    // Another project's repository skill does not follow; a catalog one stays.
    chooseProject(PROJECT_WITHOUT_REPO.name);
    expect(document.querySelector('[data-missing="true"]')).toBeNull();
    fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    await waitFor(() => expect(onSubmit).toHaveBeenLastCalledWith(expect.objectContaining({
      projectId: 'proj-local',
      skillIds: ['rust'],
    })));
  });
});

describe('NewDiscussionForm — native agents need to be enabled', () => {
  const renderWith = (fullAccess: boolean, onNavigate = vi.fn(), nativeEnabled = false) => render(
    <NewDiscussionForm
      projects={[]}
      agents={[OPENCODE_AGENT]}
      configLanguage="fr"
      agentAccess={{ open_code: { full_access: fullAccess, native_enabled: nativeEnabled } } as unknown as AgentsConfig}
      onSubmit={vi.fn()}
      onClose={vi.fn()}
      onNavigate={onNavigate}
      t={(key: string) => key}
    />,
  );

  it('says OpenCode requires full access, blocks the launch and links to the setting', () => {
    const onNavigate = vi.fn();
    renderWith(false, onNavigate);
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Lance OpenCode.' },
    });
    expect(screen.getByTestId('full-access-required')).toHaveTextContent('serverReason.fullAccessRequired');
    expect(document.querySelector('.disc-create-btn')).toBeDisabled();
    fireEvent.click(screen.getByText('config.fullAccessRequiredLink'));
    expect(onNavigate).toHaveBeenCalledWith('settings');
  });

  // KT-2103 — the enable alone lets it run; its level is the room's business.
  it('launches OpenCode once it is enabled, without the old switch', () => {
    renderWith(false, vi.fn(), true);
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Lance OpenCode.' },
    });
    expect(screen.queryByTestId('full-access-required')).toBeNull();
    expect(document.querySelector('.disc-create-btn')).not.toBeDisabled();
  });

  // KT-2451 — enabled, a native agent below Accès complet is refused, never run confined.
  it('says Kronn does not launch an enabled native agent below Full access, not that it runs confined', async () => {
    render(
      <NewDiscussionForm
        projects={[]}
        agents={[{ ...AGENT, name: 'Gemini CLI', agent_type: 'GeminiCli', path: '/usr/bin/gemini' }]}
        configLanguage="fr"
        agentAccess={{ gemini_cli: { full_access: false, native_enabled: true } } as unknown as AgentsConfig}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string, ...args: unknown[]) => (args.length ? `${key}:${args.join('|')}` : key)}
      />,
    );
    const link = await screen.findByText('access.restricted.link');
    expect(link.parentElement?.textContent).toContain('access.restricted.nativeRefused:Gemini CLI');
    expect(link.parentElement?.textContent).not.toContain('access.restricted.agent');
    expect(screen.queryByTestId('full-access-required')).toBeNull();
  });

  it('launches OpenCode once the old switch is on (it counts as an enable)', () => {
    renderWith(true);
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Lance OpenCode.' },
    });
    expect(screen.queryByTestId('full-access-required')).toBeNull();
    expect(document.querySelector('.disc-create-btn')).not.toBeDisabled();
  });
});


describe('NewDiscussionForm — pre-launch agent check (KT-1107)', () => {
  const readinessResult = (
    agent: AgentType,
    status: AgentReadiness['status'],
    reason: AgentReadiness['reason'],
    extra: Partial<AgentReadiness> = {},
  ): AgentReadiness => ({
    agent_type: agent,
    status,
    reason,
    message_key: `readiness.reason.${reason}`,
    servers: [],
    secs: null,
    detail: null,
    cached: false,
    checked_at: '2026-10-09T10:00:00Z',
    ...extra,
  });

  const readinessMock = async () => {
    const apiMod = await import('../../lib/api');
    return apiMod.agents.readiness as ReturnType<typeof vi.fn>;
  };

  const renderTwoAgents = (onSubmit = vi.fn(), onNavigate = vi.fn(), onClose = vi.fn()) => {
    const view = render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={onSubmit}
        onClose={onClose}
        onNavigate={onNavigate}
        t={(key: string) => key}
      />,
    );
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '@codex @claude vérifiez ceci.' },
    });
    return { onSubmit, onNavigate, onClose, view };
  };

  const clickCreate = async () => {
    const create = document.querySelector('.disc-create-btn') as HTMLButtonElement;
    await act(async () => { fireEvent.click(create); });
  };

  // Reset on both sides: calls recorded by another describe that ran first must
  // not count here, and nothing here may leak out.
  beforeEach(async () => {
    (await readinessMock()).mockReset().mockResolvedValue([]);
  });

  afterEach(async () => {
    (await readinessMock()).mockReset().mockResolvedValue([]);
  });

  it('shows inherited access and carries an explicit choice only for this new discussion', async () => {
    const api = await import('../../lib/api');
    vi.mocked(api.trust.instance).mockResolvedValueOnce({
      setting: { scope: 'instance', level: 'full' }, effective: { level: 'full', source: 'instance', explicit: true }, agents: [],
    } as never);
    (await readinessMock()).mockResolvedValue(ALL_READY());
    const { onSubmit } = renderTwoAgents();
    const picker = await screen.findByRole('combobox', { name: 'access.title' });
    expect(picker).toHaveValue('inherit');
    await waitFor(() => expect(picker.querySelector('option[value="inherit"]')).toHaveTextContent('trust.level.full'));
    fireEvent.change(picker, { target: { value: 'standard' } });
    // The form's own level holds them, not the default access: no link to it.
    await waitFor(() => expect(document.querySelector('.disc-restricted-warn')).not.toBeNull());
    expect(screen.queryByText('access.restricted.link')).toBeNull();
    await clickCreate();
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ accessLevel: 'standard' })));
  });

  it('launches nothing while an agent is not ready, and shows each state with its reason', async () => {
    (await readinessMock()).mockResolvedValueOnce([
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'not_logged_in'),
    ]);
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    const panel = await screen.findByTestId('agent-readiness');
    expect(panel).toHaveAttribute('data-state', 'blocked');
    expect(panel).toHaveTextContent('readiness.blocked');
    expect(panel).toHaveTextContent('✅');
    expect(panel).toHaveTextContent('❌');
    expect(panel).toHaveTextContent('readiness.reason.not_logged_in');
    expect((await readinessMock())).toHaveBeenCalledWith({
      project_id: null,
      agents: ['Codex', 'ClaudeCode'],
      force: false,
    });
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('launch anyway starts every agent and hands the check to the room', async () => {
    const results = [
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'not_logged_in'),
    ];
    (await readinessMock()).mockResolvedValueOnce(results);
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    await screen.findByTestId('agent-readiness');
    await act(async () => { fireEvent.click(screen.getByText('readiness.launchAnyway')); });
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit.mock.calls[0][0]).toEqual(expect.objectContaining({
      targetAgents: ['Codex', 'ClaudeCode'],
      readiness: results,
    }));
  });

  it('remove drops the agent from the brief, and the next start launches only the others', async () => {
    (await readinessMock()).mockResolvedValueOnce([
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'session_timeout', { secs: 90, servers: ['Hang'] }),
    ]);
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    const panel = await screen.findByTestId('agent-readiness');
    expect(panel).toHaveTextContent('readiness.servers');
    const remove = screen.getAllByText('readiness.remove');
    expect(remove).toHaveLength(1);
    await act(async () => { fireEvent.click(remove[0]); });
    expect(screen.getByRole('textbox', { name: 'disc.prompt' })).toHaveValue('@codex vérifiez ceci.');
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
    expect(onSubmit).not.toHaveBeenCalled();
    await clickCreate();
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit.mock.calls[0][0]).toEqual(expect.objectContaining({ targetAgents: ['Codex'] }));
    // A single agent is not pinged: its own start reports the same failure.
    expect(await readinessMock()).toHaveBeenCalledTimes(1);
  });

  it('fix opens the setting that clears the reason and launches nothing', async () => {
    (await readinessMock()).mockResolvedValueOnce([
      readinessResult('Codex', 'not_ready', 'not_installed'),
      readinessResult('ClaudeCode', 'not_ready', 'session_failed', { detail: 'MCP Broken exited' }),
    ]);
    const { onSubmit, onNavigate, onClose } = renderTwoAgents();
    await clickCreate();
    await screen.findByTestId('agent-readiness');
    const fixes = screen.getAllByText('readiness.fix');
    expect(fixes).toHaveLength(2);
    fireEvent.click(fixes[0]);
    expect(onClose).toHaveBeenCalled();
    expect(onNavigate).toHaveBeenCalledWith('settings', { scrollTo: 'settings-agent-config' });
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('a session blocked by an MCP server is fixed on the MCP page', async () => {
    (await readinessMock()).mockResolvedValueOnce([
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'session_timeout', { secs: 90 }),
    ]);
    const { onNavigate } = renderTwoAgents();
    await clickCreate();
    await screen.findByTestId('agent-readiness');
    fireEvent.click(screen.getByText('readiness.fix'));
    expect(onNavigate).toHaveBeenCalledWith('mcps', undefined);
  });

  it('starts at once when every agent is ready or merely unverified', async () => {
    const results = [
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'unknown', 'login_unverified'),
    ];
    (await readinessMock()).mockResolvedValueOnce(results);
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit.mock.calls[0][0]).toEqual(expect.objectContaining({ readiness: results }));
  });

  it('a check that fails does not launch, and launch anyway still can', async () => {
    (await readinessMock()).mockRejectedValueOnce(new Error('backend down'));
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    const panel = await screen.findByTestId('agent-readiness');
    expect(panel).toHaveAttribute('data-state', 'error');
    expect(onSubmit).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(screen.getByText('readiness.launchAnyway')); });
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
  });

  it('a double click on launch anyway starts the room once', async () => {
    (await readinessMock()).mockResolvedValueOnce([
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'not_logged_in'),
    ]);
    let resolveSubmit: () => void = () => {};
    const onSubmit = vi.fn(() => new Promise<void>(resolve => { resolveSubmit = resolve; }));
    renderTwoAgents(onSubmit);
    await clickCreate();
    await screen.findByTestId('agent-readiness');
    const anyway = screen.getByText('readiness.launchAnyway');
    await act(async () => {
      fireEvent.click(anyway);
      fireEvent.click(anyway);
    });
    resolveSubmit();
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
  });
  const ALL_READY = () => [
    readinessResult('Codex', 'ready', 'ready'),
    readinessResult('ClaudeCode', 'ready', 'ready'),
  ];

  /** A check that answers only when the test says so. */
  const pendingCheck = async () => {
    let resolveProbe!: (value: AgentReadiness[]) => void;
    (await readinessMock()).mockReturnValueOnce(new Promise(resolve => { resolveProbe = resolve; }));
    return (value: AgentReadiness[]) => act(async () => { resolveProbe(value); });
  };

  // Ported from the Codex review of 6fbe8022a.
  it('closing the form while the check runs launches nothing', async () => {
    const resolve = await pendingCheck();
    const { onSubmit, onClose, view } = renderTwoAgents();
    await clickCreate();
    expect(await readinessMock()).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: 'common.close' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    view.unmount();
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('Escape while the check runs launches nothing', async () => {
    const resolve = await pendingCheck();
    const { onSubmit, onClose } = renderTwoAgents();
    await clickCreate();
    fireEvent.keyDown(document.querySelector('.disc-new-card') as HTMLElement, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('a click on the overlay while the check runs launches nothing', async () => {
    const resolve = await pendingCheck();
    const { onSubmit, onClose } = renderTwoAgents();
    await clickCreate();
    fireEvent.click(document.querySelector('.disc-new-overlay') as HTMLElement);
    expect(onClose).toHaveBeenCalledTimes(1);
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('a form unmounted by its parent while the check runs launches nothing', async () => {
    const resolve = await pendingCheck();
    const { onSubmit, view } = renderTwoAgents();
    await clickCreate();
    view.unmount();
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('changing the project while the check runs invalidates it', async () => {
    const resolve = await pendingCheck();
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    expect((await readinessMock()).mock.calls[0][0].project_id).toBeNull();
    fireEvent.focus(screen.getByTestId('new-disc-project-picker'));
    fireEvent.click(screen.getByRole('option', { name: /acme-frontend/ }));
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
  });

  it('a stale blocked panel disappears when the project changes', async () => {
    (await readinessMock()).mockResolvedValueOnce([
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'not_logged_in'),
    ]);
    renderTwoAgents();
    await clickCreate();
    await screen.findByTestId('agent-readiness');
    fireEvent.focus(screen.getByTestId('new-disc-project-picker'));
    fireEvent.click(screen.getByRole('option', { name: /acme-frontend/ }));
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
    expect(screen.queryByText('readiness.launchAnyway')).toBeNull();
  });

  it('editing the brief while the check runs invalidates it', async () => {
    const resolve = await pendingCheck();
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '@codex @claude vérifiez plutôt cela.' },
    });
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
  });

  it('a ready check submits the form as it is when the answer arrives', async () => {
    const resolve = await pendingCheck();
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    fireEvent.change(document.querySelector('input.disc-input-styled') as HTMLInputElement, {
      target: { value: 'Titre saisi pendant la vérification' },
    });
    await resolve(ALL_READY());
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit.mock.calls[0][0]).toEqual(expect.objectContaining({
      title: 'Titre saisi pendant la vérification',
      targetAgents: ['Codex', 'ClaudeCode'],
    }));
  });

  it('cancel stops a pending check, and its late answer changes nothing (control)', async () => {
    const resolve = await pendingCheck();
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    fireEvent.click(screen.getByText('readiness.cancel'));
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
    await resolve([
      readinessResult('Codex', 'ready', 'ready'),
      readinessResult('ClaudeCode', 'not_ready', 'not_logged_in'),
    ]);
    expect(onSubmit).not.toHaveBeenCalled();
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
  });

  it('a late failure after cancel shows no panel either', async () => {
    let rejectProbe!: (error: Error) => void;
    (await readinessMock()).mockReturnValueOnce(new Promise((_, reject) => { rejectProbe = reject; }));
    const { onSubmit } = renderTwoAgents();
    await clickCreate();
    fireEvent.click(screen.getByText('readiness.cancel'));
    await act(async () => { rejectProbe(new Error('late')); });
    expect(onSubmit).not.toHaveBeenCalled();
    expect(screen.queryByTestId('agent-readiness')).toBeNull();
  });
  // Ported from the Codex review of 9bd11c05e.
  it('switching to media while the check runs invalidates the conversation start', async () => {
    const resolve = await pendingCheck();
    const onSubmit = vi.fn();
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        externalConnections={[MEDIA_CONNECTION]}
        onSubmit={onSubmit}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />,
    );
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '@codex @claude vérifiez ceci.' },
    });
    await clickCreate();
    expect(await readinessMock()).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId('new-disc-media-mode'));
    expect(await screen.findByTestId('media-generate-form')).toBeInTheDocument();
    await resolve(ALL_READY());
    expect(onSubmit).not.toHaveBeenCalled();
  });
});

describe('NewDiscussionForm — Configuration links open in a new tab', () => {
  const renderWith = (agents: AgentDetection[], agentAccess: AgentsConfig | null) => {
    const onClose = vi.fn();
    const onNavigate = vi.fn();
    render(
      <NewDiscussionForm
        projects={[]}
        agents={agents}
        configLanguage="fr"
        agentAccess={agentAccess}
        onSubmit={vi.fn()}
        onClose={onClose}
        onNavigate={onNavigate}
        t={(key: string) => key}
      />,
    );
    return { onClose, onNavigate };
  };

  const expectConfigLink = (text: string, onClose: ReturnType<typeof vi.fn>, onNavigate: ReturnType<typeof vi.fn>) => {
    const link = screen.getByText(text);
    expect(link.tagName).toBe('A');
    expect(link).toHaveAttribute('href', '/config');

    const modified = new MouseEvent('click', { bubbles: true, cancelable: true, ctrlKey: true });
    link.dispatchEvent(modified);
    expect(modified.defaultPrevented).toBe(false);
    expect(onNavigate).not.toHaveBeenCalled();

    fireEvent.click(link);
    expect(onClose).toHaveBeenCalledOnce();
    expect(onNavigate).toHaveBeenCalledWith('settings');
  };

  it('the no-RTK warning links to /config', () => {
    const { onClose, onNavigate } = renderWith([{ ...AGENT, rtk_available: false, rtk_hook_configured: false }], null);
    expectConfigLink('disc.rtkWarnLink', onClose, onNavigate);
  });

  it('the full-access-required warning links to /config', () => {
    const { onClose, onNavigate } = renderWith(
      [OPENCODE_AGENT],
      { open_code: { full_access: false } } as unknown as AgentsConfig,
    );
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: 'Lance OpenCode.' },
    });
    expectConfigLink('config.fullAccessRequiredLink', onClose, onNavigate);
  });

  it('warns that an agent below Accès complet runs confined, and links to the default access (KT-2103)', async () => {
    const { onClose, onNavigate } = renderWith(
      [{ ...AGENT, rtk_available: true, rtk_hook_configured: true }],
      // The stored switch says on; the level in force (Standard) decides.
      { claude_code: { full_access: true } } as unknown as AgentsConfig,
    );
    const link = await screen.findByText('access.restricted.link');
    expect(link.parentElement?.textContent).toContain('access.restricted.agent');
    expect(link.tagName).toBe('A');
    expect(link).toHaveAttribute('href', '/config/security#settings-trust');
    fireEvent.click(link);
    expect(onClose).toHaveBeenCalledOnce();
    expect(onNavigate).toHaveBeenCalledWith('settings', { scrollTo: 'settings-trust' });
  });

  it('says Codex under Docker runs unconfined, never that it runs confined (KT-2451)', async () => {
    render(
      <InContainerContext.Provider value>
        <NewDiscussionForm
          projects={[]}
          agents={[CODEX_AGENT]}
          configLanguage="fr"
          agentAccess={{ codex: { full_access: false } } as unknown as AgentsConfig}
          onSubmit={vi.fn()}
          onClose={vi.fn()}
          onNavigate={vi.fn()}
          t={(key: string) => key}
        />
      </InContainerContext.Provider>,
    );
    await waitFor(() => expect(document.body.textContent).toContain('access.restricted.codexContainer'));
    expect(document.body.textContent).not.toContain('access.restricted.agent');
    // The default access cannot confine Codex there: no link to it.
    expect(screen.queryByText('access.restricted.link')).toBeNull();
  });

  it('says nothing when the agent runs at Accès complet by default (KT-2103)', async () => {
    const api = await import('../../lib/api');
    vi.mocked(api.trust.instance).mockResolvedValueOnce({
      setting: { scope: 'instance', level: 'full' }, effective: { level: 'full', source: 'instance', explicit: true }, agents: [],
    } as never);
    renderWith(
      [{ ...AGENT, rtk_available: true, rtk_hook_configured: true }],
      { claude_code: { full_access: false } } as unknown as AgentsConfig,
    );
    await waitFor(() => expect(api.trust.instance).toHaveBeenCalled());
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByText('access.restricted.link')).toBeNull();
  });

  it('a Ctrl-click on the collaboration settings button opens /config/agents#settings-agent-handoffs in a new tab', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const { onClose, onNavigate } = renderWith([AGENT, CODEX_AGENT], null);
    fireEvent.change(screen.getByRole('textbox', { name: 'disc.prompt' }), {
      target: { value: '@codex @claude répondez à cette question.' },
    });

    fireEvent.click(await screen.findByText('disc.multiAgentCollaborationSettings'), { ctrlKey: true });

    expect(open).toHaveBeenCalledWith(
      `${window.location.origin}/config/agents#settings-agent-handoffs`, '_blank', 'noopener,noreferrer',
    );
    expect(onClose).not.toHaveBeenCalled();
    expect(onNavigate).not.toHaveBeenCalled();
    open.mockRestore();
  });
});

// KT-1701 — the picker popover is portaled to <body>; it must outrank the form's overlay.
describe('NewDiscussionForm — agent picker layer', () => {
  it('opens the agent picker above the new-discussion overlay', async () => {
    render(
      <NewDiscussionForm
        projects={[PROJECT_WITH_REPO]}
        agents={[AGENT, CODEX_AGENT]}
        configLanguage="fr"
        agentAccess={null}
        onSubmit={vi.fn()}
        onClose={vi.fn()}
        onNavigate={vi.fn()}
        t={(key: string) => key}
      />
    );
    const trigger = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-testid="new-disc-agent-picker"] .kr-agent-switch-btn');
      if (!el) throw new Error('agent picker not rendered yet');
      return el;
    });
    await act(async () => { fireEvent.click(trigger); });

    const popover = document.querySelector('.kr-agent-switch-popover')!;
    expect(popover).not.toBeNull();
    expectPopoverAboveOverlay(trigger, popover, 'disc-new-overlay');
  });
});
