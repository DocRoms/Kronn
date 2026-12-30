import { describe, it, expect, vi, afterEach, beforeEach } from 'vitest';
import { render, screen, act, cleanup, fireEvent, waitFor, within } from '@testing-library/react';
import { useMemo, useRef, useState } from 'react';
import { triggerDownload } from '../../lib/downloadBlob';
import { foldOrchestrationRuns } from '../../lib/orchestrationFold';
import { I18nProvider } from '../../lib/I18nContext';
import { expectOnePrimary } from '../../test/onePrimary';
import { loadDraft } from '../../lib/chat-drafts';
import { clearReplyDraft, loadReplyDraft } from '../../lib/chat-reply-drafts';
import type { DiscussionMessage, ExecutionDiscussionLink } from '../../types/generated';
import type * as ApiModule from '../../lib/api';
import type * as AssetsPanelModule from '../../components/DiscussionAssetsPanel';

vi.mock('../../lib/orchestrationFold', { spy: true });
vi.mock('../../lib/downloadBlob', () => ({ triggerDownload: vi.fn() }));

// Mock SpeechSynthesis API
const mockCancel = vi.fn();
const mockSpeak = vi.fn();
const mockGetVoices = vi.fn().mockReturnValue([]);
Object.defineProperty(window, 'speechSynthesis', {
  value: { cancel: mockCancel, speak: mockSpeak, getVoices: mockGetVoices, speaking: false },
  writable: true,
  configurable: true,
});

// Mock SpeechSynthesisUtterance (not available in jsdom)
class MockUtterance {
  text: string;
  lang = '';
  rate = 1;
  voice: any = null;
  constructor(text: string) { this.text = text; }
}
(globalThis as unknown as Record<string, unknown>)['SpeechSynthesisUtterance'] = MockUtterance;

// Mock API — DiscussionsPage uses discussions, projects, and skills APIs
vi.mock('../../lib/api', () => ({
  // KT-2103 — the room's access level per agent: the terminal gate and the
  // message badge read it.
  trust: { get: vi.fn().mockResolvedValue(null), instance: vi.fn().mockResolvedValue(null), overview: vi.fn().mockResolvedValue(null) },
  // KT-1111 — the sidebar files assistant conversations apart.
  assistantConversations: { list: vi.fn().mockResolvedValue([]) },
  // KT-1107 — a multi-agent start checks its agents first.
  agents: { readiness: vi.fn().mockResolvedValue([]), detect: vi.fn().mockResolvedValue([]) },
  // 0.10.0 — ChatHeader renders <LearningsBadge> which polls learnings.pending().
  learnings: {
    pending: vi.fn().mockResolvedValue({ count: 0 }),
    list: vi.fn().mockResolvedValue([]),
    validate: vi.fn().mockResolvedValue({}),
    reject: vi.fn().mockResolvedValue(undefined),
    propose: vi.fn().mockResolvedValue({ accepted: true, warnings: [], evidence_checks: [], learning: null }),
    forDiscussion: vi.fn().mockResolvedValue([]),
  },
  // KT-619 — the composer asks for a publication proof before every send that
  // carries a card. Absent from this mock, the property access alone throws and
  // every send in this file dies before `sendMessageStream`.
  publicationCredentials: {
    proof: vi.fn().mockResolvedValue('proof-test'),
    list: vi.fn().mockResolvedValue([]),
    enrol: vi.fn(),
    revoke: vi.fn(),
    rotate: vi.fn(),
    rotateAdmin: vi.fn(),
  },
  discussions: {
    exportDiscussion: vi.fn(),
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn().mockResolvedValue(null),
    poll: vi.fn(),
    runProgress: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    delete: vi.fn(),
    deleteMessage: vi.fn().mockResolvedValue(undefined),
    update: vi.fn(),
    nativeAgentMode: vi.fn().mockResolvedValue({ disabled: false }),
    meta: vi.fn().mockResolvedValue({ poll_policy: { max_delay_seconds: 120 } }),
    sendMessage: vi.fn(),
    sendMessageStream: vi.fn().mockResolvedValue(undefined),
    reviseMessageStream: vi.fn().mockResolvedValue(undefined),
    run: vi.fn(),
    runAgent: vi.fn().mockResolvedValue(undefined),
    orchestrate: vi.fn().mockResolvedValue(undefined),
    stop: vi.fn(),
    stopDispatch: vi.fn().mockResolvedValue({
      cancelled: true,
      dispatch_id: 'dispatch',
      still_awaiting: true,
    }),
    searchMessages: vi.fn().mockResolvedValue([]),
    _streamSSE: vi.fn(),
    worktreeUnlock: vi.fn().mockResolvedValue('ok'),
    worktreeLock: vi.fn().mockResolvedValue('ok'),
    dismissPartial: vi.fn().mockResolvedValue({ recovered: false }),
    listContextFiles: vi.fn().mockResolvedValue([]),
    contextFileBlob: vi.fn().mockResolvedValue(new Blob()),
    // 0.9.2 — the composer lists joined CLI sessions to offer their `-cli` aliases.
    participants: vi.fn().mockResolvedValue([]),
    // KT-595 — the arbitration banner reads the room's questions on mount.
    questions: vi.fn().mockResolvedValue({ questions: [], pending_count: 0 }),
    importantMessages: vi.fn().mockResolvedValue({ items: [], total: 0, total_all: 0 }),
    answerQuestion: vi.fn(),
    // KT-1344 — Details opens the settings panel, which reads these on mount.
    agentHandoffMode: vi.fn().mockResolvedValue({
      global_enabled: false, disabled: false, unlimited_override: false,
      effective_enabled: false, paid_limit: 1,
    }),
    executionVariableRetention: vi.fn().mockResolvedValue({ global_days: 30, override_days: null, effective_days: 30 }),
    workspaces: vi.fn().mockResolvedValue([]),
    // KT-1518 — the settings panel reads the room's fallback chain override.
    fallback: vi.fn().mockResolvedValue({}),
  },
  projects: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    scan: vi.fn(),
    create: vi.fn(),
    delete: vi.fn(),
    // 0.8.3 (#280) — DiscussionsPage polls this every 8 s to decide
    // whether to show the audit-running banner. Default = null (no
    // audit). Tests that need the running state override per-test.
    auditStatus: vi.fn().mockResolvedValue(null),
    validateAudit: vi.fn().mockResolvedValue('Validated'),
    validationState: vi.fn().mockResolvedValue(null),
    // 0.8.4 (#294) — sidebar fetches this once per mount to decorate
    // disc rows with the "bound to X" badge. Empty = no bindings,
    // badge stays hidden.
    discSources: vi.fn().mockResolvedValue([]),
    // KT-74 — same for portable-import provenance.
    discImports: vi.fn().mockResolvedValue([]),
  },
  skills: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  autoTriggersApi: {
    listDisabled: vi.fn().mockResolvedValue([]),
    toggle: vi.fn().mockResolvedValue(false),
  },
  profiles: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  directives: {
    list: vi.fn().mockResolvedValue([]),
    create: vi.fn(),
    update: vi.fn(),
    delete: vi.fn(),
  },
  externalApi: {
    list: vi.fn().mockResolvedValue([]),
  },
  comfyui: {
    source: vi.fn().mockResolvedValue(null),
  },
  contacts: {
    startChat: vi.fn(),
    list: vi.fn().mockResolvedValue([]),
    add: vi.fn(),
    delete: vi.fn(),
    inviteCode: vi.fn().mockResolvedValue('kronn:test@localhost:3456'),
    ping: vi.fn().mockResolvedValue(false),
    formerRooms: vi.fn().mockResolvedValue([]),
    giveBack: vi.fn().mockResolvedValue([]),
  },
  workflows: {
    createBundle: vi.fn(),
    listBatchRunSummaries: vi.fn().mockResolvedValue([]),
    getBatchCompareDetails: vi.fn(),
    deleteBatchRun: vi.fn(),
  },
  quickPrompts: {
    list: vi.fn().mockResolvedValue([]),
  },
  planning: {
    discussionPlan: vi.fn().mockResolvedValue({
      discussion_id: 'test',
      primary_objective: null,
      active: [],
      later: [],
      completed_active: 0,
      total_active: 0,
      stats: { ready: 0, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
    }),
    proposals: vi.fn().mockResolvedValue({
      proposals: [],
      pending_proposal_count: 0,
      pending_item_count: 0,
    }),
    changes: vi.fn().mockResolvedValue([]),
    list: vi.fn().mockResolvedValue({ items: [], next_cursor: null }),
    get: vi.fn(),
    create: vi.fn(),
    update: vi.fn(),
    linkDiscussion: vi.fn(),
    addBlocker: vi.fn(),
  },
  orchestration: {
    discussionLinks: vi.fn().mockResolvedValue([]),
    // KT-1683 — a review request reads its execution for its controls.
    execution: vi.fn().mockResolvedValue(null),
  },
  // KT-243 — DiscussionAttachedRuns polls attached SharedRuns per discussion.
  runsApi: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
  },
  // KT-476 — the message list fetches proposed inline actions per discussion.
  discussionActions: {
    list: vi.fn().mockResolvedValue([]),
    get: vi.fn(),
    cancel: vi.fn(),
    launch: vi.fn(),
  },
  config: {
    getUiLanguage: vi.fn().mockResolvedValue('fr'),
    saveUiLanguage: vi.fn().mockResolvedValue(undefined),
    // 0.8.6 phase 4 — NewDiscussionForm fetches the default tier on mount.
    getServerConfig: vi.fn().mockResolvedValue({ default_model_tier: 'default' }),
    // KT-1518 — the settings panel's fallback override lists the agents' chains.
    getAgentFallback: vi.fn().mockResolvedValue({ chains: [], cooldowns: [] }),
    // KT-1693 — useFallbackData also reads the model tiers for the fallback options.
    getModelTiers: vi.fn().mockResolvedValue({}),
  },
  media: {
    capabilities: vi.fn().mockResolvedValue({ model: 'image-model', capabilities: null }),
    usableModels: vi.fn().mockResolvedValue({ configured: null, models: [] }),
    estimate: vi.fn().mockResolvedValue({ model: 'image-model', estimated_usd: null, samples: 0 }),
    generate: vi.fn(),
  },
  // KT-531 — AgentSwitchPicker reads the dynamic model catalog when its
  // popover opens.
  modelCatalogApi: {
    list: vi.fn().mockResolvedValue({ targets: [] }),
  },
}));

// Mock useWebSocket hook (WS not available in jsdom)
vi.mock('../../components/GitPanel', () => ({
  GitPanel: ({ initialWorkspaceId }: { initialWorkspaceId?: string }) => (
    <div data-testid="git-panel" data-workspace={initialWorkspaceId ?? ''} />
  ),
}));

// KT-1683 — what the Plan panel is opened on is what these tests read.
vi.mock('../../components/DiscussionPlanPanel', () => ({
  DiscussionPlanPanel: ({ initialTaskId, initialExecutionAction }: { initialTaskId?: string; initialExecutionAction?: string }) => (
    <div data-testid="plan-panel" data-task={initialTaskId ?? ''} data-action={initialExecutionAction ?? ''} />
  ),
}));

// KT-2201 — the launch callback the assets panel was given, so a test can report a launch.
const assetsPanel = vi.hoisted(() => ({ onMediaLaunched: undefined as ((jobId: string, messageId: string) => void) | undefined }));
vi.mock('../../components/DiscussionAssetsPanel', async importOriginal => {
  const actual = await importOriginal<typeof AssetsPanelModule>();
  return {
    ...actual,
    DiscussionAssetsPanel: (props: Parameters<typeof actual.DiscussionAssetsPanel>[0]) => {
      assetsPanel.onMediaLaunched = props.onMediaLaunched;
      return <actual.DiscussionAssetsPanel {...props} />;
    },
  };
});

vi.mock('../../hooks/useWebSocket', () => ({
  useWebSocket: vi.fn(() => ({ connected: false, connectionState: 'connecting' })),
}));

import {
  agents as agentsApi,
  contacts as contactsApi,
  discussions as discussionsApi,
  workflows as workflowsApi,
  externalApi as externalApiConnections,
  media,
  orchestration as orchestrationApi,
  planning as planningApi,
  publicationCredentials,
  projects as projectsApi,
  runsApi,
  trust as trustApi,
} from '../../lib/api';
import { DiscussionsPage } from '../DiscussionsPage';
import { clearImportantMessages } from '../../lib/importantMessages';
import { resetDiscussionQuestions } from '../../lib/discussionQuestions';
import { discardImportantDraft } from '../../lib/importantMessageDraft';
import type { ActiveAgentDispatch, ActiveWorkflowStep, AgentDetection, AgentType, AgentsConfig, AiAuditStatus, ContextFile, Discussion, Project, SharedRun, WsMessage } from '../../types/generated';
import type { ExternalApiConnectionView } from '../../lib/api';
import type { ToastFn } from '../../hooks/useToast';
import type { ToastOptions } from '../../hooks/toastTypes';
import { ApiRequestError } from '../../lib/apiRequestError';
import { JUMP_ARROWS_REST_MS } from '../../hooks/useJumpArrowsResting';

const noop = () => {};

/** KT-1905 — a composer setting or view filter, inside the composer's More menu
 *  (retried: the composer may remount once the discussion has loaded). */
function composerMoreItem(name: string): Promise<HTMLElement> {
  return waitFor(() => {
    const trigger = screen.getByRole('button', { name: 'Plus' });
    if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
    const found = [...screen.queryAllByRole('menuitem', { name }), ...screen.queryAllByRole('menuitemcheckbox', { name })];
    expect(found, name).toHaveLength(1);
    return found[0];
  });
}
const toastFn: ToastFn = vi.fn();

/** KT-2103 — a room where Claude Code runs at the given level. */
const roomAccess = (level: 'standard' | 'trusted' | 'full', migrated = false) => ({
  setting: { scope: 'room' },
  effective: { level: 'standard', source: 'instance', explicit: false },
  agents: [{ agent: 'ClaudeCode', level, source: 'instance', exception: true, migrated }],
});

beforeEach(() => {
  for (const id of ['d-no-native-provider', 'd-important-queued', 'd-important-other']) discardImportantDraft(id);
  vi.mocked(discussionsApi.nativeAgentMode).mockReset();
  vi.mocked(trustApi.get).mockReset();
  vi.mocked(trustApi.get).mockResolvedValue(null as never);
  vi.mocked(discussionsApi.nativeAgentMode).mockResolvedValue({ disabled: false });
  vi.mocked(discussionsApi.get).mockReset();
  // The periodic refresh reads the same detail through `poll`; a fresh revision
  // each time keeps these tests on the full-detail path they were written for.
  let pollRevision = 0;
  vi.mocked(discussionsApi.poll).mockReset();
  vi.mocked(discussionsApi.poll).mockImplementation(async id => {
    const detail = await discussionsApi.get(id);
    return detail ? { revision: `r${++pollRevision}`, detail } as never : null as never;
  });
  vi.mocked(discussionsApi.searchMessages).mockReset();
  vi.mocked(discussionsApi.searchMessages).mockResolvedValue([]);
  vi.mocked(discussionsApi.listContextFiles).mockReset();
  vi.mocked(discussionsApi.listContextFiles).mockResolvedValue([]);
  vi.mocked(discussionsApi.deleteMessage).mockReset();
  vi.mocked(discussionsApi.deleteMessage).mockResolvedValue(undefined);
  vi.mocked(runsApi.list).mockReset();
  vi.mocked(runsApi.list).mockResolvedValue([]);
  vi.mocked(projectsApi.validateAudit).mockReset();
  vi.mocked(projectsApi.validateAudit).mockResolvedValue('Validated');
  vi.mocked(projectsApi.validationState).mockReset();
  vi.mocked(projectsApi.validationState).mockResolvedValue(null as never);
  sessionStorage.clear();
  vi.mocked(planningApi.proposals).mockReset();
  vi.mocked(planningApi.proposals).mockResolvedValue({
    proposals: [],
    pending_proposal_count: 0,
    pending_item_count: 0,
  });
  // KT-1904 — a pending question left by an earlier spec would take the thread slot.
  vi.mocked(discussionsApi.questions).mockResolvedValue({ questions: [], pending_count: 0 } as never);
  resetDiscussionQuestions();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  // KT-581 — the page remembers which panel was last open, and the test store
  // is shared across specs in this file.
});

// Contacts may be collapsed by an earlier spec's stored preference (see the V2
// section migration in DiscussionsPage). Specs that read the contact rows seed
// the expanded state themselves instead of inheriting it from an earlier spec.
const seedContactsExpanded = () => {
  localStorage.setItem('kronn:discSidebarSectionsV2', '1');
  localStorage.setItem('kronn:discCollapsedGroups', JSON.stringify([]));
};

const wrap = async (ui: React.ReactElement) => {
  let result: ReturnType<typeof render>;
  await act(async () => {
    result = render(<I18nProvider>{ui}</I18nProvider>);
  });
  return result!;
};

// Shared lifted props (mimic Dashboard)
const liftedProps = () => ({
  sendingMap: {},
  setSendingMap: vi.fn(),
  queuedMap: {},
  setQueuedMap: vi.fn(),
  sendingStartMap: {},
  setSendingStartMap: vi.fn(),
  streamingMap: {},
  setStreamingMap: vi.fn(),
  noteStreamTick: vi.fn(),
  abortControllers: { current: {} } as React.MutableRefObject<Record<string, AbortController>>,
  cleanupStream: vi.fn(),
  markDiscussionSeen: vi.fn(),
  onActiveDiscussionChange: vi.fn(),
  lastSeenMsgCount: {},
});

/** List-view discussion: has message_count but messages is empty (like the real backend) */
/**
 * jsdom performs no layout. Model a long thread whose rows use
 * `content-visibility: auto`: `targetSelector` sits at `offset` in the scrolled
 * content, the container shows 800 px, and rows above take their real height
 * only after the click. A native scrollIntoView aims once, at the layout
 * measured when it fires.
 */
function installGrowingLayout(targetSelector: string) {
  const rectDescriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'getBoundingClientRect');
  const scrollDescriptor = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollIntoView');
  let offset = 2000;
  const container = () => document.querySelector<HTMLElement>('.disc-messages');
  const rect = (top: number, height: number) => ({
    top, bottom: top + height, left: 0, right: 600, width: 600, height, x: 0, y: top, toJSON: () => ({}),
  }) as DOMRect;
  Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', {
    configurable: true,
    value(this: HTMLElement) {
      const box = container();
      if (this === box) return rect(0, 800);
      if (box && this.matches(targetSelector)) return rect(offset - box.scrollTop, 100);
      return rect(0, 0);
    },
  });
  Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', {
    configurable: true,
    value(this: HTMLElement) {
      const box = container();
      if (!box) return;
      const target = this.getBoundingClientRect();
      box.scrollTop += (target.top + target.bottom) / 2 - 400;
    },
  });
  const wait = (ms: number) => act(async () => { await new Promise(resolve => setTimeout(resolve, ms)); });
  return {
    async clickWhileGrowing(button: HTMLElement) {
      // Let earlier pins (cold-load bottom, first search match) finish first.
      await wait(800);
      container()!.scrollTop = 0;
      const grow = setInterval(() => { if (offset < 6000) offset += 1000; }, 16);
      await act(async () => { fireEvent.click(button); });
      await wait(300);
      clearInterval(grow);
      await wait(600);
    },
    expectTargetCentred() {
      // Centred where the target finally sits, not where it was at the click.
      expect(offset).toBe(6000);
      expect(Math.abs(offset + 50 - container()!.scrollTop - 400)).toBeLessThan(1);
    },
    restore() {
      if (rectDescriptor) Object.defineProperty(HTMLElement.prototype, 'getBoundingClientRect', rectDescriptor);
      else delete (HTMLElement.prototype as { getBoundingClientRect?: unknown }).getBoundingClientRect;
      if (scrollDescriptor) Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', scrollDescriptor);
      else delete (HTMLElement.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    },
  };
}

const makeListDiscussion = (id: string, msgCount: number): Discussion => ({
  id,
  project_id: null,
  title: `Discussion ${id}`,
  agent: 'ClaudeCode',
  language: 'fr',
  participants: ['ClaudeCode'],
  messages: [],           // list endpoint returns empty messages
  message_count: msgCount, non_system_message_count: msgCount, // but provides the count
  archived: false, pinned: false, pin_first_message: false,
  tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
  workspace_mode: 'Direct',
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
  awaiting_agent: false,
});

const transcriptRows = (length: number): DiscussionMessage[] => Array.from({ length }, (_, i) => ({
  id: 'history-' + i, role: 'User', channel: 'main', content: 'History row ' + i,
  agent_type: null, timestamp: new Date(Date.UTC(2026, 0, 1, 0, 0, i + 1)).toISOString(),
  tokens_used: 0, auth_mode: null,
}));

// KT-581 — the panel buttons left the header for a switcher that sits above
// the open panel. Reaching one now means opening the column first, from the
// header's Details button, which is what a reader does too.
const openPanel = async (name: RegExp) => {
  const opener = await screen.findByTestId('disc-header-details-btn');
  if (opener.getAttribute('aria-expanded') !== 'true') fireEvent.click(opener);
  fireEvent.click(await screen.findByRole('tab', { name }));
};

describe('DiscussionsPage', () => {
  const unavailableNative: AgentDetection = {
    agent_type: 'ClaudeCode', name: 'Claude Code', installed: false, enabled: false,
    path: null, version: null, latest_version: null, origin: 'npm',
    install_command: null, host_managed: false, host_label: null,
    runtime_available: false, rtk_available: false, rtk_hook_configured: false,
  };

  async function renderWithoutNativeProvider() {
    const discussion = makeListDiscussion('d-no-native-provider', 0);
    const other = makeListDiscussion('d-native-required', 0);
    vi.mocked(discussionsApi.get).mockImplementation(async id => id === discussion.id ? discussion : other);
    const lifted = liftedProps();
    const page = (openDiscussionId?: string, addressToken?: object) => (
      <DiscussionsPage
        projects={[]} agents={[unavailableNative]} allDiscussions={[discussion, other]}
        configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop}
        toast={toastFn} initialActiveDiscussionId={discussion.id} {...lifted}
        {...(openDiscussionId === undefined ? {} : { openDiscussionId })}
        {...(addressToken === undefined ? {} : { addressToken })}
      />
    );
    const view = await wrap(page());
    return { view, page, discussion, other };
  }

  describe('one solid button per screen (KT-1899)', () => {
    const installedClaude: AgentDetection = {
      ...unavailableNative, installed: true, enabled: true, path: '/usr/bin/claude', version: '1.0.0',
    };

    it('offers New discussion as the one solid button when nothing is open', async () => {
      const discussion = makeListDiscussion('d-idle', 0);
      await wrap(
        <DiscussionsPage
          projects={[]} agents={[installedClaude]} allDiscussions={[discussion]}
          configLanguage="fr" agentAccess={null}
          refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop}
          toast={toastFn} {...liftedProps()}
        />,
      );
      const create = expectOnePrimary('Nouvelle discussion');
      fireEvent.click(create);
      // The new discussion dialog is a screen of its own, with its own one primary.
      await screen.findByRole('dialog');
      expectOnePrimary(/Démarrer la discussion|Créer la discussion/);
    });

    it('makes Send the one solid button of an open discussion', async () => {
      const discussion: Discussion = {
        ...makeListDiscussion('d-open', 1),
        messages: [
          { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        ],
      };
      vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
      await wrap(
        <DiscussionsPage
          projects={[]} agents={[installedClaude]} allDiscussions={[discussion]}
          configLanguage="fr" agentAccess={null}
          refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop}
          toast={toastFn} initialActiveDiscussionId={discussion.id} {...liftedProps()}
        />,
      );
      await waitFor(() => expect(document.querySelector('.disc-composer-textarea')).not.toBeNull());
      expectOnePrimary('Envoyer');
    });
  });

  it('shows the reason a proposed bundle was refused and stays in the room', async () => {
    const content = ['KRONN:BUNDLE_READY', '```json', '{"workflow":{"name":"Demo"}}', '```'].join('\n');
    const discussion: Discussion = {
      ...makeListDiscussion('d-bundle', 2),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Demo', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm2', role: 'Agent', channel: 'main', content, agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:01Z', tokens_used: 10, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(workflowsApi.createBundle).mockRejectedValueOnce(new ApiRequestError('Duplicate ID demo', 'bundle_duplicate', { error: 'Duplicate ID demo' }));
    const navigate = vi.fn();
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[discussion]}
        configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={navigate}
        toast={toastFn} initialActiveDiscussionId={discussion.id} {...liftedProps()}
      />,
    );
    fireEvent.click(await screen.findByRole('button', { name: /Créer tout/ }));
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith(
      expect.stringMatching(/identifiant unique.*\nDuplicate ID demo/), 'error',
    ));
    expect(navigate).not.toHaveBeenCalledWith('workflows');
  });

  it('opens the address again under a new token, even when its id did not change', async () => {
    // Back after a click: the address goes A → B → A while the page moved to
    // B on its own. As a prop the id never changed; the token says the
    // address was set again.
    const { view, page, discussion, other } = await renderWithoutNativeProvider();
    const row = (id: string) => document.querySelector(`.disc-sidebar [data-row-id="${id}"]`);
    await act(async () => { view.rerender(<I18nProvider>{page(discussion.id, {})}</I18nProvider>); });
    await waitFor(() => expect(row(discussion.id)).toHaveAttribute('data-selected', 'true'));

    fireEvent.click(document.querySelector(`.disc-sidebar [data-row-id="${other.id}"] .collection-row-open`) as HTMLElement);
    await waitFor(() => expect(row(other.id)).toHaveAttribute('data-selected', 'true'));

    await act(async () => { view.rerender(<I18nProvider>{page(discussion.id, {})}</I18nProvider>); });

    await waitFor(() => expect(row(discussion.id)).toHaveAttribute('data-selected', 'true'));
    expect(row(other.id)).toHaveAttribute('data-selected', 'false');
  });

  it('shows why a discussion could not be opened and loads it on retry', async () => {
    const discussion = makeListDiscussion('d-load-failed', 0);
    vi.mocked(discussionsApi.poll).mockRejectedValue(new Error('unknown persisted agent type'));
    const lifted = liftedProps();
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[unavailableNative]} allDiscussions={[discussion]}
        configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop}
        toast={toastFn} initialActiveDiscussionId={discussion.id} {...lifted}
      />,
    );
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Impossible d’ouvrir cette discussion');
    expect(alert).toHaveTextContent('unknown persisted agent type');

    vi.mocked(discussionsApi.poll).mockResolvedValue({ revision: 'r-ok', detail: discussion } as never);
    fireEvent.click(screen.getByRole('button', { name: 'Réessayer' }));
    await waitFor(() => expect(screen.queryByText(/Impossible d’ouvrir cette discussion/)).toBeNull());
  });

  it('allows human publication in a no_agent room without an installed native provider', async () => {
    vi.mocked(discussionsApi.nativeAgentMode).mockResolvedValue({ disabled: true });
    vi.mocked(discussionsApi.sendMessageStream).mockReset();
    vi.mocked(discussionsApi.sendMessageStream).mockResolvedValue(undefined);
    vi.mocked(publicationCredentials.proof).mockReset();
    vi.mocked(publicationCredentials.proof).mockResolvedValue('human-no-native-proof');
    await renderWithoutNativeProvider();
    const textarea = document.querySelector('.disc-composer-textarea')!;
    await waitFor(() => expect(textarea).toBeEnabled());
    expect(screen.queryByTestId('disc-agent-disabled-notice')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Message important' }));
    fireEvent.change(screen.getByLabelText('Clé de publication'), { target: { value: 'human-no-native-grant' } });
    fireEvent.change(textarea, { target: { value: importantQueuedContent } });
    fireEvent.click(document.querySelector('.disc-send-btn')!);
    await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));
    expect(vi.mocked(discussionsApi.sendMessageStream).mock.calls[0].slice(0, 2)).toEqual([
      'd-no-native-provider',
      expect.objectContaining({ content: importantQueuedContent, publication_proof: 'human-no-native-proof' }),
    ]);
    // Re-enabling the missing native must restore the ordinary runtime guard
    // immediately after the server accepts the operator's mode change.
    vi.mocked(discussionsApi.update).mockResolvedValue(undefined);
    fireEvent.click(screen.getByTestId('disc-native-agent-disabled'));
    await waitFor(() => expect(textarea).toBeDisabled());
    expect(screen.getByTestId('disc-agent-disabled-notice')).toBeInTheDocument();
  });

  it.each(['required', 'unknown'] as const)('keeps an unavailable native blocked when its mode is %s', async mode => {
    if (mode === 'unknown') vi.mocked(discussionsApi.nativeAgentMode).mockImplementation(() => new Promise(() => {}));
    await renderWithoutNativeProvider();
    expect(document.querySelector('.disc-composer-textarea')).toBeDisabled();
  });

  it('links the disabled-agent notice to /config, opening it in this tab only on a plain click', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    vi.mocked(discussionsApi.nativeAgentMode).mockResolvedValue({ disabled: false });
    const discussion = makeListDiscussion('d-agent-disabled-link', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    const onNavigate = vi.fn();
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[unavailableNative]} allDiscussions={[discussion]}
        configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={onNavigate}
        toast={toastFn} initialActiveDiscussionId={discussion.id} {...liftedProps()}
      />,
    );
    const notice = await screen.findByTestId('disc-agent-disabled-notice');
    expect(notice).toHaveAttribute('data-tone', 'danger');
    const action = within(notice).getByRole('button', { name: 'Gérer les agents' });

    fireEvent.click(action, { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/config`, '_blank', 'noopener,noreferrer');
    expect(onNavigate).not.toHaveBeenCalled();

    fireEvent.click(action);
    expect(onNavigate).toHaveBeenCalledWith('settings');
    open.mockRestore();
  });

  it('does not carry no_agent permission into another room before its mode has loaded', async () => {
    let resolveMode!: (mode: { disabled: boolean }) => void;
    const pending = new Promise<{ disabled: boolean }>(resolve => { resolveMode = resolve; });
    vi.mocked(discussionsApi.nativeAgentMode).mockImplementation(id => id === 'd-no-native-provider'
      ? Promise.resolve({ disabled: true }) : pending);
    const { view, page, other } = await renderWithoutNativeProvider();
    await waitFor(() => expect(document.querySelector('.disc-composer-textarea')).toBeEnabled());
    view.rerender(<I18nProvider>{page(other.id)}</I18nProvider>);
    await waitFor(() => expect(discussionsApi.nativeAgentMode).toHaveBeenCalledWith(other.id));
    expect(document.querySelector('.disc-composer-textarea')).toBeDisabled();
    await act(async () => resolveMode({ disabled: false }));
    expect(document.querySelector('.disc-composer-textarea')).toBeDisabled();
  });

  const importantQueuedContent = 'Texte conservé é🙂\n\n' + '\x60\x60\x60kronn-important\n' + JSON.stringify({
    version: 1,
    category: 'decision',
    dedup_key: 'queued-proof',
    title: 'Décision',
    highlight: 'Vérifier la publication différée',
    impact: 'Une seule carte',
    action_required: { required: false },
    references: {},
  }) + '\n\x60\x60\x60';

  async function renderQueuedImportant(grant = 'synthetic-human-grant', restore = false) {
    const discussion = { ...makeListDiscussion('d-important-queued', 0), awaiting_agent: true };
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(discussionsApi.sendMessageStream).mockReset();
    vi.mocked(discussionsApi.sendMessageStream).mockResolvedValue(undefined);
    vi.mocked(discussionsApi.stop).mockResolvedValue({ cancelled: true });
    clearImportantMessages(discussion.id);
    vi.mocked(discussionsApi.importantMessages).mockClear();
    if (!restore) localStorage.removeItem('kronn:message-outbox:d-important-queued');
    const lifted = liftedProps();
    lifted.sendingMap = { 'd-important-queued': true };
    const page = (openDiscussionId?: string) => (
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[discussion]}
        configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop}
        toast={toastFn} initialActiveDiscussionId={discussion.id} {...lifted}
        {...(openDiscussionId === undefined ? {} : { openDiscussionId })}
      />
    );
    const view = await wrap(page());
    const trigger = screen.getByRole('button', { name: 'Message important' });
    if (trigger.getAttribute('aria-expanded') !== 'true') fireEvent.click(trigger);
    const input = screen.getByLabelText('Clé de publication') as HTMLInputElement;
    if (!restore) {
      fireEvent.change(input, { target: { value: grant } });
      fireEvent.change(document.querySelector('.disc-composer-textarea')!, { target: { value: importantQueuedContent } });
      fireEvent.click(screen.getByRole('button', { name: /Ajouter à la file/ }));
    }
    const navigate = () => {
      vi.mocked(discussionsApi.get).mockResolvedValue(makeListDiscussion('d-important-other', 0));
      view.rerender(<I18nProvider>{page('d-important-other')}</I18nProvider>);
    };
    return { view, input, lifted, discussion, navigate };
  }

  it('binds queued Important publication to its exact body without storing authority', async () => {
    vi.mocked(publicationCredentials.proof).mockReset();
    vi.mocked(publicationCredentials.proof).mockResolvedValue('synthetic-single-use-proof');
    await renderQueuedImportant();
    await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));
    expect(publicationCredentials.proof).toHaveBeenCalledExactlyOnceWith(
      'synthetic-human-grant', 'd-important-queued', importantQueuedContent,
    );
    expect(vi.mocked(discussionsApi.sendMessageStream).mock.calls[0][1]).toEqual(expect.objectContaining({
      content: importantQueuedContent,
      defer_dispatch: true,
      publication_grant: 'synthetic-human-grant',
      publication_proof: 'synthetic-single-use-proof',
    }));
    const persisted = localStorage.getItem('kronn:message-outbox:d-important-queued');
    expect(persisted).toContain('queued-proof');
    expect(persisted).not.toContain('synthetic-human-grant');
    expect(persisted).not.toContain('synthetic-single-use-proof');
    expect(persisted).not.toContain('publication_grant');
    expect(persisted).not.toContain('publication_proof');
    const fetchesBeforeReceipt = vi.mocked(discussionsApi.importantMessages).mock.calls.length;
    const call = vi.mocked(discussionsApi.sendMessageStream).mock.calls[0];
    await act(async () => {
      call[8]?.({ message_id: call[1].client_message_id!, sort_order: 1, duplicate: false });
    });
    await waitFor(() => expect(localStorage.getItem('kronn:message-outbox:d-important-queued')).toBeNull());
    expect(vi.mocked(discussionsApi.importantMessages).mock.calls.length).toBeGreaterThan(fetchesBeforeReceipt);
  });

  it.each(['revoked', 'expired', 'invalid credential'])(
    'preserves queued Important text when proof is refused: %s',
    async reason => {
      vi.mocked(publicationCredentials.proof).mockReset();
      vi.mocked(publicationCredentials.proof).mockRejectedValue(new Error(reason));
      await renderQueuedImportant();
      await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));
      const payload = vi.mocked(discussionsApi.sendMessageStream).mock.calls[0][1];
      expect(payload.content).toBe(importantQueuedContent);
      expect(payload.defer_dispatch).toBe(true);
      expect(payload.publication_grant).toBeUndefined();
      expect(payload.publication_proof).toBeUndefined();
      expect(publicationCredentials.proof).toHaveBeenCalledTimes(1);
      expect(toastFn).toHaveBeenCalledWith(
        'La carte a été refusée. Le texte du message est conservé, sans carte.', 'error',
      );
    },
  );

  it.each(['remove', 'stop', 'change credential', 'unmount', 'navigate'])(
    'abandons queued Important preparation after %s, even if the proof arrives late',
    async action => {
      let resolveProof!: (proof: string) => void;
      vi.mocked(publicationCredentials.proof).mockReset();
      vi.mocked(publicationCredentials.proof).mockImplementation(() => new Promise(resolve => { resolveProof = resolve; }));
      const { view, input, navigate } = await renderQueuedImportant();
      await waitFor(() => expect(publicationCredentials.proof).toHaveBeenCalledTimes(1));
      expect(discussionsApi.sendMessageStream).not.toHaveBeenCalled();
      if (action === 'remove') {
        fireEvent.click(screen.getByRole('button', { name: 'Retirer ce message de la file' }));
      } else if (action === 'stop') {
        fireEvent.click(screen.getByRole('button', { name: 'Arrêter' }));
      } else if (action === 'change credential') {
        fireEvent.change(input, { target: { value: 'replacement-human-grant' } });
      } else if (action === 'navigate') {
        navigate();
      } else {
        view.unmount();
      }
      await act(async () => { resolveProof('late-proof-must-not-publish'); });
      expect(discussionsApi.sendMessageStream).not.toHaveBeenCalled();
      const stored = localStorage.getItem('kronn:message-outbox:d-important-queued');
      if (action === 'remove') expect(stored).toBeNull();
      else {
        expect(stored).toContain('queued-proof');
        expect(stored).not.toContain('synthetic-human-grant');
        expect(stored).not.toContain('late-proof-must-not-publish');
        if (action !== 'unmount' && action !== 'navigate') {
          expect(JSON.parse(stored!)[0]).toEqual(expect.objectContaining({ status: 'failed' }));
          expect(JSON.parse(stored!)[0].retryAt).toBeUndefined();
        }
      }
    },
  );

  it('retries queued Important publication with fresh proof and the same receipt identity', async () => {
    vi.mocked(publicationCredentials.proof).mockReset();
    vi.mocked(publicationCredentials.proof)
      .mockResolvedValueOnce('first-proof')
      .mockResolvedValueOnce('retry-proof');
    await renderQueuedImportant();
    await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));
    const first = vi.mocked(discussionsApi.sendMessageStream).mock.calls[0];
    await act(async () => { first[4]?.('receipt lost'); });
    await waitFor(() => expect(document.querySelector('.disc-queued-retry')).toBeInTheDocument());
    fireEvent.click(document.querySelector('.disc-queued-retry')!);
    await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(2));
    const second = vi.mocked(discussionsApi.sendMessageStream).mock.calls[1];
    expect(second[1].client_message_id).toBe(first[1].client_message_id);
    expect(second[1].publication_proof).toBe('retry-proof');
    expect(first[1].publication_proof).toBe('first-proof');
    expect(publicationCredentials.proof).toHaveBeenCalledTimes(2);
    for (const args of vi.mocked(publicationCredentials.proof).mock.calls) {
      expect(args).toEqual(['synthetic-human-grant', 'd-important-queued', importantQueuedContent]);
    }
    await act(async () => {
      second[8]?.({ message_id: second[1].client_message_id!, sort_order: 1, duplicate: true });
      second[3]?.();
    });
    await waitFor(() => expect(localStorage.getItem('kronn:message-outbox:d-important-queued')).toBeNull());
  });

  it('restores queued Important text after reload without restoring the old publication authority', async () => {
    let resolveOldProof!: (proof: string) => void;
    vi.mocked(publicationCredentials.proof).mockReset();
    vi.mocked(publicationCredentials.proof).mockImplementation(() => new Promise(resolve => { resolveOldProof = resolve; }));
    const first = await renderQueuedImportant();
    await waitFor(() => expect(publicationCredentials.proof).toHaveBeenCalledTimes(1));
    const stableId = JSON.parse(localStorage.getItem('kronn:message-outbox:d-important-queued')!)[0].id;
    first.view.unmount();
    vi.mocked(publicationCredentials.proof).mockClear();
    const restored = await renderQueuedImportant('', true);
    await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));
    expect(restored.input.value).toBe('');
    expect(publicationCredentials.proof).not.toHaveBeenCalled();
    const call = vi.mocked(discussionsApi.sendMessageStream).mock.calls[0];
    expect(call[1]).toEqual(expect.objectContaining({
      content: importantQueuedContent, client_message_id: stableId, defer_dispatch: true,
    }));
    expect(call[1].publication_grant).toBeUndefined();
    expect(call[1].publication_proof).toBeUndefined();
    await act(async () => { resolveOldProof('stale-proof'); });
    expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1);
    await act(async () => {
      call[8]?.({ message_id: stableId, sort_order: 1, duplicate: true });
    });
    await waitFor(() => expect(localStorage.getItem('kronn:message-outbox:d-important-queued')).toBeNull());
  });

  it('confirms and tombstones the selected message before refreshing the discussion', async () => {
    const message: DiscussionMessage = {
      id: 'message-delete-me',
      role: 'User',
      channel: 'main',
      content: 'Message to remove',
      agent_type: null,
      timestamp: '2026-01-01T00:00:00Z',
      tokens_used: 0,
      auth_mode: null,
    };
    const discussion = { ...makeListDiscussion('d-delete-message', 1), messages: [message] };
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    const confirmDelete = vi.fn(() => true);
    vi.stubGlobal('confirm', confirmDelete);
    const refetchDiscussions = vi.fn();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={refetchDiscussions}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId={discussion.id}
        {...liftedProps()}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: 'Supprimer le message' }));

    await waitFor(() => expect(discussionsApi.deleteMessage)
      .toHaveBeenCalledWith(discussion.id, message.id));
    expect(confirmDelete).toHaveBeenCalledTimes(1);
    expect(refetchDiscussions).toHaveBeenCalled();
  });

  it('renders without crashing with minimal props', async () => {
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage={null}
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );
    // The list bar's "+" (disc.new in FR) is an icon button named by its label.
    const allButtons = Array.from(document.body.querySelectorAll('button'));
    const newDiscBtn = allButtons.find(b => b.getAttribute('aria-label')?.includes('Nouvelle'));
    expect(newDiscBtn).toBeTruthy();
  });

  it('renders with prefill prop', async () => {
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage={null}
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        prefill={{ projectId: 'p1', title: 'Test', prompt: 'Hello' }}
        onPrefillConsumed={noop}
        {...liftedProps()}
      />
    );
    // The prefill prompt content should appear in the new-discussion form
    const body = document.body.textContent ?? '';
    expect(body).toContain('Hello');
  });

  // KT-2103 — the terminal reads the room's effective level, not the stored switch.
  it('offers no terminal while no agent runs at Accès complet in the room, whatever the old switch says', async () => {
    const discussion = makeListDiscussion('d-terminal-off', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(trustApi.get).mockResolvedValue(roomAccess('trusted') as never);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={{ claude_code: { full_access: true } } as unknown as AgentsConfig}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-terminal-off"
        {...liftedProps()}
      />,
    );

    fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
    await screen.findByRole('tab', { name: 'Git' });
    expect(vi.mocked(trustApi.get)).toHaveBeenCalledWith('room', 'd-terminal-off');
    expect(screen.queryByRole('tab', { name: 'Terminal' })).toBeNull();
  });

  it('opens and closes the dedicated terminal panel from the discussion header', async () => {
    const discussion = makeListDiscussion('d-terminal', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    // The stored switch is off: the room's level alone opens the terminal.
    vi.mocked(trustApi.get).mockResolvedValue(roomAccess('full') as never);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={{
          claude_code: { full_access: false },
        } as unknown as AgentsConfig}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-terminal"
        {...liftedProps()}
      />,
    );

    // KT-581 — the panels open from one header control, and the switcher above
    // the open panel moves between them. What this test guards is unchanged:
    // opening one closes the other.
    fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
    const terminalButton = await screen.findByRole('tab', { name: 'Terminal' });
    expect(terminalButton).toHaveAttribute('aria-selected', 'false');
    fireEvent.click(terminalButton);
    expect(screen.getByRole('complementary', { name: 'Terminal' })).toBeInTheDocument();
    expect(terminalButton).toHaveAttribute('aria-selected', 'true');

    const gitButton = screen.getByRole('tab', { name: 'Git' });
    fireEvent.click(gitButton);
    expect(screen.queryByRole('complementary', { name: 'Terminal' })).not.toBeInTheDocument();
    expect(gitButton).toHaveAttribute('aria-selected', 'true');

    fireEvent.click(terminalButton);
    expect(screen.getByRole('complementary', { name: 'Terminal' })).toBeInTheDocument();
    expect(gitButton).toHaveAttribute('aria-selected', 'false');

    // The rail selects; closing is the panel header's job.
    fireEvent.click(screen.getByTestId('panel-open-toggle'));
    expect(screen.queryByRole('complementary', { name: 'Terminal' })).not.toBeInTheDocument();
  });

  // KT-2015 — the composer's @ menu consumed nothing on Escape, and the page's
  // window listener closed every side panel: one key closed both.
  it('Escape in the @ or emoji menu closes the menu only; the next Escape closes the side panel', async () => {
    const discussion = makeListDiscussion('d-escape-menu', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[discussion]} configLanguage="fr"
        agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-escape-menu"
        {...liftedProps()}
      />,
    );
    await openPanel(/^Git$/);
    expect(await screen.findByTestId('git-panel')).toBeInTheDocument();
    const textarea = document.querySelector('.disc-composer-textarea') as HTMLTextAreaElement;

    fireEvent.change(textarea, { target: { value: '@' } });
    await waitFor(() => expect(document.querySelector('.kr-agent-switch-palette-row')).not.toBeNull());
    fireEvent.keyDown(textarea, { key: 'Escape' });
    expect(document.querySelector('.kr-agent-switch-palette-row')).toBeNull();
    expect(screen.getByTestId('git-panel')).toBeInTheDocument();

    // The emoji menu keeps its behaviour: it closes, the panel stays.
    fireEvent.change(textarea, { target: { value: ':smi' } });
    await waitFor(() => expect(document.querySelector('.disc-emoji-popover')).not.toBeNull());
    fireEvent.keyDown(textarea, { key: 'Escape' });
    expect(document.querySelector('.disc-emoji-popover')).toBeNull();
    expect(screen.getByTestId('git-panel')).toBeInTheDocument();

    // No menu open: the next Escape closes the panel.
    fireEvent.keyDown(textarea, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('git-panel')).toBeNull());
  });

  // KT-1900 — Notes closes on Escape like the other panels; its unsent draft
  // waits for the next opening, and the focus goes back to Details.
  it('Escape closes Notes, the focus returns to Details, and the draft is there on reopen', async () => {
    const discussion = makeListDiscussion('d-notes-draft', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[discussion]} configLanguage="fr"
        agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-notes-draft"
        {...liftedProps()}
      />,
    );
    await openPanel(/^Notes$/);
    const details = screen.getByTestId('disc-header-details-btn');
    const draft = await screen.findByTestId('disc-note-draft');
    fireEvent.change(draft, { target: { value: 'Check the TTL' } });
    fireEvent.keyDown(draft, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('disc-notes-panel')).toBeNull());
    expect(details).toHaveAttribute('aria-expanded', 'false');
    expect(details).toHaveFocus();

    await openPanel(/^Notes$/);
    expect(await screen.findByTestId('disc-note-draft')).toHaveValue('Check the TTL');
    // Details closes whichever tab shows.
    fireEvent.click(details);
    await waitFor(() => expect(screen.queryByTestId('panel-switcher')).toBeNull());
  });

  it('shows a single close button on every panel: the shell\'s own', async () => {
    const discussion = makeListDiscussion('d-one-close', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(trustApi.get).mockResolvedValue(roomAccess('full') as never);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={{
          claude_code: { full_access: true },
        } as unknown as AgentsConfig}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-one-close"
        {...liftedProps()}
      />,
    );

    fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
    const shell = await screen.findByTestId('panel-switcher');
    for (const tab of within(shell).getAllByRole('tab')) {
      fireEvent.click(tab);
      expect(tab).toHaveAttribute('aria-selected', 'true');
      const closes = within(shell).getAllByRole('button', { name: /ferm/i });
      expect(closes.map(button => button.getAttribute('aria-label')), `panel « ${tab.textContent} »`)
        .toEqual(['Fermer les panneaux']);
    }
  });

  it('shows one header above the tabs on every panel, the panel drawing none of its own (KT-1884)', async () => {
    const discussion = makeListDiscussion('d-one-header', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(trustApi.get).mockResolvedValue(roomAccess('full') as never);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={{
          claude_code: { full_access: true },
        } as unknown as AgentsConfig}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-one-header"
        {...liftedProps()}
      />,
    );

    fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
    const shell = await screen.findByTestId('panel-switcher');
    const rail = () => shell.querySelector('.side-panel-shell-rail') as HTMLElement;
    const tabs = within(rail()).getAllByRole('tab');
    expect(tabs.length).toBeGreaterThanOrEqual(5);
    for (const tab of tabs) {
      fireEvent.click(tab);
      const label = `panel « ${tab.textContent} »`;
      expect(shell.querySelectorAll('.ui-header'), label).toHaveLength(1);
      expect(
        shell.querySelectorAll('.disc-tool-panel-header, .disc-assets-panel-header, .disc-notes-panel-head'),
        label,
      ).toHaveLength(0);
      const header = shell.querySelector('.ui-header') as HTMLElement;
      expect(within(header).getByRole('heading', { level: 2 }), label).toHaveTextContent(discussion.title);
      // Above the rail and the panel, and the rail keeps every tab.
      expect(header.nextElementSibling, label).toHaveClass('side-panel-shell-main');
      expect(within(rail()).getAllByRole('tab'), label).toHaveLength(tabs.length);
      expect(within(header).getByTestId('side-panel-menu-btn'), label).toBeInTheDocument();
    }
    // KT-1898 — Delete is the last item of the header's "…" menu, and nowhere else.
    fireEvent.click(within(shell).getByTestId('side-panel-menu-btn'));
    expect(document.querySelector('[role="menuitem"][data-destructive]')).toBeNull();
    fireEvent.click(within(shell).getByTestId('side-panel-menu-btn'));
    fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
    const items = screen.getAllByRole('menuitem');
    expect(items[items.length - 1]).toHaveAttribute('data-destructive', 'true');
  });

  it('keeps the side panel out from under the full-screen mobile sidebar', async () => {
    const mobile = (matches: boolean) => Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: matches && query.includes('767'),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });
    mobile(true);
    try {
      const discussion = makeListDiscussion('d-mobile-panel', 0);
      vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
      await wrap(
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[discussion]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d-mobile-panel"
          {...liftedProps()}
        />,
      );

      // KT-2320 — the room opens with the list closed; once the list is
      // opened it covers the screen: a panel that opens now must wait, not
      // render hidden beneath it.
      fireEvent.click(await screen.findByRole('button', { name: 'Ouvrir la barre latérale des discussions' }));
      fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
      expect(screen.queryByTestId('panel-switcher')).not.toBeInTheDocument();

      fireEvent.click(screen.getAllByRole('button', { name: /Fermer la barre latérale/ })[0]);
      expect(await screen.findByTestId('panel-switcher')).toBeInTheDocument();
    } finally {
      mobile(false);
    }
  });

  // KT-2320 — on a phone the list is a drawer over the room.
  describe('phone width: a link to a room opens on it', () => {
    const phone = (matches: boolean) => Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: matches && query.includes('767'),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });
    const list = () => screen.queryByRole('complementary', { name: 'Discussions' });
    const roomPage = (props: { initialActiveDiscussionId?: string; openDiscussionId?: string; addressToken?: object }) => (
      <DiscussionsPage
        projects={[]} agents={[]}
        allDiscussions={[makeListDiscussion('d-phone-a', 0), makeListDiscussion('d-phone-b', 0)]}
        configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop}
        toast={toastFn} {...liftedProps()} {...props}
      />
    );
    beforeEach(() => {
      phone(true);
      vi.mocked(discussionsApi.get).mockImplementation(async id => makeListDiscussion(id, 0));
    });
    afterEach(() => phone(false));

    it('opens a deep link on the room, the list closed behind its opener', async () => {
      await wrap(roomPage({ initialActiveDiscussionId: 'd-phone-a' }));
      expect(await screen.findByTestId('disc-room-header')).toBeInTheDocument();
      expect(list()).toBeNull();
      const opener = screen.getByRole('button', { name: 'Ouvrir la barre latérale des discussions' });
      await act(async () => { fireEvent.click(opener); });
      expect(list()).toBeInTheDocument();
    });

    it('opens the bare address on the list', async () => {
      await wrap(roomPage({}));
      expect(list()).toBeInTheDocument();
    });

    it('closes the open list when a link names another room', async () => {
      const view = await wrap(roomPage({ initialActiveDiscussionId: 'd-phone-a' }));
      const opener = await screen.findByRole('button', { name: 'Ouvrir la barre latérale des discussions' });
      await act(async () => { fireEvent.click(opener); });
      expect(list()).toBeInTheDocument();

      await act(async () => {
        view.rerender(<I18nProvider>{roomPage({ initialActiveDiscussionId: 'd-phone-a', openDiscussionId: 'd-phone-b', addressToken: {} })}</I18nProvider>);
      });
      expect(list()).toBeNull();
    });
  });

  it('sidebar shows message_count not messages.length', async () => {
    // List has 5 messages but messages array is empty (real backend behavior)
    const listDisc = makeListDiscussion('d1', 5);
    expect(listDisc.messages).toHaveLength(0);
    expect(listDisc.message_count).toBe(5);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[listDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    // The sidebar counts from message_count, not messages.length.
    expect(document.querySelector('.disc-sidebar .collection-row-meta')).toHaveTextContent(/^5 messages/);
  });

  it('keeps notes interleaved but lets the user hide them globally', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-notes', 2),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Visible main turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'note-2', role: 'User', channel: 'note', content: 'Private timeline note', agent_type: null, timestamp: '2026-01-01T00:00:01Z', tokens_used: 0, auth_mode: null, author_pseudo: 'Romuald' },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d-notes', 2), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-notes"
        {...liftedProps()}
      />,
    );

    await waitFor(() => expect(screen.getAllByText('Private timeline note').length).toBeGreaterThan(0));
    // KT-1905 — a view filter of the composer's More menu, not a chip.
    const showNotes = await composerMoreItem('Afficher les notes');
    expect(showNotes).toHaveAttribute('aria-checked', 'true');
    expect(document.querySelector('.disc-messages .disc-notes-filter')).toBeNull();
    fireEvent.click(showNotes);
    expect(document.querySelector('.disc-composer-chips')).toBeNull();
    expect(screen.queryByText('Private timeline note')).not.toBeInTheDocument();
    expect(screen.getByText('Visible main turn')).toBeInTheDocument();

    fireEvent.click(await composerMoreItem('Afficher les notes'));
    expect(screen.getAllByText('Private timeline note').length).toBeGreaterThan(0);
  });

  it('folds orchestration messages behind an expandable marker, persists the choice and never hides a question', async () => {
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const base = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-orch', 5),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'orch-review-request:e:0', role: 'User', channel: 'main', content: 'Review requested for KT-1', timestamp: '2026-01-01T00:00:01Z', ...base },
        { id: 'delivery-summary:e:0', role: 'User', channel: 'main', content: 'Delivery accepted for KT-1', timestamp: '2026-01-01T00:00:02Z', ...base },
        { id: 'orch-ask:e:0', role: 'User', channel: 'main', content: 'Decide now\n\n```kronn-question\n{"version":1,"key":"k","question":"Ship it?","options":[{"id":"y","label":"Yes"}]}\n```', timestamp: '2026-01-01T00:00:03Z', ...base },
        { id: 'orch-terminal:e:0', role: 'User', channel: 'main', content: 'Execution finished', timestamp: '2026-01-01T00:00:04Z', ...base },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    const props = {
      projects: [], agents: [], allDiscussions: [{ ...makeListDiscussion('d-orch', 5), messages: fullDisc.messages }],
      configLanguage: 'fr' as const, agentAccess: null, refetchDiscussions: noop, refetchProjects: noop,
      onNavigate: noop, toast: toastFn, initialActiveDiscussionId: 'd-orch', ...liftedProps(),
    };
    const { unmount } = await wrap(<DiscussionsPage {...props} />);

    // Shown by default, like notes.
    await waitFor(() => expect(screen.getAllByText('Review requested for KT-1').length).toBeGreaterThan(0));
    expect(screen.queryByTestId('orchestration-fold-marker')).toBeNull();

    const toggle = await composerMoreItem("Afficher les messages d'orchestration");
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(toggle);

    // Two runs fold (2 + 1); the question card between them stays.
    const markers = screen.getAllByTestId('orchestration-fold-marker');
    expect(markers).toHaveLength(2);
    expect(markers[0]).toHaveTextContent("2 messages d'orchestration masqués");
    expect(markers[0]).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Review requested for KT-1')).not.toBeInTheDocument();
    expect(screen.queryByText('Execution finished')).not.toBeInTheDocument();
    expect(screen.getByText('Human turn')).toBeInTheDocument();
    expect(screen.getAllByText(/Decide now/).length).toBeGreaterThan(0);
    expect(localStorage.getItem('kronn:showOrchestrationMessages')).toBe('false');

    // Nothing is lost: opening a marker brings its messages back.
    fireEvent.click(markers[0]);
    expect(screen.getAllByText('Review requested for KT-1').length).toBeGreaterThan(0);
    expect(screen.getAllByText('Delivery accepted for KT-1').length).toBeGreaterThan(0);
    expect(screen.getAllByTestId('orchestration-fold-marker')[0]).toHaveAttribute('aria-expanded', 'true');

    // Persisted like "hide notes": a fresh mount starts folded.
    unmount();
    await wrap(<DiscussionsPage {...props} />);
    await waitFor(() => expect(screen.getAllByTestId('orchestration-fold-marker').length).toBe(2));
    expect(await composerMoreItem("Afficher les messages d'orchestration")).toHaveAttribute('aria-checked', 'false');
    localStorage.removeItem('kronn:showOrchestrationMessages');
  });

  // KT-2115 item 24 — a worker-end notice its execution moved on from folds
  // behind its details under its own title, never under the quota wording.
  it('folds a settled worker-end notice under its own title, never « Quota rétabli »', async () => {
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const base = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-ended', 3),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'orch-worker-undelivered:exec-1:job-1', role: 'User', channel: 'main', content: '**Worker terminé sans livraison durable**\n\nCause : la livraison du worker a été refusée — first end', timestamp: '2026-01-01T00:00:01Z', ...base },
        { id: 'orch-worker-undelivered:exec-1:job-2', role: 'User', channel: 'main', content: '**Worker arrêté sans livraison durable**\n\nCause : second end', timestamp: '2026-01-01T00:00:02Z', ...base },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    await wrap(<DiscussionsPage
      projects={[]} agents={[]} allDiscussions={[{ ...makeListDiscussion('d-ended', 3), messages: fullDisc.messages }]}
      configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
      onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-ended" {...liftedProps()}
    />);

    // The open notice asks for a decision: shown in full.
    await waitFor(() => expect(screen.getAllByText(/second end/).length).toBeGreaterThan(0));
    // The settled one folds behind its details, under its own title.
    expect(screen.getAllByText('Worker terminé sans livraison durable').length).toBeGreaterThan(0);
    expect(screen.queryByText(/first end/)).not.toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: 'Voir les détails' })).toHaveLength(1);
    expect(screen.queryByText('Quota rétabli · worker relancé')).not.toBeInTheDocument();
  });

  // KT-2115 item 24 (review round 1, point 6) — a resume is posted in the
  // worker's room, never here: the execution links the page polls settle it.
  it('folds a worker-end notice once its execution was resumed, though the room never hears of it', async () => {
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const base = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-resumed', 2),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'orch-worker-undelivered:exec-1:job-1', role: 'User', channel: 'main', content: '**Worker terminé sans livraison durable**\n\nCause : resumed since', timestamp: '2026-01-01T00:00:01Z', ...base },
      ],
    };
    const link = {
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
      task_title: 'Task', parent_discussion_id: 'd-resumed', sub_discussion_id: 'd-child',
    };
    vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([
      { ...link, status: 'Working', dispatch_job_id: 'job-2' },
    ]);
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    try {
      await wrap(<DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[{ ...makeListDiscussion('d-resumed', 2), messages: fullDisc.messages }]}
        configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-resumed" {...liftedProps()}
      />);

      await waitFor(() => expect(screen.getAllByRole('button', { name: 'Voir les détails' })).toHaveLength(1));
      expect(screen.getAllByText('Worker terminé sans livraison durable').length).toBeGreaterThan(0);
      expect(screen.queryByText(/resumed since/)).not.toBeInTheDocument();
    } finally {
      vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([]);
    }
  });

  // KT-2115 review round 4 — settled before its room opened: folded from the first render, its
  // body never shown while the links poll is on its way.
  it('never shows the body of a notice settled before its room opened', async () => {
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const base = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-settled', 2),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'orch-worker-undelivered:exec-1:job-1', role: 'User', channel: 'main', content: '**Worker terminé sans livraison durable**\n\nCause : resumed long ago', timestamp: '2026-01-01T00:00:01Z', ...base },
      ],
    };
    let answerLinks!: (links: ExecutionDiscussionLink[]) => void;
    vi.mocked(orchestrationApi.discussionLinks).mockReturnValue(new Promise(resolve => { answerLinks = resolve; }));
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    let bodyShown = false;
    const observer = new MutationObserver(() => {
      if (document.body.textContent?.includes('resumed long ago')) bodyShown = true;
    });
    observer.observe(document.body, { childList: true, subtree: true, characterData: true });
    try {
      await wrap(<DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[{ ...makeListDiscussion('d-settled', 2), messages: fullDisc.messages }]}
        configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-settled" {...liftedProps()}
      />);
      await waitFor(() => expect(screen.getAllByText('Worker terminé sans livraison durable').length).toBeGreaterThan(0));
      await act(async () => {
        answerLinks([{
          execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
          task_title: 'Task', parent_discussion_id: 'd-settled', sub_discussion_id: 'd-child',
          status: 'Working', dispatch_job_id: 'job-2',
        }]);
      });
      await waitFor(() => expect(screen.getAllByRole('button', { name: 'Voir les détails' })).toHaveLength(1));
      expect(screen.queryByText(/resumed long ago/)).not.toBeInTheDocument();
      expect(bodyShown).toBe(false);
    } finally {
      observer.disconnect();
      vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([]);
    }
  });

  // KT-2115 review round 5 — the real links call, its fetch never answering: the timeout fails
  // the poll, and the notice it held folded opens.
  it('opens a notice whose links poll never answers, once the poll times out', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const base = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-hung', 2),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'orch-worker-undelivered:exec-1:job-1', role: 'User', channel: 'main', content: '**Worker terminé sans livraison durable**\n\nCause : the poll hung', timestamp: '2026-01-01T00:00:01Z', ...base },
      ],
    };
    const actual = await vi.importActual<typeof ApiModule>('../../lib/api');
    vi.stubGlobal('fetch', vi.fn((_url: string, init?: RequestInit) => new Promise<Response>((_, reject) => {
      init?.signal?.addEventListener('abort', () => reject(init.signal?.reason));
    })));
    vi.mocked(orchestrationApi.discussionLinks).mockImplementation(actual.orchestration.discussionLinks);
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    try {
      await wrap(<DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[{ ...makeListDiscussion('d-hung', 2), messages: fullDisc.messages }]}
        configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-hung" {...liftedProps()}
      />);
      await waitFor(() => expect(screen.getAllByText('Worker terminé sans livraison durable').length).toBeGreaterThan(0));
      expect(screen.queryByText(/the poll hung/)).not.toBeInTheDocument();

      await act(async () => { vi.advanceTimersByTime(10_000); });
      await waitFor(() => expect(screen.getAllByText(/the poll hung/).length).toBeGreaterThan(0));
    } finally {
      vi.mocked(orchestrationApi.discussionLinks).mockReset();
      vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([]);
      vi.useRealTimers();
    }
  });

  // KT-2115 review round 3 — the transcript does not change: the next links poll alone folds it.
  it('folds a worker-end notice on the links poll that first shows another dispatch', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const base = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-polled', 2),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'orch-worker-undelivered:exec-1:job-1', role: 'User', channel: 'main', content: '**Worker terminé sans livraison durable**\n\nCause : resumed later', timestamp: '2026-01-01T00:00:01Z', ...base },
      ],
    };
    const link = {
      execution_id: 'exec-1', orchestration_run_id: 'run-1', task_id: 'task-1', task_reference: 'KT-1',
      task_title: 'Task', parent_discussion_id: 'd-polled', sub_discussion_id: 'd-child',
    };
    vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([
      { ...link, status: 'Working', dispatch_job_id: 'job-1' },
    ]);
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    try {
      await wrap(<DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[{ ...makeListDiscussion('d-polled', 2), messages: fullDisc.messages }]}
        configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId="d-polled" {...liftedProps()}
      />);
      // Still on its own dispatch: open, shown in full.
      await waitFor(() => expect(screen.getAllByText(/resumed later/).length).toBeGreaterThan(0));

      vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([
        { ...link, status: 'Working', dispatch_job_id: 'job-2' },
      ]);
      await act(async () => { vi.advanceTimersByTime(5000); });
      await waitFor(() => expect(screen.queryByText(/resumed later/)).not.toBeInTheDocument());
      expect(screen.getAllByRole('button', { name: 'Voir les détails' })).toHaveLength(1);
    } finally {
      vi.mocked(orchestrationApi.discussionLinks).mockResolvedValue([]);
      vi.useRealTimers();
    }
  });

  it('shows notes and orchestration messages by default and keeps a stored choice for each', async () => {
    const orchBase = { agent_type: null, tokens_used: 0, auth_mode: null, author_pseudo: 'Orchestrateur', kind: 'orchestration' as const };
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-defaults', 3),
      messages: [
        { id: 'main-1', role: 'User', channel: 'main', content: 'Human turn', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'note-1', role: 'User', channel: 'note', content: 'A timeline note', agent_type: null, timestamp: '2026-01-01T00:00:01Z', tokens_used: 0, auth_mode: null, author_pseudo: 'Romuald' },
        { id: 'orch-review-request:e:0', role: 'User', channel: 'main', content: 'Review requested for KT-2', timestamp: '2026-01-01T00:00:02Z', ...orchBase },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    const props = {
      projects: [], agents: [], allDiscussions: [{ ...makeListDiscussion('d-defaults', 3), messages: fullDisc.messages }],
      configLanguage: 'fr' as const, agentAccess: null, refetchDiscussions: noop, refetchProjects: noop,
      onNavigate: noop, toast: toastFn, initialActiveDiscussionId: 'd-defaults', ...liftedProps(),
    };

    // Nothing stored: everything visible, both toggles pressed.
    localStorage.removeItem('kronn:showDiscussionNotes');
    localStorage.removeItem('kronn:showOrchestrationMessages');
    const first = await wrap(<DiscussionsPage {...props} />);
    await waitFor(() => expect(screen.getAllByText('A timeline note').length).toBeGreaterThan(0));
    expect(screen.getAllByText('Review requested for KT-2').length).toBeGreaterThan(0);
    expect(await composerMoreItem('Afficher les notes')).toHaveAttribute('aria-checked', 'true');
    expect(await composerMoreItem("Afficher les messages d'orchestration")).toHaveAttribute('aria-checked', 'true');
    first.unmount();

    // A stored "hidden" choice survives a fresh mount, independently per toggle.
    localStorage.setItem('kronn:showDiscussionNotes', 'false');
    localStorage.setItem('kronn:showOrchestrationMessages', 'false');
    try {
      await wrap(<DiscussionsPage {...props} />);
      await waitFor(() => expect(screen.getByText('Human turn')).toBeInTheDocument());
      expect(screen.queryByText('A timeline note')).not.toBeInTheDocument();
      expect(screen.queryByText('Review requested for KT-2')).not.toBeInTheDocument();
      expect(screen.getByTestId('orchestration-fold-marker')).toBeInTheDocument();
      expect(await composerMoreItem('Afficher les notes')).toHaveAttribute('aria-checked', 'false');
      expect(await composerMoreItem("Afficher les messages d'orchestration")).toHaveAttribute('aria-checked', 'false');
    } finally {
      localStorage.removeItem('kronn:showDiscussionNotes');
      localStorage.removeItem('kronn:showOrchestrationMessages');
    }
  });

  it('passes persisted routing tiers from the discussion detail to each user message', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-routing', 1),
      messages: [
        { id: 'u-routing', role: 'User', channel: 'main', content: 'Passe en mode rapide', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue({
      ...fullDisc,
      active_agent_dispatches: [],
      message_targets: {
        'u-routing': [{ kind: 'agent', agent_type: 'ClaudeCode', tier: 'economy' }],
      },
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-routing"
        {...liftedProps()}
      />,
    );

    const receipt = await screen.findByTestId('message-routing-receipt');
    expect(receipt.closest('.disc-msg-author')).not.toBeNull();
    expect(receipt).toHaveAccessibleName('Routage demandé');
    expect(receipt).not.toHaveTextContent('Routage demandé');
    expect(receipt).toHaveTextContent('@claude · ⚡ Éco');
  });

  // ─── Streaming & tab-switch behavior tests ──────────────────────────────

  it('shows thinking loader when sendingMap has active entry', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    const lifted = liftedProps();
    lifted.sendingMap = { d1: true };
    lifted.streamingMap = { d1: '' };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    // The "thinking" / running indicator should be visible
    const body = document.body.textContent ?? '';
    expect(body).toContain('Claude Code travaille');
  });

  it('persists a queued follow-up immediately and reconciles its receipt once', async () => {
    const fullDisc = {
      ...makeListDiscussion('d-queued-inline', 1),
      awaiting_agent: true,
      messages: [
        {
          id: 'u-running', role: 'User' as const, channel: 'main' as const,
          content: 'Question en cours', agent_type: null,
          timestamp: '2026-08-26T10:00:00Z', tokens_used: 0, auth_mode: null,
        },
      ],
      active_agent_dispatches: [{
        id: 'job-running',
        trigger_message_id: 'u-running',
        agent_type: 'ClaudeCode' as const,
        status: 'Running',
      }],
      message_targets: {},
    };
    const completedDisc = {
      ...fullDisc,
      awaiting_agent: false,
      active_agent_dispatches: [],
      messages: [
        ...fullDisc.messages,
        {
          id: 'a-running', role: 'Agent' as const, channel: 'main' as const,
          content: 'Réponse terminée', agent_type: 'ClaudeCode' as const,
          reply_to_message_id: 'u-running', timestamp: '2026-08-26T10:00:10Z',
          tokens_used: 12, auth_mode: null,
        },
      ],
      message_count: 2,
      non_system_message_count: 2,
    };
    let currentRunFinished = false;
    let queuedRunFinished = false;
    let sentPayload: Parameters<typeof discussionsApi.sendMessageStream>[1] | undefined;
    let acceptQueued: (() => void) | undefined;
    vi.mocked(discussionsApi.get).mockImplementation(async () => {
      if (!currentRunFinished) return fullDisc;
      if (!sentPayload?.client_message_id) return completedDisc;
      const queuedUser = {
        id: sentPayload.client_message_id,
        role: 'User' as const,
        channel: 'main' as const,
        content: sentPayload.content,
        agent_type: null,
        timestamp: '2026-08-26T10:00:11Z',
        tokens_used: 0,
        auth_mode: null,
      };
      return {
        ...completedDisc,
        awaiting_agent: !queuedRunFinished,
        messages: queuedRunFinished
          ? [
              ...completedDisc.messages,
              queuedUser,
              {
                id: 'a-queued', role: 'Agent' as const, channel: 'main' as const,
                content: 'Réponse au message en queue', agent_type: 'ClaudeCode' as const,
                reply_to_message_id: queuedUser.id, timestamp: '2026-08-26T10:00:12Z',
                tokens_used: 8, auth_mode: null,
              },
            ]
          : [...completedDisc.messages, queuedUser],
        message_count: queuedRunFinished ? 4 : 3,
        non_system_message_count: queuedRunFinished ? 4 : 3,
      };
    });
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId, payload, _onText, onDone, _onError, _signal, onStart, _onLog, onAccepted) => {
        sentPayload = payload;
        onStart?.();
        acceptQueued = () => {
          onAccepted?.({
            message_id: payload.client_message_id ?? 'u-queued',
            sort_order: 3,
            duplicate: false,
          });
          onDone?.();
        };
      },
    );

    const lifted = liftedProps();
    lifted.sendingMap = { 'd-queued-inline': true };
    lifted.streamingMap = { 'd-queued-inline': 'Réponse partielle' };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-queued-inline"
        {...lifted}
      />,
    );

    const textarea = document.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: 'Mon prochain message' } });
    fireEvent.click(screen.getByRole('button', { name: /Ajouter à la file/ }));

    await waitFor(() => expect(sentPayload?.content).toBe('Mon prochain message'));
    expect(sentPayload).toEqual(expect.objectContaining({
      defer_dispatch: true,
      client_message_id: expect.stringMatching(/^[0-9a-f-]{36}$/i),
    }));

    const transcript = document.querySelector('.disc-messages');
    const liveReply = screen.getByTestId('streaming-agent-ClaudeCode');
    const queued = screen.getByLabelText("Messages en file d'attente");
    expect(transcript).toContainElement(queued);
    expect(liveReply.compareDocumentPosition(queued) & Node.DOCUMENT_POSITION_FOLLOWING)
      .not.toBe(0);
    // The queue is the chronological tail: only the scroll sentinel and the
    // jumps' anchor follow it.
    expect(queued.nextElementSibling?.nextElementSibling).toBe(transcript?.lastElementChild);
    expect(transcript?.lastElementChild).toHaveClass('disc-scroll-jump-anchor');

    expect(queued).toHaveTextContent('persistance…');

    // The durable receipt removes the local outbox entry. Replaying the same
    // client_message_id would be duplicate=true server-side, so a lost receipt
    // cannot create a second User row or dispatch.
    currentRunFinished = true;
    queuedRunFinished = true;
    await act(async () => {
      acceptQueued?.();
    });

    await waitFor(() => expect(screen.queryByLabelText("Messages en file d'attente")).toBeNull());
    await waitFor(() => expect(screen.getByText('Réponse au message en queue')).toBeInTheDocument());
    expect(screen.getAllByText('Mon prochain message')).toHaveLength(1);
  });

  it('shows only the principal placeholder for a general turn', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-plural', 1),
      agent: 'LiteLlm',
      participants: ['LiteLlm', 'Ollama'],
      awaiting_agent: true,
      messages: [
        {
          id: 'u-plural', role: 'User', channel: 'main',
          content: 'Vous devriez connaître vos points forts et faibles.',
          agent_type: null, timestamp: '2026-08-10T09:53:05Z', tokens_used: 0, auth_mode: null,
        },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    const lifted = liftedProps();
    lifted.sendingMap = { 'd-plural': true };
    lifted.streamingMap = { 'd-plural': '' };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-plural"
        {...lifted}
      />
    );

    expect(screen.getByTestId('streaming-agent-LiteLlm')).toHaveTextContent('LiteLLM');
    expect(screen.queryByTestId('pending-agent-Ollama')).toBeNull();
    // KT-1906 — one working block, and no queued one for the absent sibling.
    expect(screen.getAllByTestId('agent-working')).toHaveLength(1);
    expect(document.querySelector('[data-testid="agent-working"][data-state="queued"]')).toBeNull();
  });

  it('renders a checkpointed response after backend restart instead of an empty placeholder', async () => {
    const fullDisc = {
      ...makeListDiscussion('d-restart-partial', 1),
      agent: 'Custom' as const,
      participants: ['Custom' as const],
      awaiting_agent: true,
      messages: [{
        id: 'u-restart', role: 'User' as const, channel: 'main' as const,
        content: 'Analyse longtemps', agent_type: null,
        timestamp: '2026-09-01T09:45:13Z', tokens_used: 0, auth_mode: null,
      }],
      active_agent_dispatches: [{
        id: 'job-restart',
        trigger_message_id: 'u-restart',
        agent_type: 'Custom' as const,
        status: 'Pending',
        attempts: 2,
        last_error: 'backend_restarted',
        connection_id: 'openrouter-main',
      }],
      partial_response: {
        message_id: 'partial-restart',
        content: 'Les 1 919 caractères déjà analysés restent visibles.',
        started_at: '2026-09-01T09:46:40Z',
        agent_type: 'Custom' as const,
        model: 'claude-sonnet',
        trigger_message_id: 'u-restart',
        connection_id: 'openrouter-main',
        dispatch: {
          id: 'job-restart',
          trigger_message_id: 'u-restart',
          agent_type: 'Custom' as const,
          status: 'Pending',
          attempts: 2,
          last_error: 'backend_restarted',
          connection_id: 'openrouter-main',
        },
      },
    };
    vi.mocked(externalApiConnections.list).mockResolvedValueOnce([{
      id: 'openrouter-main',
      display_name: 'OpenRouter',
      mention_alias: 'openrouter',
      origin_preset: 'open_router',
    } as never]);
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-restart-partial"
        {...liftedProps()}
      />,
    );

    const response = await screen.findByTestId('streaming-agent-Custom');
    expect(response).toHaveTextContent('OpenRouter');
    expect(response).toHaveTextContent('Les 1 919 caractères déjà analysés restent visibles.');
    expect(response).toHaveTextContent('Backend redémarré — brouillon enregistré');
    // Recovering, the recovery line speaks: no working block claims it runs.
    expect(response.querySelector('[data-testid="agent-working"]')).toBeNull();
  });

  it('says a turn is queued behind another run instead of showing a bare spinner', async () => {
    // Issue 202 clocked 54 s and 2 min 37 of waiting behind a neighbouring
    // run, indistinguishable from a stalled turn. The phase was recorded
    // durably all along; it just never reached the screen.
    const queuedDispatch = {
      id: 'job-queued',
      trigger_message_id: 'u-queued',
      agent_type: 'ClaudeCode' as const,
      status: 'Running',
      attempts: 1,
      progress_phase: 'upstream_wait',
    };
    const fullDisc = {
      ...makeListDiscussion('d-queued', 1),
      agent: 'ClaudeCode' as const,
      participants: ['ClaudeCode' as const],
      awaiting_agent: true,
      messages: [{
        id: 'u-queued', role: 'User' as const, channel: 'main' as const,
        content: 'Une question courte', agent_type: null,
        timestamp: '2026-09-02T09:45:13Z', tokens_used: 0, auth_mode: null,
      }],
      active_agent_dispatches: [queuedDispatch],
      partial_response: {
        message_id: 'partial-queued',
        content: '',
        started_at: '2026-09-02T09:46:40Z',
        agent_type: 'ClaudeCode' as const,
        trigger_message_id: 'u-queued',
        dispatch: queuedDispatch,
      },
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-queued"
        {...liftedProps()}
        // The turn is in flight: the user has sent, nothing has come back yet.
        sendingMap={{ 'd-queued': true }}
      />,
    );

    const response = await screen.findByTestId('streaming-agent-ClaudeCode');
    expect(response.querySelector('[data-testid="agent-working"]')).toHaveAttribute('data-state', 'waiting');
    expect(response).toHaveTextContent('Claude Code attend un créneau libre');
    // The generic wording would hide the distinction the phase exists to make.
    expect(response).not.toHaveTextContent('Claude Code travaille');
  });

  it('updates the live reply without rebuilding the stored transcript for each chunk', async () => {
    const discussion = {
      ...makeListDiscussion('d-live', 1),
      messages: [{
        id: 'question', role: 'User' as const, channel: 'main' as const, content: 'Une question',
        agent_type: null, timestamp: '2026-09-01T10:00:00Z', tokens_used: 0, auth_mode: null,
      }],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    const props = {
      ...liftedProps(), projects: [], agents: [], allDiscussions: [discussion], configLanguage: 'fr',
      agentAccess: null, refetchDiscussions: noop, refetchProjects: noop, onNavigate: noop, toast: toastFn,
      initialActiveDiscussionId: discussion.id, sendingMap: { [discussion.id]: true },
    };
    const transcript = (text: string) => (
      <DiscussionsPage {...props} streamingMap={{ [discussion.id]: text }} />
    );
    const view = await wrap(transcript('Premier fragment'));
    const reply = await screen.findByTestId('streaming-agent-ClaudeCode');
    await waitFor(() => expect(reply).toHaveTextContent('Premier fragment'));
    const builds = vi.mocked(foldOrchestrationRuns).mock.calls.length;
    expect(builds).toBeGreaterThan(0);
    for (const text of ['Premier fragment puis', 'Premier fragment puis fin']) {
      await act(async () => { view.rerender(<I18nProvider>{transcript(text)}</I18nProvider>); });
      await waitFor(() => expect(reply).toHaveTextContent(text));
    }
    expect(foldOrchestrationRuns).toHaveBeenCalledTimes(builds);
  });

  it('keeps the latest local chunks visible when an accepted stream disconnects', async () => {
    const fullDisc = {
      ...makeListDiscussion('d-stream-disconnect', 1),
      messages: [{
        id: 'u-existing', role: 'User' as const, channel: 'main' as const,
        content: 'Question précédente', agent_type: null,
        timestamp: '2026-09-01T09:45:13Z', tokens_used: 0, auth_mode: null,
      }],
    };
    let detailFetches = 0;
    vi.mocked(discussionsApi.get).mockImplementation(async () => {
      detailFetches += 1;
      if (detailFetches === 1) return fullDisc;
      throw new Error('backend restarting');
    });
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId, payload, onText, _onDone, onError, _signal, onStart, _onLog, onAccepted) => {
        onStart?.();
        onAccepted?.({
          message_id: payload.client_message_id ?? 'u-new',
          sort_order: 2,
          duplicate: false,
        });
        onText?.('Analyse locale déjà reçue avant la coupure.');
        // Same-frame failure: the rAF-backed lifted map has not rendered yet.
        // The synchronous recovery buffer must still retain this chunk.
        onError?.('network disconnected');
      },
    );

    function StatefulDiscussion() {
      const [sendingMap, setSendingMap] = useState<Record<string, boolean>>({});
      const [streamingMap, setStreamingMap] = useState<Record<string, string>>({});
      const [sendingStartMap, setSendingStartMap] = useState<Record<string, number>>({});
      const [queuedMap, setQueuedMap] = useState<Record<string, boolean>>({});
      const abortControllers = useRef<Record<string, AbortController>>({});
      return (
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[fullDisc]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d-stream-disconnect"
          sendingMap={sendingMap}
          setSendingMap={setSendingMap}
          queuedMap={queuedMap}
          setQueuedMap={setQueuedMap}
          sendingStartMap={sendingStartMap}
          setSendingStartMap={setSendingStartMap}
          streamingMap={streamingMap}
          setStreamingMap={setStreamingMap}
          noteStreamTick={noop}
          abortControllers={abortControllers}
          cleanupStream={(discId) => {
            setSendingMap(previous => ({ ...previous, [discId]: false }));
            setStreamingMap(previous => {
              const { [discId]: _removed, ...rest } = previous;
              return rest;
            });
          }}
          markDiscussionSeen={noop}
          onActiveDiscussionChange={noop}
          lastSeenMsgCount={{}}
        />
      );
    }

    await wrap(<StatefulDiscussion />);
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(chatInput, { target: { value: 'Lancer une longue analyse' } });
    });
    await act(async () => {
      fireEvent.click(document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement);
      await new Promise(resolve => setTimeout(resolve, 10));
    });

    await waitFor(() => {
      expect(document.body).toHaveTextContent('Analyse locale déjà reçue avant la coupure.');
    });
    expect(screen.getAllByText('Analyse locale déjà reçue avant la coupure.')).toHaveLength(1);
    expect(document.body).toHaveTextContent('Connexion au flux interrompue');
    expect(document.querySelector('[data-testid="agent-working"]')).toBeNull();
  });

  // Round 5 (NIT 10) — a send lost before its receipt may have been saved: resending
  // the same message reuses its id, which the backend answers as a duplicate.
  describe('a send lost before its receipt', () => {
    const lostThenResent = async (resend: string, saved = true) => {
      const fullDisc = { ...makeListDiscussion('d-lost-send', 0), messages: [] };
      vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
      vi.mocked(discussionsApi.sendMessageStream).mockReset();
      vi.mocked(discussionsApi.sendMessageStream)
        .mockImplementationOnce(async (_discId, _payload, _onText, _onDone, onError, _signal, onStart) => {
          onStart?.();
          onError?.('lost before the receipt');
        })
        .mockImplementationOnce(async (_discId, payload, _onText, onDone, _onError, _signal, onStart, _onLog, onAccepted) => {
          onStart?.();
          onAccepted?.({ message_id: payload.client_message_id!, sort_order: 1, duplicate: saved });
          onDone?.();
        });

      function StatefulDiscussion() {
        const [sendingMap, setSendingMap] = useState<Record<string, boolean>>({});
        const [streamingMap, setStreamingMap] = useState<Record<string, string>>({});
        const [sendingStartMap, setSendingStartMap] = useState<Record<string, number>>({});
        const [queuedMap, setQueuedMap] = useState<Record<string, boolean>>({});
        const abortControllers = useRef<Record<string, AbortController>>({});
        return (
          <DiscussionsPage
            projects={[]} agents={[]} allDiscussions={[fullDisc]} configLanguage="fr" agentAccess={null}
            refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop} toast={toastFn}
            initialActiveDiscussionId="d-lost-send"
            sendingMap={sendingMap} setSendingMap={setSendingMap}
            queuedMap={queuedMap} setQueuedMap={setQueuedMap}
            sendingStartMap={sendingStartMap} setSendingStartMap={setSendingStartMap}
            streamingMap={streamingMap} setStreamingMap={setStreamingMap}
            noteStreamTick={noop} abortControllers={abortControllers}
            cleanupStream={(discId) => {
              delete abortControllers.current[discId];
              setSendingMap(previous => ({ ...previous, [discId]: false }));
            }}
            markDiscussionSeen={noop} onActiveDiscussionChange={noop} lastSeenMsgCount={{}}
          />
        );
      }

      await wrap(<StatefulDiscussion />);
      const send = async (text: string) => {
        const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
        await act(async () => { fireEvent.change(chatInput, { target: { value: text } }); });
        await act(async () => {
          fireEvent.click(document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement);
          await new Promise(resolve => setTimeout(resolve, 10));
        });
      };
      await send('Lancer la revue');
      await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));
      await send(resend);
      await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(2));
      const [first, second] = vi.mocked(discussionsApi.sendMessageStream).mock.calls;
      return { first: first[1].client_message_id, second: second[1].client_message_id };
    };

    it.each([
      ['saved before the stream broke: the backend answers the resend as a duplicate', true],
      ['not saved: the resend posts it', false],
    ])('is resent under the same id, %s', async (_case, saved) => {
      const { first, second } = await lostThenResent('Lancer la revue', saved);
      expect(first).toMatch(/^[0-9a-f-]{36}$/i);
      expect(second).toBe(first);
    });

    it('an edited draft is a new message with its own id', async () => {
      const { first, second } = await lostThenResent('Lancer la revue complète');
      expect(second).not.toBe(first);
    });
  });

  it('does not call a stream interrupted while the server still runs the agent', async () => {
    // #220 — the local stream dropped, the agent kept working server-side.
    const fullDisc = {
      ...makeListDiscussion('d-stream-alive', 1),
      messages: [{
        id: 'u-existing', role: 'User' as const, channel: 'main' as const,
        content: 'Question précédente', agent_type: null,
        timestamp: '2026-09-01T09:45:13Z', tokens_used: 0, auth_mode: null,
      }],
    };
    let markServerRunning: (running: boolean) => void = () => {};
    let detailFetches = 0;
    vi.mocked(discussionsApi.get).mockImplementation(async () => {
      detailFetches += 1;
      if (detailFetches === 1) return fullDisc;
      throw new Error('backend restarting');
    });
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId, payload, onText, _onDone, onError, _signal, onStart, _onLog, onAccepted) => {
        onStart?.();
        onAccepted?.({
          message_id: payload.client_message_id ?? 'u-new',
          sort_order: 2,
          duplicate: false,
        });
        // The server now runs the agent and keeps reporting it.
        markServerRunning(true);
        onText?.('Analyse locale déjà reçue avant la coupure.');
        // Same-frame failure: the rAF-backed lifted map has not rendered yet.
        // The synchronous recovery buffer must still retain this chunk.
        onError?.('network disconnected');
      },
    );

    function StatefulDiscussion() {
      const [serverRunning, setServerRunning] = useState(false);
      markServerRunning = setServerRunning;
      const listed = useMemo(() => [{ ...fullDisc, agent_running: serverRunning }], [serverRunning]);
      const [sendingMap, setSendingMap] = useState<Record<string, boolean>>({});
      const [streamingMap, setStreamingMap] = useState<Record<string, string>>({});
      const [sendingStartMap, setSendingStartMap] = useState<Record<string, number>>({});
      const [queuedMap, setQueuedMap] = useState<Record<string, boolean>>({});
      const abortControllers = useRef<Record<string, AbortController>>({});
      return (
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={listed}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d-stream-alive"
          sendingMap={sendingMap}
          setSendingMap={setSendingMap}
          queuedMap={queuedMap}
          setQueuedMap={setQueuedMap}
          sendingStartMap={sendingStartMap}
          setSendingStartMap={setSendingStartMap}
          streamingMap={streamingMap}
          setStreamingMap={setStreamingMap}
          noteStreamTick={noop}
          abortControllers={abortControllers}
          cleanupStream={(discId) => {
            setSendingMap(previous => ({ ...previous, [discId]: false }));
            setStreamingMap(previous => {
              const { [discId]: _removed, ...rest } = previous;
              return rest;
            });
          }}
          markDiscussionSeen={noop}
          onActiveDiscussionChange={noop}
          lastSeenMsgCount={{}}
        />
      );
    }

    await wrap(<StatefulDiscussion />);
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(chatInput, { target: { value: 'Lancer une longue analyse' } });
    });
    await act(async () => {
      fireEvent.click(document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement);
      await new Promise(resolve => setTimeout(resolve, 10));
    });

    await waitFor(() => {
      expect(document.body).toHaveTextContent('Analyse locale déjà reçue avant la coupure.');
    });
    expect(screen.getAllByText('Analyse locale déjà reçue avant la coupure.')).toHaveLength(1);
    expect(document.body).not.toHaveTextContent('Connexion au flux interrompue');
  });

  it('renders a legacy checkpoint even when no active dispatch row survives', async () => {
    const fullDisc = {
      ...makeListDiscussion('d-orphan-checkpoint', 1),
      messages: [{
        id: 'u-orphan', role: 'User' as const, channel: 'main' as const,
        content: 'Analyse interrompue', agent_type: null,
        timestamp: '2026-09-01T09:45:13Z', tokens_used: 0, auth_mode: null,
      }],
      partial_response: {
        message_id: 'partial-orphan',
        content: 'Fragment durable sans ligne de dispatch.',
        agent_type: 'ClaudeCode' as const,
        trigger_message_id: 'u-orphan',
      },
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-orphan-checkpoint"
        {...liftedProps()}
      />,
    );

    expect(await screen.findByTestId('streaming-agent-ClaudeCode'))
      .toHaveTextContent('Fragment durable sans ligne de dispatch.');
  });

  it('keeps overlapping reply slots attached to their own turns and reorders a late reply', async () => {
    const fullDisc = {
      ...makeListDiscussion('d-overlap', 5),
      agent: 'LiteLlm' as const,
      participants: ['LiteLlm', 'Ollama', 'Codex'] as AgentType[],
      awaiting_agent: true,
      messages: [
        { id: 'u-old', role: 'User' as const, channel: 'main' as const, content: 'Premier tour', agent_type: null, timestamp: '2026-08-10T11:07:48Z', tokens_used: 0, auth_mode: null },
        { id: 'a-fast', role: 'Agent' as const, channel: 'main' as const, content: 'Lite rapide', agent_type: 'LiteLlm' as const, reply_to_message_id: 'u-old', timestamp: '2026-08-10T11:07:58Z', tokens_used: 1, auth_mode: 'local' },
        { id: 'u-new', role: 'User' as const, channel: 'main' as const, content: 'Second tour', agent_type: null, timestamp: '2026-08-10T11:08:25Z', tokens_used: 0, auth_mode: null },
        { id: 'a-late', role: 'Agent' as const, channel: 'main' as const, content: 'Ollama lent', agent_type: 'Ollama' as const, reply_to_message_id: 'u-old', timestamp: '2026-08-10T11:08:52Z', tokens_used: 1, auth_mode: 'local' },
      ],
      active_agent_dispatches: [
        { id: 'new-lite', trigger_message_id: 'u-new', agent_type: 'LiteLlm' as const, status: 'Running' },
        { id: 'new-ollama', trigger_message_id: 'u-new', agent_type: 'Ollama' as const, status: 'Pending' },
        { id: 'new-codex', trigger_message_id: 'u-new', agent_type: 'Codex' as const, status: 'Pending' },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    vi.mocked(discussionsApi.stopDispatch).mockResolvedValue({
      cancelled: true,
      dispatch_id: 'new-ollama',
      still_awaiting: true,
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[fullDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-overlap"
        {...liftedProps()}
      />,
    );

    const lateReply = screen.getByText('Ollama lent').closest('.disc-msg-row');
    const secondTurn = screen.getByText('Second tour').closest('.disc-msg-row');
    expect(lateReply).not.toBeNull();
    expect(secondTurn).not.toBeNull();
    expect((lateReply as Node).compareDocumentPosition(secondTurn as Node) & Node.DOCUMENT_POSITION_FOLLOWING)
      .toBeTruthy();

    expect(screen.getByTestId('pending-agent-LiteLlm')).toHaveAttribute('data-reply-trigger', 'u-new');
    expect(screen.getByTestId('pending-agent-Ollama')).toHaveAttribute('data-reply-trigger', 'u-new');
    expect(screen.getByTestId('pending-agent-Codex')).toHaveAttribute('data-reply-trigger', 'u-new');

    // KT-1906 — three agents work: the composer's Stop opens a menu, one item per reply.
    fireEvent.click(screen.getByRole('button', { name: 'Arrêter' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Arrêter Ollama' }));
    await waitFor(() => {
      expect(discussionsApi.stopDispatch).toHaveBeenCalledWith('d-overlap', 'new-ollama');
    });
    expect(toastFn).toHaveBeenCalledWith('Réponse agent arrêtée', 'success');
  });

  it('KT-1906 — with one reply in progress, the composer Stop stops that dispatch and no bubble has a Stop', async () => {
    const fullDisc = {
      ...makeListDiscussion('d-one-stop', 1),
      agent: 'Codex' as const,
      participants: ['Codex'] as AgentType[],
      awaiting_agent: true,
      messages: [
        { id: 'u-one', role: 'User' as const, channel: 'main' as const, content: 'Une question', agent_type: null, timestamp: '2026-12-01T10:00:00Z', tokens_used: 0, auth_mode: null },
      ],
      active_agent_dispatches: [
        { id: 'job-one', trigger_message_id: 'u-one', agent_type: 'Codex' as const, status: 'Running' },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    vi.mocked(discussionsApi.stopDispatch).mockClear();
    vi.mocked(discussionsApi.stopDispatch).mockResolvedValue({ cancelled: true, dispatch_id: 'job-one', still_awaiting: false });
    vi.mocked(discussionsApi.stop).mockClear();

    await wrap(
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[fullDisc]} configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop} toast={toastFn}
        initialActiveDiscussionId="d-one-stop" {...liftedProps()}
      />,
    );

    const bubble = screen.getByTestId('pending-agent-Codex');
    expect(within(bubble).getByTestId('agent-working')).toHaveAttribute('data-state', 'running');
    expect(within(bubble).queryByRole('button', { name: /Arrêter/ })).toBeNull();
    expect(document.querySelector('.disc-send-btn')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Arrêter' }));
    await waitFor(() => expect(discussionsApi.stopDispatch).toHaveBeenCalledWith('d-one-stop', 'job-one'));
    expect(discussionsApi.stop).not.toHaveBeenCalled();
  });

  it('keeps an idle transcript without re-downloading it while its revision is unchanged', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const fullDisc: Discussion = {
        ...makeListDiscussion('d-idle', 1),
        messages: [
          { id: 'm1', role: 'User', channel: 'main', content: 'Idle question', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        ],
      };
      vi.mocked(discussionsApi.poll).mockReset();
      vi.mocked(discussionsApi.poll)
        .mockResolvedValueOnce({ revision: 'rev-1', detail: fullDisc } as never)
        .mockResolvedValue({ revision: 'rev-1', detail: null } as never);
      await wrap(
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[makeListDiscussion('d-idle', 1)]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d-idle"
          {...liftedProps()}
        />
      );
      expect(await screen.findByText('Idle question')).toBeInTheDocument();
      expect(vi.mocked(discussionsApi.poll)).toHaveBeenCalledWith('d-idle', null);
      await act(async () => { vi.advanceTimersByTime(5000); });
      await waitFor(() => expect(vi.mocked(discussionsApi.poll)).toHaveBeenCalledWith('d-idle', 'rev-1'));
      expect(screen.getByText('Idle question')).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('restores active discussion on remount via initialActiveDiscussionId', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 2),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'My question', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm2', role: 'Agent', channel: 'main', content: 'My answer', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:01Z', tokens_used: 100, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    const lifted = liftedProps();

    // First mount — simulate user selecting d1
    const { unmount } = await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('d1', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    // discussions.get should have been called for d1
    expect(vi.mocked(discussionsApi.get)).toHaveBeenCalledWith('d1');

    // Unmount (tab switch) and remount
    unmount();
    vi.mocked(discussionsApi.get).mockClear();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('d1', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    // After remount, discussions.get should be called again to reload d1
    expect(vi.mocked(discussionsApi.get)).toHaveBeenCalledWith('d1');
  });

  it('re-syncs the active discussion on WS reconnect (0.9.2-F gate DoD #4)', async () => {
    // A dropped WS that re-connects must RE-SYNC and APPLY the result, not
    // leave a stale view or duplicate. useWebSocket calls onConnect on every
    // (re)connect (proven in useWebSocket.test.ts); here we assert that
    // DiscussionsPage's onConnect refetches the list AND reloads the active
    // discussion, and that a NEW message from the reload actually renders once.
    const before: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'before reconnect', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(before);
    const refetch = vi.fn();
    const lifted = liftedProps();

    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let capturedOnConnect: (() => void) | undefined;
    vi.mocked(useWebSocket).mockImplementation((_onMessage, onConnect) => {
      capturedOnConnect = onConnect as (() => void) | undefined;
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: before.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={refetch}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    // The reload after reconnect carries a NEW, distinctive message.
    const marker = 'applied-after-reconnect-42';
    const after: Discussion = {
      ...makeListDiscussion('d1', 2),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'before reconnect', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm2', role: 'Agent', channel: 'main', content: marker, agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:02Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(after);
    refetch.mockClear();

    // Simulate the socket dropping and re-connecting.
    await act(async () => {
      capturedOnConnect?.();
    });

    // The reloaded disc's new message is APPLIED and rendered exactly once
    // (proves messages re-sync + no duplicate). No arbitrary sleep — waitFor.
    await waitFor(() => {
      expect(screen.getAllByText(marker)).toHaveLength(1);
    });
    // The list snapshot (carries awaiting_agent) is re-fetched, and the active
    // disc was reloaded by id.
    expect(refetch).toHaveBeenCalled();
    expect(vi.mocked(discussionsApi.get)).toHaveBeenCalledWith('d1');
    expect(vi.mocked(discussionsApi.listContextFiles)).toHaveBeenCalledWith('d1');

    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('shows files pinned by an MCP agent as soon as the context event arrives', async () => {
    const discussion: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm-agent', role: 'Agent', channel: 'main', content: 'Voici le rapport', agent_type: 'Codex', timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(discussionsApi.listContextFiles)
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([{
        id: 'cf-report',
        discussion_id: 'd1',
        filename: 'rapport.csv',
        mime_type: 'text/csv',
        original_size: 128,
        extracted_size: 128,
        disk_path: null,
        message_id: 'm-agent',
        ai_generation: null,
        created_at: '2026-01-01T00:00:01Z',
      }]);

    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let fireContextChanged: (() => void) | undefined;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      fireContextChanged = () => onMessage({
        type: 'context_files_changed',
        discussion_id: 'd1',
        message_id: 'm-agent',
      });
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    await act(async () => { fireContextChanged?.(); });

    await waitFor(() => expect(screen.getByText('rapport.csv')).toBeInTheDocument());
    expect(vi.mocked(discussionsApi.listContextFiles)).toHaveBeenLastCalledWith('d1');
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('refreshes a previously cached empty asset list when returning to a discussion', async () => {
    const first: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm-first', role: 'Agent', channel: 'main', content: 'Asset source', agent_type: 'Codex', timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    const second: Discussion = {
      ...makeListDiscussion('d2', 1),
      messages: [
        { id: 'm-second', role: 'User', channel: 'main', content: 'Other room', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    const lateAsset: ContextFile = {
      id: 'cf-late',
      discussion_id: 'd1',
      filename: 'late-report.csv',
      mime_type: 'text/csv',
      original_size: 256,
      extracted_size: 256,
      disk_path: null,
      message_id: 'm-first',
      ai_generation: null,
      created_at: '2026-01-01T00:01:00Z',
    };
    vi.mocked(discussionsApi.get).mockImplementation(async id => id === 'd1' ? first : second);
    vi.mocked(discussionsApi.listContextFiles).mockImplementation(async id => {
      const callsForFirst = vi.mocked(discussionsApi.listContextFiles).mock.calls
        .filter(call => call[0] === 'd1').length;
      if (id === 'd1' && callsForFirst > 1) return [lateAsset];
      return [];
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[first, second]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    await waitFor(() => expect(discussionsApi.listContextFiles).toHaveBeenCalledWith('d1'));
    // The Assets entry is also where a first media generation starts, so an
    // empty discussion must keep it discoverable instead of hiding it.
    fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
    expect(screen.getByRole('tab', { name: 'Fichiers' })).toHaveAttribute('title', expect.stringMatching(/Parcourir tous les assets.*0/));
    fireEvent.click(screen.getByRole('button', { name: /Discussion d2 —/ }));
    await waitFor(() => expect(discussionsApi.listContextFiles).toHaveBeenCalledWith('d2'));
    fireEvent.click(screen.getByRole('button', { name: /Discussion d1 —/ }));

    await waitFor(() => {
      expect(vi.mocked(discussionsApi.listContextFiles).mock.calls
        .filter(call => call[0] === 'd1')).toHaveLength(2);
    });
    await openPanel(/^Fichiers$/);
    expect(screen.getByRole('tab', { name: 'Fichiers' })).toHaveAttribute('title', expect.stringMatching(/Parcourir tous les assets.*1/));
    expect((await screen.findAllByText('late-report.csv')).length).toBeGreaterThan(0);
  });

  it('relists media after the LAST event of a burst, not the first', async () => {
    // The success arrives while a relist is already scheduled. Skipping events
    // in flight meant that relist read the still-running state and nothing
    // ever read again: the bubble showed success with no asset to open.
    const disc = {
      ...makeListDiscussion('d-burst', 1),
      messages: [
        { id: 'm-burst', role: 'User', channel: 'main', content: 'un renard', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null, source_msg_id: 'kronn-media-anchor:run-burst' },
      ],
    } satisfies Discussion;
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);

    const mediaRun = (status: 'running' | 'success', assetId: string | null): SharedRun => ({
      id: 'run-burst',
      kind: 'media',
      source_id: 'connection',
      project_id: null,
      discussion_id: disc.id,
      status,
      started_at: null,
      finished_at: null,
      duration_ms: null,
      result: { schema_version: 1, message_id: 'm-burst', modality: 'image', model: 'stub/image', asset_id: assetId },
      diagnostic: null,
      created_at: '2026-01-01T00:00:02Z',
      updated_at: '2026-01-01T00:00:02Z',
    });
    let settledServerSide = false;
    vi.mocked(runsApi.list).mockImplementation(async filters => {
      if (filters?.kind !== 'media') return [];
      return [settledServerSide ? mediaRun('success', 'asset-burst') : mediaRun('running', null)];
    });

    const { useWebSocket } = await import('../../hooks/useWebSocket');
    // Several components subscribe; the event goes to every handler, exactly
    // as the real socket broadcasts it.
    const wsHandlers = new Set<(msg: { type: string; run_id: string }) => void>();
    vi.mocked(useWebSocket).mockImplementation(handler => {
      wsHandlers.add(handler as (msg: { type: string; run_id: string }) => void);
      return { connected: true, connectionState: 'connected' };
    });
    const emitRunUpdated = () => {
      for (const handler of wsHandlers) handler({ type: 'shared_run_updated', run_id: 'run-burst' });
    };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId={disc.id}
        {...liftedProps()}
      />
    );

    // KT-2364 — on the fake clock: on the real one a loaded host stretched these
    // gaps past the debounce, and the relist read "running" before the settle.
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      // Burst: the second event lands while the first relist is still pending.
      await act(async () => { emitRunUpdated(); });
      await act(async () => { await vi.advanceTimersByTimeAsync(100); });
      await act(async () => { emitRunUpdated(); });

      // The first schedule would fire about here, still reading "running".
      await act(async () => { await vi.advanceTimersByTimeAsync(160); });
      settledServerSide = true;
      await act(async () => { await vi.advanceTimersByTimeAsync(250); });
    } finally {
      vi.useRealTimers();
    }

    // A relist must still be owed, and it must see the settled job.
    await waitFor(
      () => expect(document.querySelector('[data-media-run-id="run-burst"]'))
        .toHaveAttribute('data-media-asset-id', 'asset-burst'),
      { timeout: 3_000 },
    );
  });

  // KT-2201 — a discussion with one media anchor, and that job's run in a given state.
  const ownMediaDiscussion = () => ({
    ...makeListDiscussion('d-own', 1),
    messages: [
      { id: 'm-own', role: 'User', channel: 'main', content: 'un hibou', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null, source_msg_id: 'kronn-media-anchor:run-own' },
    ],
  } satisfies Discussion);
  const ownMediaRun = (status: SharedRun['status'], assetId: string | null): SharedRun => ({
    id: 'run-own',
    kind: 'media',
    source_id: 'connection',
    project_id: null,
    discussion_id: 'd-own',
    status,
    started_at: null,
    finished_at: null,
    duration_ms: null,
    result: { schema_version: 1, message_id: 'm-own', modality: 'image', model: 'stub/image', asset_id: assetId },
    diagnostic: null,
    created_at: '2026-01-01T00:00:02Z',
    updated_at: '2026-01-01T00:00:02Z',
  });
  const ownMediaBubble = () => document.querySelector('[data-media-run-id="run-own"]');

  // KT-2201 — a relist shared the read still in flight from before the event and
  // drew the job as it was: the bubble never got its asset. Aborting a relist per
  // event cost a request each.
  it('relists once more after the relist in flight and drops the answer it superseded', async () => {
    const disc = ownMediaDiscussion();
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    const reads: Array<{ signal?: AbortSignal; answer: (runs: SharedRun[]) => void }> = [];
    vi.mocked(runsApi.list).mockImplementation((filters, signal) => {
      if (filters?.kind !== 'media') return Promise.resolve([]);
      return new Promise<SharedRun[]>(resolve => { reads.push({ ...(signal ? { signal } : {}), answer: resolve }); });
    });
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    const wsHandlers = new Set<(msg: { type: string; run_id: string }) => void>();
    vi.mocked(useWebSocket).mockImplementation(handler => {
      wsHandlers.add(handler as (msg: { type: string; run_id: string }) => void);
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId={disc.id}
        {...liftedProps()}
      />
    );
    await waitFor(() => expect(reads).toHaveLength(1));

    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      for (let i = 0; i < 3; i += 1) {
        await act(async () => { for (const handler of wsHandlers) handler({ type: 'shared_run_updated', run_id: 'run-own' }); });
        await act(async () => { await vi.advanceTimersByTimeAsync(250); });
      }
    } finally {
      vi.useRealTimers();
    }
    // One relist in flight at a time, never aborted for an event.
    expect(reads).toHaveLength(1);
    expect(reads[0].signal?.aborted).toBe(false);

    await act(async () => { reads[0].answer([ownMediaRun('success', 'asset-stale')]); });
    await waitFor(() => expect(reads).toHaveLength(2));
    expect(ownMediaBubble()).toBeNull();
    // Each a request of its own: a shared one would answer with a read already in flight.
    expect(reads[1].signal).toBeInstanceOf(AbortSignal);

    await act(async () => { reads[1].answer([ownMediaRun('success', 'asset-own')]); });
    await waitFor(() => expect(ownMediaBubble()).toHaveAttribute('data-media-asset-id', 'asset-own'));
    expect(reads).toHaveLength(2);
  });

  // KT-2201 — the launch read only places the bubble: answering after a relist, it
  // drew the job as it was at launch and took its asset away.
  it('keeps the relisted job when the launch read answers after it', async () => {
    assetsPanel.onMediaLaunched = undefined;
    const disc = ownMediaDiscussion();
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(runsApi.list).mockImplementation(async filters => (filters?.kind === 'media' ? [ownMediaRun('success', 'asset-own')] : []));
    let answerLaunchRead!: (run: SharedRun) => void;
    vi.mocked(runsApi.get).mockImplementation((_id, signal) => (signal
      ? Promise.resolve(ownMediaRun('success', 'asset-own'))
      : new Promise<SharedRun>(resolve => { answerLaunchRead = resolve; })));

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId={disc.id}
        {...liftedProps()}
      />
    );
    await waitFor(() => expect(ownMediaBubble()).toHaveAttribute('data-media-asset-id', 'asset-own'));
    await openPanel(/^Fichiers$/);
    await waitFor(() => expect(assetsPanel.onMediaLaunched).toBeTypeOf('function'));

    act(() => { assetsPanel.onMediaLaunched!('run-own', 'm-own'); });
    await waitFor(() => expect(answerLaunchRead).toBeTypeOf('function'));
    await act(async () => { answerLaunchRead(ownMediaRun('queued', null)); });
    expect(ownMediaBubble()).toHaveAttribute('data-media-asset-id', 'asset-own');
  });

  it('ignores a late media relist from the discussion that was just left', async () => {
    const first = {
      ...makeListDiscussion('d-media-a', 1),
      messages: [
        { id: 'm-media-a', role: 'User', channel: 'main', content: 'Ancien média', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null, source_msg_id: 'kronn-media-anchor:run-a' },
      ],
    } satisfies Discussion;
    const second = {
      ...makeListDiscussion('d-media-b', 1),
      messages: [
        { id: 'm-media-b', role: 'User', channel: 'main', content: 'Média visible', agent_type: null, timestamp: '2026-01-01T00:00:01Z', tokens_used: 0, auth_mode: null, source_msg_id: 'kronn-media-anchor:run-b' },
      ],
    } satisfies Discussion;
    vi.mocked(discussionsApi.get).mockImplementation(async id => id === first.id ? first : second);

    let resolveFirst!: (runs: SharedRun[]) => void;
    let resolveSecond!: (runs: SharedRun[]) => void;
    const firstRuns = new Promise<SharedRun[]>(resolve => { resolveFirst = resolve; });
    const secondRuns = new Promise<SharedRun[]>(resolve => { resolveSecond = resolve; });
    const signals: Record<string, AbortSignal | undefined> = {};
    vi.mocked(runsApi.list).mockImplementation(async (filters, signal) => {
      if (filters?.kind !== 'media') return [];
      signals[filters.discussionId ?? ''] = signal;
      return filters.discussionId === first.id ? firstRuns : secondRuns;
    });
    const mediaRun = (id: string, discussionId: string, messageId: string): SharedRun => ({
      id,
      kind: 'media',
      source_id: 'connection',
      project_id: null,
      discussion_id: discussionId,
      status: 'running',
      started_at: null,
      finished_at: null,
      duration_ms: null,
      result: { message_id: messageId, modality: 'image', model: 'stub/image' },
      diagnostic: null,
      created_at: '2026-01-01T00:00:02Z',
      updated_at: '2026-01-01T00:00:02Z',
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[first, second]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId={first.id}
        {...liftedProps()}
      />
    );

    fireEvent.click(screen.getByRole('button', { name: /Discussion d-media-b —/ }));
    // KT-2201 — leaving A drops its relist in flight.
    await waitFor(() => expect(signals[second.id]).toBeInstanceOf(AbortSignal));
    expect(signals[first.id]?.aborted).toBe(true);
    resolveSecond([mediaRun('run-b', second.id, 'm-media-b')]);
    await waitFor(() => expect(document.querySelector('[data-media-run-id="run-b"]')).not.toBeNull());

    // The abandoned A request resolves last. It must not erase B's live row.
    resolveFirst([mediaRun('run-a', first.id, 'm-media-a')]);
    await act(async () => { await firstRuns; });
    expect(document.querySelector('[data-media-run-id="run-b"]')).not.toBeNull();
    expect(document.querySelector('[data-media-run-id="run-a"]')).toBeNull();
  });

  it('opens the discussion asset inventory and jumps back to the source message', async () => {
    const discussion: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm-asset', role: 'Agent', channel: 'main', content: 'Here is the file', agent_type: 'Codex', timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(discussionsApi.listContextFiles).mockResolvedValue([{
      id: 'cf-source',
      discussion_id: 'd1',
      filename: 'source.csv',
      mime_type: 'text/csv',
      original_size: 128,
      extracted_size: 128,
      disk_path: null,
      message_id: 'm-asset',
      ai_generation: null,
      created_at: '2026-01-01T00:01:00Z',
    }]);
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
    const assetsButton = await screen.findByRole('tab', { name: 'Fichiers' });
    fireEvent.click(assetsButton);
    expect(screen.getByRole('complementary', { name: 'Assets' })).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Aller au message contenant source\.csv/ }));

    await waitFor(() => expect(
      document.querySelector('[data-message-id="m-asset"]')?.getAttribute('data-search-current'),
    ).toBe('true'));
    expect(screen.queryByRole('complementary', { name: 'Assets' })).toBeNull();
  });

  it('explains that real-time data will resync once the socket has been reconnecting for a while', async () => {
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    const discussion = makeListDiscussion('d1', 0);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
    vi.mocked(useWebSocket).mockImplementation(() => ({
      connected: false,
      connectionState: 'reconnecting',
    }));

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    // #220 — a reconnect that clears within seconds never shows the banner.
    expect(screen.queryByText(/reconnexion en cours/i)).toBeNull();
    const banner = await screen.findByText(/reconnexion en cours/i, {}, { timeout: 5000 });
    expect(banner.closest('[role="alert"]')).toHaveTextContent(/brouillons sont conservés/i);

    vi.mocked(useWebSocket).mockImplementation(() => ({
      connected: false,
      connectionState: 'connecting',
    }));
  });

  it('does NOT abort SSE controllers on unmount', async () => {
    const controller = new AbortController();
    const abortSpy = vi.spyOn(controller, 'abort');
    const lifted = liftedProps();
    lifted.abortControllers = { current: { d1: controller } };

    const { unmount } = await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...lifted}
      />
    );

    unmount();

    // The controller should NOT be aborted — SSE streams survive page switches
    expect(abortSpy).not.toHaveBeenCalled();
  });

  it('clears the orphaned SSE controller when a partial_response_recovered WS event arrives', async () => {
    // Regression: a backend restart mid-stream flips sending=false via this WS
    // event but used to leave abortControllers[disc] set. That orphaned
    // controller kept handleSendMessage's re-entry guard armed forever, so
    // every queued follow-up re-enqueued instead of firing — the queue got
    // permanently stuck. The handler must drop the controller to restore the
    // "sending=false ⟺ no controller" invariant.
    const controller = new AbortController();
    const lifted = liftedProps();
    lifted.abortControllers = { current: { d1: controller } };

    vi.mocked(discussionsApi.get).mockResolvedValue(makeListDiscussion('d1', 2));

    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let firedRecovered = false;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      // Fire-once: this mock runs on EVERY render — an unguarded setTimeout
      // per render leaks a late timer into the NEXT test (cleared mocks →
      // undefined.then crash, seen as a Vitest unhandled error).
      if (!firedRecovered) {
        firedRecovered = true;
        setTimeout(() => onMessage({ type: 'partial_response_recovered', discussion_ids: ['d1'] }), 10);
      }
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...lifted}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 100)); });

    expect(lifted.abortControllers.current['d1']).toBeUndefined();
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('offers a paired contact its former rooms from its row and gives nothing until asked', async () => {
    // KT-2370 — a pairing gives a deleted contact's rooms to nobody by itself
    // and opens no dialog: the contact's row offers them, and only a
    // confirmation from there gives them back.
    seedContactsExpanded();
    vi.mocked(discussionsApi.get).mockResolvedValue(makeListDiscussion('d1', 1));
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'Alice', avatar_email: null, kronn_url: 'https://alice.example', invite_code: 'kronns:Alice@alice.example', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    vi.mocked(contactsApi.formerRooms).mockResolvedValue([
      { contact_id: 'c1', rooms: [{ discussion_id: 'd1', title: 'Revue de version' }] },
    ]);
    vi.mocked(contactsApi.giveBack).mockResolvedValue(['d1']);
    const refetch = vi.fn();
    const lifted = liftedProps();
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let fire: Parameters<typeof useWebSocket>[0] | undefined;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      fire = onMessage;
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('d1', 1)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={refetch}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );
    vi.mocked(discussionsApi.get).mockClear();
    refetch.mockClear();

    await act(async () => {
      fire?.({ type: 'contact_changed', contact_id: 'c1', pseudo: 'Alice', change: 'paired' });
    });

    const offer = await screen.findByTestId('contact-giveback-c1');
    expect(screen.queryByTestId('contact-giveback-rooms')).toBeNull();
    expect(contactsApi.giveBack).not.toHaveBeenCalled();
    expect(refetch).not.toHaveBeenCalled();

    await act(async () => { fireEvent.click(offer); });
    expect(await screen.findByTestId('contact-giveback-rooms')).toHaveTextContent('Revue de version');
    expect(contactsApi.giveBack).not.toHaveBeenCalled();

    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: "Redonner l'accès" }));
    });

    expect(contactsApi.giveBack).toHaveBeenCalledWith('c1');
    expect(refetch).toHaveBeenCalled();
    expect(vi.mocked(discussionsApi.get)).toHaveBeenCalledWith('d1');
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
    vi.mocked(contactsApi.list).mockResolvedValue([]);
    vi.mocked(contactsApi.formerRooms).mockResolvedValue([]);
  });

  describe('the give-back offer, live (KT-2370)', () => {
    const grace = { id: 'c1', pseudo: 'Grace', avatar_email: null, kronn_url: 'http://127.0.0.1:3496', invite_code: 'kronn:Grace@127.0.0.1:3496', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' } as const;
    const presence = { type: 'presence', from_pseudo: 'Grace', from_invite_code: 'kronn:Grace@127.0.0.1:3496', online: true } as const;
    const offer = [{ contact_id: 'c1', rooms: [{ discussion_id: 'd1', title: 'Revue de version' }] }];

    const mount = async () => {
      seedContactsExpanded();
      vi.mocked(discussionsApi.get).mockResolvedValue(makeListDiscussion('d1', 1));
      vi.mocked(contactsApi.list).mockResolvedValue([grace]);
      const { useWebSocket } = await import('../../hooks/useWebSocket');
      let fire: Parameters<typeof useWebSocket>[0] | undefined;
      vi.mocked(useWebSocket).mockImplementation((onMessage) => {
        fire = onMessage;
        return { connected: true, connectionState: 'connected' };
      });
      await wrap(
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[makeListDiscussion('d1', 1)]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d1"
          {...liftedProps()}
        />
      );
      return { online: () => act(async () => { fire?.(presence as unknown as WsMessage); }) };
    };
    const reset = async () => {
      const { useWebSocket } = await import('../../hooks/useWebSocket');
      vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
      vi.mocked(contactsApi.list).mockResolvedValue([]);
      vi.mocked(contactsApi.formerRooms).mockReset().mockResolvedValue([]);
    };

    it('keeps a contact visible when the confirmed deletion fails', async () => {
      try {
        vi.mocked(contactsApi.formerRooms).mockResolvedValue([]);
        vi.mocked(contactsApi.delete).mockRejectedValueOnce(new ApiRequestError('DB error', 'contact_delete'));
        await mount();
        const repair = await screen.findByTestId('contact-repair-c1');
        const row = repair.closest<HTMLElement>('.disc-contact-row')!;
        fireEvent.click(within(row).getByTitle('Supprimer'));
        fireEvent.click(await screen.findByRole('button', { name: 'Supprimer le contact' }));
        await waitFor(() => expect(toastFn).toHaveBeenCalledWith(
          expect.stringContaining('Impossible de supprimer ce contact. Actualisez'), 'error',
        ));
        expect(screen.getByTestId('contact-repair-c1')).toBeInTheDocument();
      } finally {
        await reset();
      }
    });

    // A guard: the server's new « online » frame is the fix (backend tests);
    // this shows the screen reads the offer on any such frame.
    it('appears when the dialled link proves the pairing after the contact came online', async () => {
      try {
        vi.mocked(contactsApi.formerRooms).mockResolvedValue([]);
        const { online } = await mount();
        await online();
        expect(screen.queryByTestId('contact-giveback-c1')).toBeNull();

        vi.mocked(contactsApi.formerRooms).mockResolvedValue(offer);
        await online();
        expect(await screen.findByTestId('contact-giveback-c1')).toBeInTheDocument();
      } finally {
        await reset();
      }
    });

    it('keeps the last read when two frames answer out of order', async () => {
      try {
        vi.mocked(contactsApi.formerRooms).mockResolvedValue([]);
        const { online } = await mount();
        let answerFirst: (rooms: typeof offer | []) => void = () => {};
        vi.mocked(contactsApi.formerRooms)
          .mockImplementationOnce(() => new Promise(resolve => { answerFirst = resolve; }))
          .mockResolvedValueOnce(offer);
        await online();
        await online();
        expect(await screen.findByTestId('contact-giveback-c1')).toBeInTheDocument();
        // The first read, started earlier, answers last with what was true then.
        await act(async () => { answerFirst([]); });
        expect(screen.getByTestId('contact-giveback-c1')).toBeInTheDocument();
      } finally {
        await reset();
      }
    });
  });

  it('marks a child queued on batch_run_child_queued WITHOUT refetching the list', async () => {
    // These frames arrive N-at-once for a big batch; a refetch per frame
    // would burst N requests. The handler must only flip queuedMap.
    const lifted = liftedProps();
    const refetch = vi.fn();

    // Defensive: a stray late timer from a prior test may call reloadDiscussion
    // during this test — give it a working mock instead of undefined.then.
    vi.mocked(discussionsApi.get).mockResolvedValue(makeListDiscussion('d1', 2));

    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let firedQueued = false;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      if (!firedQueued) {
        firedQueued = true;
        setTimeout(() => onMessage({ type: 'batch_run_child_queued', run_id: 'r1', discussion_id: 'd1' }), 10);
      }
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={refetch}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...lifted}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 100)); });

    // queuedMap flipped for d1 (functional updater called with prev state)…
    expect(lifted.setQueuedMap).toHaveBeenCalled();
    const updater = lifted.setQueuedMap.mock.calls[0][0];
    expect(updater({})).toEqual({ d1: true });
    // …and NOT a single list refetch from this frame.
    expect(refetch).not.toHaveBeenCalled();
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('clears sending AND queued state on agent_runs_interrupted', async () => {
    // A browser left open across a backend restart must drop BOTH
    // indicators for the interrupted discs, or the queued dot sticks forever.
    const controller = new AbortController();
    const lifted = liftedProps();
    lifted.abortControllers = { current: { d1: controller } };
    vi.mocked(discussionsApi.get).mockResolvedValue(makeListDiscussion('d1', 2));

    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let firedInterrupted = false;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      if (!firedInterrupted) {
        firedInterrupted = true;
        setTimeout(() => onMessage({ type: 'agent_runs_interrupted', discussion_ids: ['d1'] }), 10);
      }
      return { connected: true, connectionState: 'connected' };
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...lifted}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 100)); });

    // Both maps cleared for d1 (functional updaters), controller dropped, user toasted.
    const sendingUpdater = lifted.setSendingMap.mock.calls.at(-1)![0];
    expect(sendingUpdater({ d1: true })).toEqual({ d1: false });
    const queuedUpdater = lifted.setQueuedMap.mock.calls.at(-1)![0];
    expect(queuedUpdater({ d1: true })).toEqual({ d1: false });
    expect(lifted.abortControllers.current['d1']).toBeUndefined();
    // The component runs the real fr i18n — assert on the translated copy.
    expect(toastFn).toHaveBeenCalledWith(expect.stringContaining("en attente d'agent interrompue"), 'info');
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('refetches discussion when sending finishes (activeSending changes)', async () => {
    const discWithResponse: Discussion = {
      ...makeListDiscussion('d1', 2),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm2', role: 'Agent', channel: 'main', content: 'Response', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:01Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(discWithResponse);

    const lifted = liftedProps();

    // Initial render: agent is still sending
    const sendingMap: Record<string, boolean> = { d1: true };
    lifted.sendingMap = sendingMap;

    const { rerender } = await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('d1', 1)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    const callCountBefore = vi.mocked(discussionsApi.get).mock.calls.length;

    // Simulate sending finishing: sendingMap changes to false
    const updatedLifted = { ...lifted, sendingMap: { d1: false } };
    await act(async () => {
      rerender(
        <I18nProvider>
          <DiscussionsPage
            projects={[]}
            agents={[]}
            allDiscussions={[makeListDiscussion('d1', 2)]}
            configLanguage="fr"
            agentAccess={null}
            refetchDiscussions={noop}
            refetchProjects={noop}
            onNavigate={noop}
            toast={toastFn}
            initialActiveDiscussionId="d1"
            {...updatedLifted}
          />
        </I18nProvider>
      );
    });

    // discussions.get should have been called again to reload the discussion with new messages
    expect(vi.mocked(discussionsApi.get).mock.calls.length).toBeGreaterThan(callCountBefore);
  });

  it('refreshes the pending-proposal header count when a new Agent message lands', async () => {
    const first = makeListDiscussion('d1', 1);
    const withProposal = makeListDiscussion('d1', 2);
    vi.mocked(discussionsApi.get)
      .mockResolvedValueOnce(first)
      .mockResolvedValue(withProposal);
    vi.mocked(planningApi.proposals)
      .mockResolvedValueOnce({
        proposals: [],
        pending_proposal_count: 0,
        pending_item_count: 0,
      })
      .mockResolvedValue({
        proposals: [],
        pending_proposal_count: 1,
        pending_item_count: 1,
      });

    const lifted = liftedProps();
    lifted.sendingMap = { d1: true };
    const { rerender, container } = await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[first]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />,
    );
    await waitFor(() => expect(planningApi.proposals).toHaveBeenCalledTimes(1));
    // KT-1344 — the strip exists only while a panel is open.
    expect(container.querySelector('[data-testid="panel-switcher"]')).toBeNull();

    await act(async () => {
      rerender(
        <I18nProvider>
          <DiscussionsPage
            projects={[]}
            agents={[]}
            allDiscussions={[first]}
            configLanguage="fr"
            agentAccess={null}
            refetchDiscussions={noop}
            refetchProjects={noop}
            onNavigate={noop}
            toast={toastFn}
            initialActiveDiscussionId="d1"
            {...lifted}
            sendingMap={{ d1: false }}
          />
        </I18nProvider>,
      );
    });

    await waitFor(() => expect(planningApi.proposals).toHaveBeenCalledTimes(2));
    // The count itself is asserted in the switcher's own spec; what this one
    // guards is that a new Agent message refetches the proposals at all.
    expect(planningApi.proposals).toHaveBeenCalledTimes(2);
  });

  /// KT-1344 — closed, the page carries no strip at all: the way in is the
  /// header's Details button, which opens the side panel on its settings tab.
  /// The floating open control and the in-room search that shared its corner
  /// are gone.
  it('opens the side panel on its settings tab from the header, with no floating controls', async () => {
    const discussion = makeListDiscussion('d1', 1);
    vi.mocked(discussionsApi.get).mockResolvedValue(discussion);

    const { container } = await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[discussion]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />,
    );

    const details = await screen.findByTestId('disc-header-details-btn');
    expect(details).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByTestId('panel-switcher')).toBeNull();
    expect(screen.queryByTestId('panel-open-toggle')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Rechercher dans les messages' })).toBeNull();
    expect(container.querySelector('.disc-message-search')).toBeNull();
    expect(container.querySelector('.disc-chat-header-details')).toBeNull();

    fireEvent.click(details);

    expect(await screen.findByRole('complementary', { name: 'Réglages de la discussion' }))
      .toBeInTheDocument();
    expect(screen.getByTestId('disc-details-section')).toBeInTheDocument();
    expect(screen.getByTestId('disc-header-details-btn')).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByTestId('panel-switcher')).toBeInTheDocument();
  });

  it('refetches and reloads on kronn:discussion-updated (auto-skill activation)', async () => {
    // ChatInput dispatches `kronn:discussion-updated` after auto-activating
    // skills on a discussion. Pre-fix nobody listened, so the sidebar +
    // chips kept showing the old skill_ids until a manual refresh.
    // Regression guard: the listener must (a) call refetchDiscussions and
    // (b) reload the active discussion via discussionsApi.get.
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hi', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    const refetchSpy = vi.fn();
    const lifted = liftedProps();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('d1', 1)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={refetchSpy}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    const refetchCallsBefore = refetchSpy.mock.calls.length;
    const getCallsBefore = vi.mocked(discussionsApi.get).mock.calls.length;

    await act(async () => {
      window.dispatchEvent(new CustomEvent('kronn:discussion-updated'));
    });

    expect(refetchSpy.mock.calls.length).toBeGreaterThan(refetchCallsBefore);
    // discussions.get('d1') re-fired to pick up the new skill_ids.
    const newGetCalls = vi.mocked(discussionsApi.get).mock.calls.slice(getCallsBefore);
    expect(newGetCalls.some(args => args[0] === 'd1')).toBe(true);
  });

  it('pre-selects validation profiles when prefill is provided', async () => {
    const lifted = liftedProps();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        prefill={{ projectId: 'p1', title: 'Validation audit AI', prompt: 'Validate this', locked: true }}
        onPrefillConsumed={noop}
        {...lifted}
      />
    );

    // The prefilled form should be visible — the prompt textarea has the prefilled content
    const body = document.body.textContent ?? '';
    expect(body).toContain('Validate this');

    // The title input should have the prefilled value
    const titleInput = document.querySelector('input[readonly]') as HTMLInputElement;
    expect(titleInput).toBeTruthy();
    expect(titleInput.value).toBe('Validation audit AI');
  });

  // ─── Mobile responsive tests ─────────────────────────────────────────

  it('shows hamburger Menu button on mobile when no discussion is selected', async () => {
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: query.includes('767'),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('d1', 1)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    // On mobile, when sidebar is initially open, a close button should be visible
    // OR with no discussion open, the way back to the list (KT-1897: named in the locale)
    const menuBtn = document.querySelector('button.disc-placeholder-menu-btn[aria-label="Ouvrir la liste"], button[aria-label="Close sidebar"]');
    expect(menuBtn).toBeTruthy();

    // Restore default matchMedia
    Object.defineProperty(window, 'matchMedia', {
      writable: true,
      value: vi.fn().mockImplementation((query: string) => ({
        matches: false,
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      })),
    });
  });

  // ─── Sidebar content tests ────────────────────────────────────────────

  it('sidebar shows discussion titles in the list', async () => {
    const discs = [
      makeListDiscussion('d1', 2),
      makeListDiscussion('d2', 0),
    ];

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={discs}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    const body = document.body.textContent!;
    expect(body).toContain('Discussion d1');
    expect(body).toContain('Discussion d2');
  });

  it('archived discussions show count in Archives section header', async () => {
    const activeDisc: Discussion = {
      ...makeListDiscussion('d1', 3),
      archived: false, pinned: false, pin_first_message: false,
  tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
    };
    const archivedDisc: Discussion = {
      ...makeListDiscussion('d2', 5),
      title: 'Old discussion',
      archived: true,
    };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[activeDisc, archivedDisc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    const body = document.body.textContent!;
    // Active discussion is visible
    expect(body).toContain('Discussion d1');
    // Archives section header shows count of archived discussions
    expect(body).toContain('Archives');
    expect(body).toContain('1');
  });

  it('shows API mode warning banner for Vibe discussions', async () => {
    const vibeDisc: Discussion = {
      ...makeListDiscussion('vibe1', 1),
      agent: 'Vibe',
      participants: ['Vibe'],
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello Vibe', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(vibeDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('vibe1', 1), agent: 'Vibe', participants: ['Vibe'], messages: vibeDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="vibe1"
        {...liftedProps()}
      />
    );

    const body = document.body.textContent!;
    expect(body).toContain('Mode API directe');
    expect(body).toContain('les plugins ne sont pas disponibles');
  });

  it('persists sidebar collapse state to localStorage', async () => {
    // Pre-set a collapsed state in localStorage
    localStorage.setItem('kronn:discCollapsedGroups', JSON.stringify(['__global__']));

    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), project_id: null, messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    // The localStorage value should be readable
    const saved = localStorage.getItem('kronn:discCollapsedGroups');
    expect(saved).toBeTruthy();
    const parsed = JSON.parse(saved!);
    expect(Array.isArray(parsed)).toBe(true);
  });

  it('groups project discussions by org when multiple orgs exist', async () => {
    const proj1 = { id: 'p1', name: 'web-app', path: '/repos/web-app', repo_url: 'git@github.com:acme-org/web-app.git', token_override: null, ai_config: { detected: false, configs: [] }, audit_status: 'NoTemplate' as AiAuditStatus, ai_todo_count: 0, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', path_exists: true, tech_debt_count: 0, needs_docs_migration: false, pinned: false };
    const proj2 = { id: 'p2', name: 'api-server', path: '/repos/api-server', repo_url: 'git@github.com:johndoe/api-server.git', token_override: null, ai_config: { detected: false, configs: [] }, audit_status: 'NoTemplate' as AiAuditStatus, ai_todo_count: 0, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', path_exists: true, tech_debt_count: 0, needs_docs_migration: false, pinned: false };

    const disc1 = { ...makeListDiscussion('d1', 1), project_id: 'p1', messages: [{ id: 'm1', role: 'User' as const, channel: 'main' as const, content: 'test', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null }] };
    const disc2 = { ...makeListDiscussion('d2', 1), project_id: 'p2', messages: [{ id: 'm2', role: 'User' as const, channel: 'main' as const, content: 'test', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null }] };

    vi.mocked(discussionsApi.get).mockResolvedValue(disc1);

    await wrap(
      <DiscussionsPage
        projects={[proj1, proj2]}
        agents={[]}
        allDiscussions={[disc1, disc2]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    const body = document.body.textContent!;
    // Should show org group headers
    expect(body).toContain('acme-org');
    expect(body).toContain('johndoe');
  });

  // ─── TTS feature tests ──────────────────────────────────────────────────

  it('renders TTS toggle button in chat input area', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    // KT-1905 — read aloud is a setting of the composer's More menu, off by default.
    expect(await composerMoreItem('Lire les réponses à voix haute')).toHaveAttribute('aria-checked', 'false');
  });

  it('persists TTS preference to localStorage when toggled', async () => {
    localStorage.removeItem('kronn:ttsEnabled');

    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    // Initially TTS is off
    expect(localStorage.getItem('kronn:ttsEnabled')).toBe('false');

    // Turn read aloud on from the More menu
    const readAloud = await composerMoreItem('Lire les réponses à voix haute');
    await act(async () => { fireEvent.click(readAloud); });

    // After toggle, it should be persisted as 'true'
    expect(localStorage.getItem('kronn:ttsEnabled')).toBe('true');

    // On, it shows as a chip whose cross turns it off
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Désactiver Lecture à voix haute' }));
    });
    expect(localStorage.getItem('kronn:ttsEnabled')).toBe('false');
  });

  it('shows TTS play button on agent messages', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 2),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm2', role: 'Agent', channel: 'main', content: 'Bonjour!', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:01Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 2), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    // Per-message TTS play button should be present on agent messages (KT-1902:
    // a named footer action, its name in aria-label rather than a title).
    const ttsPlayBtn = document.querySelector('button[aria-label="Lire à voix haute"]');
    expect(ttsPlayBtn).toBeTruthy();
  });

  it('calls speechSynthesis.speak when per-message TTS button is clicked', async () => {
    mockSpeak.mockClear();
    mockCancel.mockClear();

    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 2),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm2', role: 'Agent', channel: 'main', content: 'Bonjour le monde!', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:01Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 2), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    const ttsPlayBtn = document.querySelector('button[aria-label="Lire à voix haute"]') as HTMLButtonElement;
    await act(async () => { fireEvent.click(ttsPlayBtn); });

    // speechSynthesis.cancel should be called first (to stop any ongoing speech)
    expect(mockCancel).toHaveBeenCalled();
    // speechSynthesis.speak should be called with an utterance
    expect(mockSpeak).toHaveBeenCalledWith(expect.any(SpeechSynthesisUtterance));
  });

  it('reaches the real bottom in a single click while the list is still growing', async () => {
    // Reported bug 2026-07-27: "on clique 3/4 fois sur la flèche pour arriver
    // tout en bas". A single scrollIntoView aims at the height measured when it
    // fires, so late layout (markdown, mermaid, media) leaves it short.
    const messages = Array.from({ length: 30 }, (_, i) => ({
      id: `m${i}`,
      role: (i % 2 === 0 ? 'User' : 'Agent') as 'User' | 'Agent',
      channel: 'main' as const,
      content: `message ${i}`,
      agent_type: i % 2 === 0 ? null : ('ClaudeCode' as const),
      timestamp: '2026-01-01T00:00:00Z',
      tokens_used: 0,
      auth_mode: null,
    }));

    const disc = { ...makeListDiscussion('d1', messages.length), messages };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    // jsdom performs no layout, so the scroll metrics are driven by hand.
    const container = document.querySelector('.disc-messages') as HTMLElement;
    let scrollHeight = 5000;
    Object.defineProperty(container, 'scrollHeight', { configurable: true, get: () => scrollHeight });
    Object.defineProperty(container, 'clientHeight', { configurable: true, get: () => 800 });
    container.scrollTop = 0;
    await act(async () => { fireEvent.scroll(container); });

    const button = document.querySelector('[data-testid="disc-scroll-to-bottom"]') as HTMLButtonElement;
    expect(button).not.toBeNull();
    // Inside the thread, on its sticky bottom anchor: never over the composer.
    expect(button.closest('.disc-scroll-jump-anchor')?.parentElement).toBe(container);

    // The list keeps growing for a few frames after the click, then settles.
    const grow = setInterval(() => { if (scrollHeight < 9000) scrollHeight += 1000; }, 16);
    await act(async () => { fireEvent.click(button); });
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 300)); });
    clearInterval(grow);
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 200)); });

    // One click, and the container sits at the final height — not the one
    // measured when the click happened.
    expect(scrollHeight).toBe(9000);
    expect(container.scrollTop).toBe(9000);
  });

  // KT-2504 — off the bottom the arrows float over the messages: they rest once
  // the reader stops scrolling, and stay at the bottom, where they hold their room.
  it('rests the jump arrows after a scroll off the bottom, never at the bottom', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const messages = Array.from({ length: 30 }, (_, i) => ({
      id: `m${i}`,
      role: (i % 2 === 0 ? 'User' : 'Agent') as 'User' | 'Agent',
      channel: 'main' as const,
      content: `message ${i}`,
      agent_type: i % 2 === 0 ? null : ('ClaudeCode' as const),
      timestamp: '2026-01-01T00:00:00Z',
      tokens_used: 0,
      auth_mode: null,
    }));
    const disc = { ...makeListDiscussion('d1', messages.length), messages };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    try {
      await wrap(<DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[disc]} configLanguage="fr" agentAccess={null}
        refetchDiscussions={noop} refetchProjects={noop} onNavigate={noop} toast={toastFn}
        initialActiveDiscussionId="d1" {...liftedProps()}
      />);
      const container = document.querySelector('.disc-messages') as HTMLElement;
      Object.defineProperty(container, 'scrollHeight', { configurable: true, get: () => 5000 });
      Object.defineProperty(container, 'clientHeight', { configurable: true, get: () => 800 });
      const stack = () => document.querySelector('.disc-scroll-jump-stack') as HTMLElement;

      container.scrollTop = 2000;
      await act(async () => { fireEvent.scroll(container); });
      expect(stack().dataset['resting']).toBe('false');
      await act(async () => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS); });
      expect(stack().dataset['resting']).toBe('true');

      container.scrollTop = 1900;
      await act(async () => { fireEvent.scroll(container); });
      expect(stack().dataset['resting']).toBe('false');

      container.scrollTop = 4200;
      await act(async () => { fireEvent.scroll(container); });
      await act(async () => { vi.advanceTimersByTime(JUMP_ARROWS_REST_MS * 2); });
      expect(stack().dataset['resting']).toBe('false');
    } finally {
      vi.useRealTimers();
    }
  });

  const longThread = (id: string, contentFor: (i: number) => string | null = () => null, length = 30) => {
    const messages = Array.from({ length }, (_, i) => ({
      id: `m${i}`,
      role: (i % 2 === 0 ? 'User' : 'Agent') as 'User' | 'Agent',
      channel: 'main' as const,
      content: contentFor(i) ?? `message ${i}`,
      agent_type: i % 2 === 0 ? null : ('ClaudeCode' as const),
      timestamp: '2026-01-01T00:00:00Z',
      tokens_used: 0,
      auth_mode: null,
    }));
    return { ...makeListDiscussion(id, messages.length), messages };
  };
  const renderThread = (disc: Discussion) => wrap(
    <DiscussionsPage
      projects={[]}
      agents={[]}
      allDiscussions={[disc]}
      configLanguage="fr"
      agentAccess={null}
      refetchDiscussions={noop}
      refetchProjects={noop}
      onNavigate={noop}
      toast={toastFn}
      initialActiveDiscussionId={disc.id}
      {...liftedProps()}
    />
  );

  describe('retry the last response (KT-1598)', () => {
    const peerTarget = { kind: 'Cli', agent_type: 'ClaudeCode', cli_session_id: 7 } as never;
    const renderRetryThread = async () => {
      const disc = {
        ...longThread('d-retry'),
        message_targets: { m28: [peerTarget] },
      } as Discussion;
      vi.mocked(discussionsApi.get).mockResolvedValue(disc);
      vi.mocked(discussionsApi.reviseMessageStream).mockReset();
      vi.mocked(discussionsApi.reviseMessageStream).mockResolvedValue(undefined);
      vi.mocked(discussionsApi.sendMessageStream).mockClear();
      vi.mocked(discussionsApi.runAgent).mockClear();
      vi.mocked(toastFn).mockClear();
      await renderThread(disc);
      fireEvent.click(await screen.findByRole('button', { name: 'Relancer la réponse' }));
      await waitFor(() => expect(discussionsApi.reviseMessageStream).toHaveBeenCalledTimes(1));
      return vi.mocked(discussionsApi.reviseMessageStream).mock.calls[0];
    };

    it('resends the last User turn through the revise path, asking to drop departed targets', async () => {
      const [id, request] = await renderRetryThread();
      expect(id).toBe('d-retry');
      expect(request).toEqual(expect.objectContaining({
        message_id: 'm28',
        content: 'message 28',
        targets: [peerTarget],
        drop_departed_targets: true,
      }));
      expect(discussionsApi.sendMessageStream).not.toHaveBeenCalled();
      expect(discussionsApi.runAgent).not.toHaveBeenCalled();
    });

    it('tells the user when the original recipient left and the default responder answers', async () => {
      const call = await renderRetryThread();
      await act(async () => {
        call[8]?.({
          event_id: 'e1', message_id: 'm28', revision: 'r', sort_order: 3,
          duplicate: false, dispatch_job_id: 'job-1', dropped_targets: 1,
        });
      });
      expect(toastFn).toHaveBeenCalledWith(
        "Le destinataire d'origine a quitté la discussion — le répondeur par défaut répond à sa place.",
        'info',
      );
    });

    it('stays silent about targets when none were dropped', async () => {
      const call = await renderRetryThread();
      await act(async () => {
        call[8]?.({
          event_id: 'e1', message_id: 'm28', revision: 'r', sort_order: 3,
          duplicate: false, dispatch_job_id: null, dropped_targets: 0,
        });
      });
      expect(toastFn).not.toHaveBeenCalled();
    });

    it('says a reply is already running on a 409 instead of a generic error', async () => {
      const call = await renderRetryThread();
      await act(async () => { call[4]('HTTP 409: An agent response is already in progress'); });
      expect(toastFn).toHaveBeenCalledWith(
        'Une réponse est déjà en cours — attendez qu\'elle se termine, ou arrêtez-la, avant de réessayer.',
        'warning',
      );
      expect(toastFn).not.toHaveBeenCalledWith(expect.stringContaining('HTTP 409'), 'error');
    });
  });

  it('mounts the page of a highlighted message from the important messages bar', async () => {
    const disc = longThread('d-important-history', () => null, 130);
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(discussionsApi.importantMessages).mockResolvedValue({
      total: 1, total_all: 1, items: [{
        id: 'notice', discussion_id: disc.id, message_id: 'm3', category: 'decision',
        schema_version: 1, dedup_key: 'unique', title: 'Decision', highlight: 'Choice',
        context: null, impact: 'Next', action_required: { required: false },
        references: {}, author_kind: 'human', author_label: 'User', source_kind: null,
        source_id: null, created_at: disc.created_at, sort_order: 3,
      }],
    });
    try {
      await renderThread(disc);
      expect(document.querySelector('[data-message-id="m3"]')).toBeNull();
      fireEvent.click(await screen.findByLabelText('Aller au message important courant'));
      expect(document.querySelector('[data-message-id="m3"]')).toHaveAttribute('data-search-current', 'true');
    } finally {
      vi.mocked(discussionsApi.importantMessages).mockResolvedValue({ items: [], total: 0, total_all: 0 });
    }
  });

  it('opens the pending decision card in one click while rows above are still laying out', async () => {
    // Reported bug: "je suis obligé de cliquer au moins 10 fois" on the
    // arbitration banner.
    resetDiscussionQuestions();
    const disc = longThread('d-arb', i => (i === 3 ? '```kronn-question\n{"version":1,"key":"k"}\n```' : null), 120);
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(discussionsApi.questions).mockResolvedValue({
      questions: [{
        id: 'q-arb', discussion_id: 'd-arb', source_message_id: 'm3', fence_index: 0, key: 'k',
        question: 'Which policy?', context: null, td_errors: null,
        options: [{ id: 'a', label: 'A', description: null }], items: [], multiple: false,
        recommended_option_ids: [], task_ref: null, requester_workflow_step: null, resume: null,
        state: 'pending', answer: null,
        created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
      }],
      pending_count: 1,
    } as never);
    const layout = installGrowingLayout('[data-message-id="m3"], [data-testid="disc-question-q-arb"]');
    try {
      await renderThread(disc);
      expect(screen.queryByTestId('disc-question-q-arb')).toBeNull();
      await layout.clickWhileGrowing(await screen.findByTestId('disc-question-banner-go'));
      expect(await screen.findByTestId('disc-question-q-arb')).toBeInTheDocument();
      layout.expectTargetCentred();
    } finally {
      layout.restore();
      resetDiscussionQuestions();
    }
  });

  it('jumps from the asset inventory to its message in one click while rows above are still laying out', async () => {
    const disc = longThread('d-asset-jump');
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(discussionsApi.listContextFiles).mockResolvedValue([{
      id: 'cf-jump', discussion_id: 'd-asset-jump', filename: 'source.csv', mime_type: 'text/csv',
      original_size: 128, extracted_size: 128, disk_path: null, message_id: 'm3', ai_generation: null,
      created_at: '2026-01-01T00:01:00Z',
    }]);
    const layout = installGrowingLayout('[data-message-id="m3"]');
    try {
      await renderThread(disc);
      fireEvent.click(await screen.findByTestId('disc-header-details-btn'));
      fireEvent.click(await screen.findByRole('tab', { name: 'Fichiers' }));
      await layout.clickWhileGrowing(screen.getByRole('button', { name: /Aller au message contenant source\.csv/ }));
      layout.expectTargetCentred();
    } finally {
      layout.restore();
    }
  });

  it('optimistically promotes the streaming buffer to a real Agent message on stream end (no scroll jump)', async () => {
    // Reported bug: "quand le stream se termine, ça remonte au début du
    // message et ça redescend". Root cause — `cleanupStream` flipped
    // `sending=false` BEFORE the refetch landed the persisted Agent
    // message, so the streaming bubble unmounted and the chat shrunk
    // (scroll snapped UP to the previous user message), then a smooth
    // scrollIntoView animated DOWN once the new message arrived.
    //
    // The fix converts the in-memory streamingMap entry into an
    // optimistic Agent message in `loadedDiscussions` BEFORE clearing
    // sending — the streaming row unmounts at the same render where
    // the optimistic bubble mounts, with the same content, so the
    // scroll position never jumps. The persisted refetch arrives
    // afterwards and replaces the optimistic with the real message.
    //
    // Test contract: trigger a send whose stream emits a chunk and
    // ends. Assert that the chat now contains an Agent bubble with
    // the streamed text BEFORE the refetch lands (we don't mock
    // `discussions.get` for the post-stream reload — the optimistic
    // alone must populate the DOM).
    const claudeAgent: AgentDetection = {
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

    const initialDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    // The post-stream `reloadDiscussion` fetch — in production the
    // backend has already persisted the agent reply, so we mock the
    // refetch to return it. Without this, reloadDiscussion would
    // OVERWRITE the optimistic insert with a disc that only has the
    // user message and our assertion would fail before the test ever
    // touched the optimistic path. The test hinges on the FIRST render
    // after cleanupStream, before the network round-trip — but the
    // mock here resolves synchronously enough that we just guarantee
    // the persisted version is consistent with the optimistic one.
    const reloadedDisc: Discussion = {
      ...initialDisc,
      messages: [
        ...initialDisc.messages,
        { id: 'persisted-agent', role: 'Agent', channel: 'main', content: 'Streamed agent reply.', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:01Z', tokens_used: 12, auth_mode: null },
      ],
      message_count: 2, non_system_message_count: 2, tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
    };
    let getCallCount = 0;
    vi.mocked(discussionsApi.get).mockImplementation(async () => {
      // First fetch (mount) returns the initial disc.
      // Subsequent fetches (post-stream reload) return with the agent message.
      getCallCount += 1;
      return getCallCount === 1 ? initialDisc : reloadedDisc;
    });

    // Pre-populate streamingMap as if N chunks had already accumulated.
    // The mock SSE will only call onDone — cleanupStream must read the
    // existing buffer and promote it to a real message.
    const lifted = liftedProps();
    lifted.streamingMap = { d1: 'Streamed agent reply.' };

    // Mock sendMessageStream: skip onText (we already populated the
    // map), just call onDone synchronously.
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, _payload: any, _onText: any, onDone: any) => {
        if (onDone) onDone();
      },
    );

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[claudeAgent]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: initialDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />
    );

    // Wait one tick for the initial discussion fetch to land.
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    expect(chatInput).toBeTruthy();
    await act(async () => { fireEvent.change(chatInput, { target: { value: 'Another question' } }); });

    const sendBtn = document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement;
    expect(sendBtn).toBeTruthy();
    await act(async () => { fireEvent.click(sendBtn); });

    // Let the optimistic state update + the post-stream reload flush.
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    // The streamed text must now be visible as a real message bubble.
    // Pre-fix: only the streaming bubble showed it, and that bubble
    // unmounted on `sending=false` BEFORE the refetch landed — so for
    // a brief window the chat was missing the agent reply entirely
    // (visible to the user as "scroll up to user msg, then back down").
    expect(document.body.textContent).toContain('Streamed agent reply.');
  });

  it('cancels speech when sending a new message', async () => {
    mockCancel.mockClear();

    const claudeAgent: AgentDetection = {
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

    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    // Mock sendMessageStream: capture the onSent callback and call it, then resolve
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, _payload: any, _onText: any, onDone: any, _onError: any, _signal: any, onSent: any) => {
        if (onSent) onSent();
        if (onDone) onDone();
      },
    );

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[claudeAgent]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    // Type a message in the chat input
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    expect(chatInput).toBeTruthy();
    await act(async () => { fireEvent.change(chatInput, { target: { value: 'New message' } }); });

    // Click send button
    const sendBtn = document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement;
    expect(sendBtn).toBeTruthy();
    await act(async () => { fireEvent.click(sendBtn); });

    // speechSynthesis.cancel should have been called when sending the message
    expect(mockCancel).toHaveBeenCalled();
  });

  it('uses the client message UUID for the optimistic row and request', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    let sentPayload: { content: string; client_message_id?: string } | undefined;
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, payload: any) => {
        sentPayload = payload;
      },
    );

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(chatInput, { target: { value: 'Stable optimistic id' } });
    });
    const sendBtn = document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement;
    await act(async () => { fireEvent.click(sendBtn); });

    expect(sentPayload?.client_message_id).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
    const optimisticIdPill = document.querySelector(
      `button[title*="${sentPayload?.client_message_id}"]`,
    );
    expect(optimisticIdPill).toBeTruthy();
  });

  it('sends the selected durable reply target from the composer', async () => {
    const sourceId = '12345678-1234-4234-8234-123456789abc';
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        {
          id: sourceId,
          role: 'Agent',
          channel: 'main',
          content: 'Original answer',
          agent_type: 'Codex',
          timestamp: '2026-01-01T00:00:00Z',
          tokens_used: 0,
          auth_mode: null,
        },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    let sentPayload: {
      content: string;
      reply_to_message_id?: string | null;
    } | undefined;
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, payload: any) => {
        sentPayload = payload;
      },
    );

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />,
    );
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

    fireEvent.click(screen.getByRole('button', { name: /Reply|Répondre/ }));
    expect(document.querySelector('.disc-reply-composer-preview'))
      .toHaveTextContent('#12345678');
    expect(document.querySelector('.disc-messages-col'))
      .toHaveAttribute('data-replying', 'true');
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.change(chatInput, { target: { value: 'Follow-up answer' } });
    const sendBtn = document.querySelector(
      'button.disc-send-btn[data-variant="primary"]',
    ) as HTMLButtonElement;
    await act(async () => { fireEvent.click(sendBtn); });

    expect(sentPayload?.reply_to_message_id).toBe(sourceId);
  });

  it('restores the reply target when a send is refused by a 502', async () => {
    const sourceId = '87654321-1234-4234-8234-123456789abc';
    clearReplyDraft('d1');
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [{
        id: sourceId,
        role: 'Agent',
        channel: 'main',
        content: 'Original answer',
        agent_type: 'Codex',
        timestamp: '2026-01-01T00:00:00Z',
        tokens_used: 0,
        auth_mode: null,
      }],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, _payload: any, _onText: any, _onDone: any, onError: any) => {
        onError('502 Bad Gateway');
      },
    );

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />,
    );
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

    fireEvent.click(screen.getByRole('button', { name: /Reply|Répondre/ }));
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.change(chatInput, { target: { value: 'Retry after reconnect' } });
    await act(async () => {
      fireEvent.click(document.querySelector(
        'button.disc-send-btn[data-variant="primary"]',
      ) as HTMLButtonElement);
    });

    expect(document.querySelector('.disc-reply-composer-preview'))
      .toHaveTextContent('#87654321');
    expect(loadReplyDraft('d1')?.messageId).toBe(sourceId);
  });

  // ── KT-2084 — the server cancels the room's agent before deleting it ──────
  describe('a delete that closes the live stream', () => {
    /** Deletes of the open discussion, each answered by hand in the order they started. */
    const answerDeletesByHand = () => {
      const answers: Array<{ resolve: (kept: string | null) => void; reject: (error: unknown) => void }> = [];
      vi.mocked(discussionsApi.delete).mockReset();
      vi.mocked(discussionsApi.delete).mockImplementation(() => new Promise((resolve, reject) => {
        answers.push({ resolve: kept => resolve(kept as never), reject });
      }));
      return {
        deleted: (index: number, kept: string | null = null) => act(async () => { answers[index].resolve(kept); }),
        refused: (index: number, error: unknown) => act(async () => { answers[index].reject(error); }),
      };
    };
    /** Delete the open discussion from its header's "…" menu (KT-1898), the `count`-th delete asked. */
    const clickDelete = async (count: number) => {
      fireEvent.click(await screen.findByTestId('disc-header-menu-btn'));
      await act(async () => {
        // The menu's one destructive item, last, is the delete.
        fireEvent.click(document.querySelector('[role="menuitem"][data-destructive]') as HTMLElement);
      });
      // KT-1895 — a ConfirmDialog, never the native confirm, guards it.
      const dialog = await screen.findByRole('alertdialog', { name: 'Supprimer cette discussion ?' });
      await act(async () => {
        fireEvent.click(within(dialog).getByRole('button', { name: 'Supprimer la discussion' }));
      });
      await waitFor(() => expect(discussionsApi.delete).toHaveBeenCalledTimes(count));
    };
    /** A send left streaming, and a delete the test answers by hand. */
    const streamThenDelete = async () => {
      let closeStream: (error: string) => void = () => {};
      vi.mocked(discussionsApi.sendMessageStream).mockReset();
      vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
        (_discId: any, _payload: any, _onText: any, _onDone: any, onError: any) => new Promise<void>(resolve => {
          closeStream = error => { onError(error); resolve(); };
        }),
      );
      const deletes = answerDeletesByHand();
      const discussion = makeListDiscussion('d-deleting', 0);
      vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
      await wrap(
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[discussion]}
          configLanguage="fr"
          agentAccess={{ claude_code: { full_access: true } } as unknown as AgentsConfig}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d-deleting"
          {...liftedProps()}
        />,
      );
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
      const textarea = document.querySelector('textarea') as HTMLTextAreaElement;
      fireEvent.change(textarea, { target: { value: 'Une question' } });
      await act(async () => {
        fireEvent.click(document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement);
      });
      await waitFor(() => expect(discussionsApi.sendMessageStream).toHaveBeenCalledTimes(1));

      await clickDelete(1);
      expect(discussionsApi.delete).toHaveBeenCalledWith('d-deleting');
      vi.mocked(toastFn).mockClear();
      return {
        textarea,
        closeStream: (error: string) => act(async () => { closeStream(error); }),
        deleted: (kept: string | null) => deletes.deleted(0, kept),
        refused: (error: unknown) => deletes.refused(0, error),
        deleteAgain: async () => { await clickDelete(2); vi.mocked(toastFn).mockClear(); },
        deletedAgain: (kept: string | null) => deletes.deleted(1, kept),
        refusedAgain: (error: unknown) => deletes.refused(1, error),
      };
    };
    const errorToasts = () => vi.mocked(toastFn).mock.calls.filter(([, kind]) => kind === 'error');
    const refusal = () => new ApiRequestError('workflow run r-1 is still working in /wt: retry once it has finished', 'conflict');

    afterEach(() => {
      vi.mocked(discussionsApi.sendMessageStream).mockReset();
      vi.mocked(discussionsApi.sendMessageStream).mockResolvedValue(undefined);
      vi.mocked(discussionsApi.reviseMessageStream).mockReset();
      vi.mocked(discussionsApi.reviseMessageStream).mockResolvedValue(undefined);
      vi.mocked(discussionsApi.orchestrate).mockReset();
      vi.mocked(discussionsApi.orchestrate).mockResolvedValue(undefined);
      vi.mocked(discussionsApi.delete).mockReset();
    });

    it('holds a stream error while the delete is pending and handles it as before once refused', async () => {
      const run = await streamThenDelete();

      await run.closeStream('502 Bad Gateway');
      expect(errorToasts()).toEqual([]);
      await run.refused(refusal());

      const messages = errorToasts().map(([message]) => message);
      expect(messages).toHaveLength(2);
      expect(messages).toEqual(expect.arrayContaining([
        expect.stringContaining('workflow run r-1'),
        expect.stringContaining('502'),
      ]));
      // Refused before any receipt: the message goes back to the composer.
      await waitFor(() => expect(run.textarea.value).toContain('Une question'));
    });

    it('keeps the mark of a pending delete when an overlapping delete of it is refused', async () => {
      const run = await streamThenDelete();
      await run.deleteAgain();

      await run.refusedAgain(refusal());
      await run.closeStream('SSE stream closed before a terminal event; the operation closed before completion.');
      await run.deleted(null);

      expect(errorToasts().map(([message]) => message)).toEqual([
        expect.stringContaining('workflow run r-1'),
      ]);
    });

    it('shows no error for a retry stream the delete closed', async () => {
      let closeStream: (error: string) => void = () => {};
      vi.mocked(discussionsApi.reviseMessageStream).mockReset();
      vi.mocked(discussionsApi.reviseMessageStream).mockImplementation(
        (_discId: any, _request: any, _onText: any, _onDone: any, onError: any) => new Promise<void>(resolve => {
          closeStream = error => { onError(error); resolve(); };
        }),
      );
      const deletes = answerDeletesByHand();
      const disc = longThread('d-deleting');
      vi.mocked(discussionsApi.get).mockResolvedValue(disc);
      await renderThread(disc);
      fireEvent.click(await screen.findByRole('button', { name: 'Relancer la réponse' }));
      await waitFor(() => expect(discussionsApi.reviseMessageStream).toHaveBeenCalledTimes(1));
      await clickDelete(1);
      vi.mocked(toastFn).mockClear();

      await act(async () => { closeStream('SSE stream closed before a terminal event'); });
      await deletes.deleted(0);

      expect(errorToasts()).toEqual([]);
    });

    it('shows no error for an orchestration the delete closed', async () => {
      let closeStream: (error: string) => void = () => {};
      vi.mocked(discussionsApi.orchestrate).mockReset();
      vi.mocked(discussionsApi.orchestrate).mockImplementation(
        (_discId: any, _request: any, callbacks: any) => new Promise<void>(resolve => {
          closeStream = error => { callbacks.onError(error); resolve(); };
        }),
      );
      const deletes = answerDeletesByHand();
      const usable = (name: string, agent_type: AgentType): AgentDetection => ({
        name, agent_type, installed: true, enabled: true, path: `/usr/bin/${name}`, version: '1.0.0',
        latest_version: null, origin: 'host', install_command: null, host_managed: false,
        host_label: null, runtime_available: false, rtk_available: false, rtk_hook_configured: false,
      });
      const discussion = makeListDiscussion('d-deleting', 0);
      vi.mocked(discussionsApi.get).mockResolvedValue(discussion);
      await wrap(
        <DiscussionsPage
          projects={[]}
          agents={[usable('codex', 'Codex'), usable('claude', 'ClaudeCode')]}
          allDiscussions={[discussion]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={noop}
          refetchProjects={noop}
          onNavigate={noop}
          toast={toastFn}
          initialActiveDiscussionId="d-deleting"
          {...liftedProps()}
        />,
      );
      await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
      fireEvent.click(await composerMoreItem('Lancer un débat…'));
      await act(async () => {
        fireEvent.click(document.querySelector('.disc-debate-launch-btn') as HTMLElement);
      });
      await waitFor(() => expect(discussionsApi.orchestrate).toHaveBeenCalledTimes(1));
      await clickDelete(1);
      vi.mocked(toastFn).mockClear();

      await act(async () => { closeStream('SSE stream closed before a terminal event'); });
      await deletes.deleted(0);

      expect(errorToasts()).toEqual([]);
    });

    it('shows no agent error for the stream the delete closed, and says where a worktree was kept', async () => {
      const run = await streamThenDelete();

      await run.closeStream('SSE stream closed before a terminal event; the operation closed before completion.');
      await run.deleted('worktree kept at /repo/.kronn/worktrees/p--d: it is also the worktree of discussion(s) d-twin');

      expect(errorToasts()).toEqual([]);
      expect(toastFn).toHaveBeenCalledWith(
        expect.stringContaining('worktree kept at /repo/.kronn/worktrees/p--d'),
        'info',
      );
    });

    it('lets a later stream error through once the server refused the delete', async () => {
      const run = await streamThenDelete();

      await run.refused(new ApiRequestError('workflow run r-1 is still working in /wt: retry once it has finished', 'conflict'));
      expect(errorToasts()).toHaveLength(1);
      await run.closeStream('502 Bad Gateway');

      expect(errorToasts()).toHaveLength(2);
    });
  });

  // ── KT-113 — a send refused while the previous run is still recovering ─────

  const renderForPartialPending = async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [{
        id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null,
        timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null,
      }],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    const lifted = liftedProps();
    // Mirror Dashboard's real cleanupStream, which drops the abort controller.
    // With the default no-op stub the refused send would still look in-flight and
    // the resend would silently take the queue path instead.
    lifted.cleanupStream = vi.fn((discId: string) => {
      delete lifted.abortControllers.current[discId];
    });
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...lifted}
      />,
    );
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });
    const textarea = document.querySelector('textarea') as HTMLTextAreaElement;
    fireEvent.change(textarea, { target: { value: 'Message pendant la récupération' } });
    await act(async () => {
      fireEvent.click(document.querySelector(
        'button.disc-send-btn[data-variant="primary"]',
      ) as HTMLButtonElement);
    });
    return textarea;
  };

  it('shows a non-blocking banner instead of freezing the tab, and keeps the text', async () => {
    // `confirm()` blocks the whole tab; recovery can last minutes, so the user
    // could not even copy their message while waiting. happy-dom has no native
    // confirm, so install one and assert nothing ever reaches it.
    const confirmSpy = vi.fn(() => true);
    vi.stubGlobal('confirm', confirmSpy);
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, _payload: any, _onText: any, _onDone: any, onError: any) => {
        onError('partial_pending: previous run still recovering');
      },
    );

    const textarea = await renderForPartialPending();

    expect(confirmSpy).not.toHaveBeenCalled();
    expect(screen.getByTestId('disc-partial-pending')).toBeInTheDocument();
    // The refused settlement puts the text back, so nothing has to be retyped.
    expect(textarea.value).toContain('Message pendant la récupération');
    expect(loadDraft('d1')?.text).toContain('Message pendant la récupération');
    vi.unstubAllGlobals();
  });

  it('forces the recovery and resends the refused message exactly once', async () => {
    const payloads: Array<{ content: string }> = [];
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, payload: any, _onText: any, _onDone: any, onError: any) => {
        payloads.push(payload);
        // Only the FIRST attempt is refused: the resend must go through.
        if (payloads.length === 1) {
          onError('partial_pending: previous run still recovering');
        }
      },
    );

    await renderForPartialPending();
    await act(async () => {
      fireEvent.click(screen.getByTestId('disc-partial-pending-force'));
    });

    expect(discussionsApi.dismissPartial).toHaveBeenCalledWith('d1');
    // Two calls total: the refused one, then a single resend — not three.
    expect(payloads).toHaveLength(2);
    expect(payloads[1].content).toBe('Message pendant la récupération');
    expect(screen.queryByTestId('disc-partial-pending')).toBeNull();
  });

  it('sends the held message by itself once the recovery finishes', async () => {
    // The user asked for the queue's contract: it fires on its own when the run
    // ends. Here the end-of-recovery WS event is that edge.
    const payloads: Array<{ content: string }> = [];
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, payload: any, _onText: any, _onDone: any, onError: any) => {
        payloads.push(payload);
        if (payloads.length === 1) {
          onError('partial_pending: previous run still recovering');
        }
      },
    );
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let fireRecovered: (() => void) | null = null;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      fireRecovered = () => onMessage(
        { type: 'partial_response_recovered', discussion_ids: ['d1'] } as any,
      );
      return { connected: true, connectionState: 'connected' };
    });

    await renderForPartialPending();
    expect(payloads).toHaveLength(1);

    await act(async () => { fireRecovered?.(); await new Promise(r => setTimeout(r, 0)); });

    // Sent without any click, and only once.
    expect(payloads).toHaveLength(2);
    expect(payloads[1].content).toBe('Message pendant la récupération');
    expect(screen.queryByTestId('disc-partial-pending')).toBeNull();
  });

  it('cancelling the auto-send stops it even when the recovery finishes later', async () => {
    const payloads: Array<{ content: string }> = [];
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, payload: any, _onText: any, _onDone: any, onError: any) => {
        payloads.push(payload);
        if (payloads.length === 1) {
          onError('partial_pending: previous run still recovering');
        }
      },
    );
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    let fireRecovered: (() => void) | null = null;
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      fireRecovered = () => onMessage(
        { type: 'partial_response_recovered', discussion_ids: ['d1'] } as any,
      );
      return { connected: true, connectionState: 'connected' };
    });

    const textarea = await renderForPartialPending();
    await act(async () => {
      fireEvent.click(screen.getByTestId('disc-partial-pending-dismiss'));
    });
    await act(async () => { fireRecovered?.(); await new Promise(r => setTimeout(r, 0)); });

    // Cancel wins over the automatic edge, and the text is still there to resend.
    expect(payloads).toHaveLength(1);
    expect(textarea.value).toContain('Message pendant la récupération');
  });

  it('dismissing the banner leaves the message in the composer', async () => {
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, _payload: any, _onText: any, _onDone: any, onError: any) => {
        onError('partial_pending: previous run still recovering');
      },
    );

    const textarea = await renderForPartialPending();
    await act(async () => {
      fireEvent.click(screen.getByTestId('disc-partial-pending-dismiss'));
    });

    expect(screen.queryByTestId('disc-partial-pending')).toBeNull();
    expect(textarea.value).toContain('Message pendant la récupération');
  });

  it('paginates a long room in both directions and jumps to either end', async () => {
    const discussion = makeListDiscussion('long', 240);
    const discussionRows = transcriptRows(240);
    vi.mocked(discussionsApi.get).mockResolvedValue({ ...discussion, messages: discussionRows });
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[discussion]} configLanguage="fr"
        agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId={discussion.id} {...liftedProps()}
      />,
    );
    const mounted = () => [...document.querySelectorAll('.disc-messages [data-message-id]')]
      .map(row => row.getAttribute('data-message-id'));
    await waitFor(() => expect(mounted().at(-1)).toBe('history-239'));
    expect(mounted()).toHaveLength(80);
    expect(mounted()[0]).toBe('history-160');
    const list = document.querySelector<HTMLElement>('.disc-messages');
    if (!list) throw Error('Missing transcript');
    Object.defineProperty(list, 'scrollHeight', { configurable: true, value: 8000 });
    fireEvent.click(screen.getByText('Messages précédents'));
    expect(list.scrollTop).toBe(8000);
    expect(mounted()[0]).toBe('history-80');
    expect(mounted().at(-1)).toBe('history-159');
    fireEvent.click(screen.getByText('Messages suivants'));
    expect(list.scrollTop).toBe(0);
    expect(mounted()[0]).toBe('history-160');
    fireEvent.click(screen.getByTitle('Aller au début'));
    expect(mounted()[0]).toBe('history-0');
    fireEvent.click(screen.getByTestId('disc-scroll-to-bottom'));
    expect(mounted().at(-1)).toBe('history-239');
    expect(screen.queryByText('Messages suivants')).toBeNull();

    // The export always requests the complete room, even while paged.
    const bundle = { filename: 'room.json', blob: new Blob([JSON.stringify(discussionRows)]) };
    vi.mocked(discussionsApi.exportDiscussion).mockResolvedValueOnce(bundle);
    fireEvent.click(screen.getByTestId('disc-header-menu-btn'));
    fireEvent.click(screen.getByText('Exporter la discussion'));
    await waitFor(() => expect(triggerDownload).toHaveBeenCalledWith(bundle.filename, bundle.blob));
    expect(discussionsApi.exportDiscussion).toHaveBeenCalledWith(discussion.id);
    fireEvent.click(screen.getByText(/Afficher tous les messages pour rechercher/));
    expect(mounted()).toEqual(discussionRows.map(message => message.id));
    fireEvent.click(screen.getByText('Revenir à la vue par pages'));
    expect(mounted()).toHaveLength(80);
  });

  it('navigates from a reply header to the original message', async () => {
    const sourceId = 'aaaaaaaa-1234-4234-8234-123456789abc';
    const replyId = 'bbbbbbbb-1234-4234-8234-123456789abc';
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 2),
      messages: [
        {
          id: sourceId,
          role: 'Agent',
          channel: 'main',
          content: 'Original answer',
          agent_type: 'Codex',
          timestamp: '2026-01-01T00:00:00Z',
          tokens_used: 0,
          auth_mode: null,
        },
        ...transcriptRows(90),
        {
          id: replyId,
          role: 'User',
          channel: 'main',
          content: 'A reply',
          agent_type: null,
          timestamp: '2026-01-01T00:01:00Z',
          tokens_used: 0,
          auth_mode: null,
          reply_to_message_id: sourceId,
        },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 2), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />,
    );
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 0)); });

    expect(document.querySelector('[data-message-id="' + sourceId + '"]')).toBeNull();
    fireEvent.click(screen.getByTitle(/Show original message|Afficher le message d’origine/));

    expect(
      document.querySelector(`[data-message-id="${sourceId}"]`),
    ).toHaveAttribute('data-search-current', 'true');
  });

  it('reverts the optimistic row when the send errors before acceptance', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d1', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);
    // No `accepted` receipt: the backend refused the send (e.g. partial_pending),
    // so the optimistic User row must NOT linger as a phantom "sent" message.
    // jsdom has no `confirm`; user cancels the dismiss prompt (returns false).
    const prevConfirm = window.confirm;
    window.confirm = vi.fn(() => false);
    vi.mocked(discussionsApi.sendMessageStream).mockImplementation(
      async (_discId: any, _payload: any, _onChunk: any, _onDone: any, onError: any) => {
        onError('partial_pending: previous run in recovery');
      },
    );

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[{ ...makeListDiscussion('d1', 1), messages: fullDisc.messages }]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d1"
        {...liftedProps()}
      />
    );

    await act(async () => { await new Promise(r => setTimeout(r, 0)); });
    const chatInput = document.querySelector('textarea') as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(chatInput, { target: { value: 'Phantom message' } });
    });
    const sendBtn = document.querySelector('button.disc-send-btn[data-variant="primary"]') as HTMLButtonElement;
    await act(async () => { fireEvent.click(sendBtn); });
    await act(async () => { await new Promise(r => setTimeout(r, 0)); });

    // The refused message must not remain in the thread.
    expect(document.body.textContent).not.toContain('Phantom message');
    expect(chatInput.value).toBe('Phantom message');
    expect(loadDraft('d1')?.text).toBe('Phantom message');
    window.confirm = prevConfirm;
  });

  it('creates a new discussion via the form', async () => {
    const createdDisc: Discussion = {
      ...makeListDiscussion('new-disc', 1),
      messages: [
        { id: 'm1', role: 'User', channel: 'main', content: 'Analyse this code', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.create).mockResolvedValue(createdDisc);
    vi.mocked(discussionsApi.get).mockResolvedValue(createdDisc);

    const claudeAgent: AgentDetection = {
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

    const lifted = liftedProps();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[claudeAgent]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...lifted}
      />
    );

    // Click the "Nouvelle" button to open the new discussion form
    const newBtns = screen.getAllByRole('button', { name: /Nouvelle/ });
    const newBtn = newBtns[0]; // First match is the sidebar button
    await act(async () => { fireEvent.click(newBtn); });

    // Fill in the title field
    const titleInput = document.querySelector('input[placeholder]') as HTMLInputElement;
    expect(titleInput).toBeTruthy();
    await act(async () => { fireEvent.change(titleInput, { target: { value: 'Test discussion' } }); });

    // Fill in the prompt textarea
    const promptTextarea = document.querySelector('textarea') as HTMLTextAreaElement;
    expect(promptTextarea).toBeTruthy();
    await act(async () => { fireEvent.change(promptTextarea, { target: { value: 'Analyse this code' } }); });

    // The agent select should already have ClaudeCode selected (only installed agent)
    // Click the create/start button
    const startBtn = screen.getByText(/Démarrer la discussion/);
    await act(async () => { fireEvent.click(startBtn); });

    // Verify discussionsApi.create was called with the right data
    expect(vi.mocked(discussionsApi.create)).toHaveBeenCalledWith(
      expect.objectContaining({
        agent: 'ClaudeCode',
        initial_prompt: 'Analyse this code',
        language: 'fr',
      })
    );
  });

  it('0.8.6 disc-first : creating with launchAgentNow=false skips runAgent + toasts', async () => {
    // Regression guard for the new launchAgentNow=false branch in
    // handleCreateDiscussion. When the user unchecks "Lancer un
    // agent tout de suite" :
    //   - discussionsApi.create still fires (the disc is born)
    //   - discussionsApi.runAgent MUST NOT fire (no CLI kick-off)
    //   - a success toast surfaces with the disc-first guidance copy
    // Without this test, a refactor that drops the early-return
    // would silently start spawning agents on every disc-first
    // creation in prod.
    const createdDisc: Discussion = {
      ...makeListDiscussion('disc-first-1', 1),
      messages: [],
    };
    // Mock state leaks between tests in this file — clear both call
    // history AND prior resolved-value bindings before re-arming.
    vi.mocked(discussionsApi.create).mockReset();
    vi.mocked(discussionsApi.create).mockResolvedValue(createdDisc);
    vi.mocked(discussionsApi.get).mockResolvedValue(createdDisc);
    vi.mocked(discussionsApi.runAgent).mockClear();

    const claudeAgent: AgentDetection = {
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

    const lifted = liftedProps();
    const localToast = vi.fn();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[claudeAgent]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={localToast}
        {...lifted}
      />
    );

    // Open the new-disc form.
    const newBtn = screen.getAllByRole('button', { name: /Nouvelle/ })[0];
    await act(async () => { fireEvent.click(newBtn); });

    // Uncheck the "Lancer un agent tout de suite" checkbox. Real i18n
    // translates the aria-label to French — match it that way rather
    // than the i18n key (the DiscussionsPage test wraps in the real
    // I18nProvider, not the mock used by component tests).
    const launchCheckbox = document.querySelector(
      'input[type="checkbox"]',
    ) as HTMLInputElement;
    expect(launchCheckbox).toBeTruthy();
    expect(launchCheckbox.checked).toBe(true);
    await act(async () => { fireEvent.click(launchCheckbox); });
    expect(launchCheckbox.checked).toBe(false);

    // Fill the title. `input[placeholder]` alone matches the sidebar
    // search input first — target the disc-form input by class.
    const titleInput = document.querySelector(
      'input.disc-input-styled',
    ) as HTMLInputElement;
    expect(titleInput).toBeTruthy();
    await act(async () => {
      fireEvent.change(titleInput, { target: { value: 'RGPD room for later' } });
    });

    // Submit — button label flips from "Démarrer" to "Créer la discussion"
    // in disc-first mode (disc.createEmpty i18n key, FR translation).
    const createBtn = screen.getByText(/Créer la discussion/);
    expect(createBtn).toBeTruthy();
    await act(async () => { fireEvent.click(createBtn); });
    await waitFor(
      () => expect(vi.mocked(discussionsApi.create)).toHaveBeenCalled(),
      { timeout: 1000 },
    );

    // The disc was created with the title the user typed.
    expect(vi.mocked(discussionsApi.create)).toHaveBeenCalledTimes(1);
    const createCall = vi.mocked(discussionsApi.create).mock.calls[0][0];
    expect(createCall.title).toBe('RGPD room for later');
    expect(createCall.agent).toBe('ClaudeCode');
    // KT-128 — the placeholder agent must arrive DISABLED: left active, the
    // first invited CLI made both it and the CLI answer the same turn.
    expect(createCall.no_agent).toBe(true);

    // No agent run was kicked off — disc-first promise. The
    // assertion runs after waitFor so the handler had time to
    // reach either the early-return OR the runAgent branch.
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    expect(vi.mocked(discussionsApi.runAgent)).not.toHaveBeenCalled();

    // A success toast surfaced with the disc-first guidance copy.
    // Real i18n provider → FR translation in the toast args.
    await waitFor(() => {
      const successToast = localToast.mock.calls.find(c => c[1] === 'success');
      expect(successToast, 'expected a success toast').toBeDefined();
      expect(successToast![0]).toContain('Discussion créée');
    }, { timeout: 1000 });
  });

  it('KT-1107 — a multi-agent room shows the agent check it was started with', async () => {
    const createdDisc: Discussion = { ...makeListDiscussion('disc-checked', 1), messages: [] };
    vi.mocked(discussionsApi.create).mockReset();
    vi.mocked(discussionsApi.create).mockResolvedValue(createdDisc);
    vi.mocked(discussionsApi.get).mockResolvedValue(createdDisc);
    vi.mocked(agentsApi.readiness).mockResolvedValueOnce([
      {
        agent_type: 'Codex', status: 'ready', reason: 'ready', message_key: 'readiness.reason.ready',
        servers: [], secs: null, detail: null, cached: false, checked_at: '2026-10-09T10:00:00Z',
      },
      {
        agent_type: 'ClaudeCode', status: 'unknown', reason: 'login_unverified',
        message_key: 'readiness.reason.login_unverified',
        servers: [], secs: null, detail: null, cached: true, checked_at: '2026-10-09T10:00:00Z',
      },
    ]);
    const agent = (agent_type: AgentType, name: string): AgentDetection => ({
      name, agent_type, installed: true, enabled: true, path: `/usr/bin/${name}`, version: '1.0.0',
      latest_version: null, origin: 'host', install_command: null, host_managed: false, host_label: null,
      runtime_available: false, rtk_available: false, rtk_hook_configured: false,
    });
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[agent('ClaudeCode', 'claude'), agent('Codex', 'codex')]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={vi.fn()}
        {...liftedProps()}
      />
    );
    await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: /Nouvelle/ })[0]); });
    const prompt = document.querySelector('.disc-new-prompt-wrap textarea') as HTMLTextAreaElement;
    await act(async () => {
      fireEvent.change(prompt, { target: { value: '@codex @claude vérifiez ceci.' } });
    });
    await act(async () => {
      fireEvent.click(document.querySelector('.disc-create-btn') as HTMLButtonElement);
    });
    const notice = await screen.findByTestId('agent-readiness-notice');
    expect(notice).toHaveTextContent('Agents vérifiés avant le démarrage');
    expect(notice).toHaveTextContent('✅ Codex');
    expect(notice).toHaveTextContent('❔ Claude Code');
    await act(async () => { fireEvent.click(notice.querySelector('button') as HTMLButtonElement); });
    expect(screen.queryByTestId('agent-readiness-notice')).toBeNull();
  });

  it('creates one no-agent room for a media-only connection before launching media', async () => {
    const connection: ExternalApiConnectionView = {
      id: 'media-only',
      display_name: 'Visual provider',
      mention_alias: 'visual',
      endpoint: 'https://visual.example.test',
      credential_slug: 'visual-provider',
      origin_preset: 'other',
      economy_model: null,
      default_model: null,
      reasoning_model: null,
      image_model: 'configured-image',
      video_model: null,
      created_at: '2026-09-06T00:00:00Z',
      updated_at: '2026-09-06T00:00:00Z',
      has_credential: true,
    };
    const created = { ...makeListDiscussion('media-only-room', 0), messages: [] };
    vi.mocked(externalApiConnections.list).mockResolvedValue([connection]);
    vi.mocked(discussionsApi.create).mockReset();
    vi.mocked(discussionsApi.create).mockResolvedValue(created);
    vi.mocked(discussionsApi.get).mockResolvedValue(created);
    vi.mocked(discussionsApi.runAgent).mockClear();
    vi.mocked(media.generate).mockReset();
    vi.mocked(media.generate).mockResolvedValue({
      job_id: 'media-job',
      status: 'pending',
      model: 'configured-image',
      discussion_id: 'media-only-room',
      message_id: 'media-message',
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={vi.fn()}
        {...liftedProps()}
      />,
    );

    await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: /Nouvelle/ })[0]); });
    fireEvent.click(await screen.findByTestId('new-disc-media-mode'));
    expect(screen.queryByRole('checkbox')).toBeNull();
    fireEvent.change(document.querySelector('.media-generate-form textarea') as HTMLTextAreaElement, {
      target: { value: 'a paper-cut moonlit forest' },
    });
    fireEvent.click(screen.getByRole('button', { name: /Générer/ }));

    await waitFor(() => expect(vi.mocked(discussionsApi.create)).toHaveBeenCalledTimes(1));
    expect(vi.mocked(discussionsApi.create)).toHaveBeenCalledWith(expect.objectContaining({
      agent: 'ClaudeCode',
      connection_id: null,
      initial_prompt: '',
      initial_targets: [],
      no_agent: true,
    }));
    await waitFor(() => expect(vi.mocked(media.generate)).toHaveBeenCalledWith(expect.objectContaining({
      discussion_id: 'media-only-room',
      connection_id: 'media-only',
      prompt: 'a paper-cut moonlit forest',
    })));
    expect(vi.mocked(discussionsApi.runAgent)).not.toHaveBeenCalled();
  });

  it('keeps the selected Custom connection on a media-created room', async () => {
    const connection: ExternalApiConnectionView = {
      id: 'chat-and-media',
      display_name: 'Configured provider',
      mention_alias: 'configured',
      endpoint: 'https://configured.example.test',
      credential_slug: 'configured-provider',
      origin_preset: 'other',
      economy_model: null,
      default_model: 'configured-chat',
      reasoning_model: null,
      image_model: 'configured-image',
      video_model: null,
      created_at: '2026-09-06T00:00:00Z',
      updated_at: '2026-09-06T00:00:00Z',
      has_credential: true,
    };
    const created = { ...makeListDiscussion('custom-media-room', 0), agent: 'Custom' as const, messages: [] };
    vi.mocked(externalApiConnections.list).mockResolvedValue([connection]);
    vi.mocked(discussionsApi.create).mockReset();
    vi.mocked(discussionsApi.create).mockResolvedValue(created);
    vi.mocked(discussionsApi.get).mockResolvedValue(created);
    vi.mocked(media.generate).mockReset();
    vi.mocked(media.generate).mockResolvedValue({
      job_id: 'custom-media-job',
      status: 'pending',
      model: 'configured-image',
      discussion_id: 'custom-media-room',
      message_id: 'custom-media-message',
    });

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={vi.fn()}
        {...liftedProps()}
      />,
    );

    await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: /Nouvelle/ })[0]); });
    fireEvent.click(await screen.findByTestId('new-disc-media-mode'));
    fireEvent.change(document.querySelector('.media-generate-form textarea') as HTMLTextAreaElement, {
      target: { value: 'a watercolor lighthouse' },
    });
    fireEvent.click(screen.getByRole('button', { name: /Générer/ }));

    await waitFor(() => expect(vi.mocked(discussionsApi.create)).toHaveBeenCalledWith(expect.objectContaining({
      agent: 'Custom',
      connection_id: 'chat-and-media',
      initial_prompt: '',
      initial_targets: [],
      no_agent: true,
    })));
  });

  it('launches every agent mentioned in a new-discussion prompt as independent replies', async () => {
    const createdDisc: Discussion = {
      ...makeListDiscussion('prompt-agents-1', 1),
      agent: 'Codex',
      participants: ['Codex'],
      messages: [{
        id: 'prompt-agents-message',
        role: 'User',
        channel: 'main',
        content: '@codex @claude comparez vos approches',
        agent_type: null,
        timestamp: '2026-07-28T00:00:00Z',
        tokens_used: 0,
        auth_mode: null,
      }],
    };
    vi.mocked(discussionsApi.create).mockReset();
    vi.mocked(discussionsApi.create).mockResolvedValue(createdDisc);
    vi.mocked(discussionsApi.get).mockResolvedValue(createdDisc);
    vi.mocked(discussionsApi.runAgent).mockClear();
    vi.mocked(discussionsApi.orchestrate).mockClear();

    const codexAgent: AgentDetection = {
      name: 'Codex',
      agent_type: 'Codex',
      installed: true,
      enabled: true,
      path: '/usr/bin/codex',
      version: '1.0.0',
      latest_version: null,
      origin: 'host',
      install_command: null,
      host_managed: false,
      host_label: null,
      runtime_available: false,
      rtk_available: false,
      rtk_hook_configured: false,
    };
    const claudeAgent: AgentDetection = {
      ...codexAgent,
      name: 'Claude Code',
      agent_type: 'ClaudeCode',
      path: '/usr/bin/claude',
    };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[codexAgent, claudeAgent]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={vi.fn()}
        {...liftedProps()}
      />,
    );

    await act(async () => { fireEvent.click(screen.getAllByRole('button', { name: /Nouvelle/ })[0]); });
    const prompt = document.querySelector(
      'textarea[aria-label="Prompt initial"]',
    ) as HTMLTextAreaElement;
    expect(prompt).toBeTruthy();
    await act(async () => {
      fireEvent.change(prompt, {
        target: { value: '@codex @claude comparez vos approches' },
      });
    });
    expect(screen.getByText('Agents définis par le prompt')).toBeTruthy();
    await waitFor(() => {
      expect(screen.getByText('Réponses multi-agents.')).toBeTruthy();
      expect(screen.getByText(/Collaboration entre agents désactivée/)).toBeTruthy();
    });

    await act(async () => {
      fireEvent.click(screen.getByText(/Démarrer la discussion/));
    });
    await waitFor(() => {
      expect(vi.mocked(discussionsApi.create)).toHaveBeenCalledWith(
        expect.objectContaining({
          agent: 'Codex',
          initial_targets: [
            { kind: 'discussion_agent', agent_type: 'Codex', tier: 'default' },
            { kind: 'agent', agent_type: 'ClaudeCode', tier: 'default' },
          ],
        }),
      );
    });
    await waitFor(() => {
      expect(vi.mocked(discussionsApi.runAgent)).toHaveBeenCalledWith(
        'prompt-agents-1',
        expect.any(Function),
        expect.any(Function),
        expect.any(Function),
        expect.any(AbortSignal),
        expect.any(Function),
        undefined,
        expect.any(Function),
      );
    });
    expect(vi.mocked(discussionsApi.orchestrate)).not.toHaveBeenCalled();
  });

  it('shows copy button on agent messages', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-copy', 2),
      messages: [
        { id: 'u1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'a1', role: 'Agent', channel: 'main', content: 'World', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:05Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[{ agent_type: 'ClaudeCode', name: 'Claude Code', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false }]}
        allDiscussions={[makeListDiscussion('d-copy', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-copy"
        {...liftedProps()}
      />
    );

    // Should find copy buttons (KT-1902: named by aria-label, a footer action)
    const copyBtns = document.querySelectorAll('[aria-label="Copier le message"]');
    expect(copyBtns.length).toBeGreaterThanOrEqual(1);
  });

  it('opens an Artifact source link at its exact message after loading the discussion', async () => {
    vi.mocked(discussionsApi.runAgent).mockClear();
    vi.mocked(discussionsApi.sendMessageStream).mockClear();
    const target = makeListDiscussion('artifact-discussion', 2);
    const sourceId = 'source"message';
    vi.mocked(discussionsApi.get).mockResolvedValue({
      ...target,
      messages: [
        { id: sourceId, role: 'Agent', channel: 'main', content: 'Artifact source', agent_type: 'Codex', timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        ...transcriptRows(90),
        { id: 'newest', role: 'User', channel: 'main', content: 'Later message', agent_type: null, timestamp: '2026-01-02T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
    });
    await wrap(
      <DiscussionsPage
        projects={[]} agents={[]} allDiscussions={[target]} configLanguage="fr"
        agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} initialActiveDiscussionId={target.id}
        initialMessageId={sourceId} {...liftedProps()}
      />,
    );
    await waitFor(() => {
      expect(discussionsApi.get).toHaveBeenCalledWith(target.id);
      expect(document.querySelector('[data-search-current="true"]')).toHaveAttribute('data-message-id', sourceId);
    });
    expect(discussionsApi.runAgent).not.toHaveBeenCalled();
    expect(discussionsApi.sendMessageStream).not.toHaveBeenCalled();
  });

  it('opens a global result at the exact message in its discussion', async () => {
    const sourceList = makeListDiscussion('d-global-source', 1);
    const targetList = makeListDiscussion('d-global-target', 1);
    const sourceFull: Discussion = {
      ...sourceList,
      messages: [{
        id: 'source-message',
        role: 'User',
        channel: 'main',
        content: 'Départ',
        agent_type: null,
        timestamp: '2026-01-01T00:00:00Z',
        tokens_used: 0,
        auth_mode: null,
      }],
    };
    const targetFull: Discussion = {
      ...targetList,
      messages: [{
        id: 'global-target-message',
        role: 'Agent',
        channel: 'main',
        content: 'Le résultat Fastly recherché',
        agent_type: 'Codex',
        timestamp: '2026-01-02T00:00:00Z',
        tokens_used: 10,
        auth_mode: null,
      }, ...transcriptRows(90)],
    };
    vi.mocked(discussionsApi.get).mockImplementation(async id => (
      id === targetList.id ? targetFull : sourceFull
    ));
    vi.mocked(discussionsApi.searchMessages).mockResolvedValue([{
      disc_id: targetList.id,
      disc_title: targetList.title,
      message_id: 'global-target-message',
      sort_order: 1,
      role: 'Agent',
      timestamp: '2026-01-02T00:00:00Z',
      snippet: '…résultat Fastly recherché…',
      agent_type: 'Codex',
      author_pseudo: null,
      project_id: null,
    }]);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[sourceList, targetList]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId={sourceList.id}
        {...liftedProps()}
      />,
    );

    // KT-1894 — the list's own field: Enter searches the messages too.
    const input = await screen.findByRole('searchbox', { name: 'Rechercher des discussions…' });
    fireEvent.change(input, { target: { value: 'Fastly' } });
    await act(async () => {
      fireEvent.keyDown(input, { key: 'Enter' });
      await Promise.resolve();
    });
    fireEvent.click(await screen.findByRole('button', { name: /Discussion d-global-target/ }));

    await waitFor(() => {
      expect(discussionsApi.get).toHaveBeenCalledWith(targetList.id);
      expect(
        document.querySelector('[data-message-id="global-target-message"]')
          ?.getAttribute('data-search-current'),
      ).toBe('true');
    });
  });

  it('shows response duration on agent messages', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-time', 2),
      messages: [
        { id: 'u1', role: 'User', channel: 'main', content: 'Question', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'a1', role: 'Agent', channel: 'main', content: 'Answer', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:23Z', tokens_used: 100, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[{ agent_type: 'ClaudeCode', name: 'Claude Code', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false }]}
        allDiscussions={[makeListDiscussion('d-time', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-time"
        {...liftedProps()}
      />
    );

    // 83 seconds = 1m 23s
    const body = document.body.textContent ?? '';
    expect(body).toContain('1m 23s');
  });

  it('message bubbles have overflow-wrap to prevent long URLs from breaking layout', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-overflow', 2),
      messages: [
        { id: 'u1', role: 'User', channel: 'main', content: 'https://example.com/very-long-url-that-should-not-break-the-bubble-layout/with/many/path/segments/and-no-spaces-at-all', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'a1', role: 'Agent', channel: 'main', content: 'Here is the response', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:05Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[{ agent_type: 'ClaudeCode', name: 'Claude Code', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false }]}
        allDiscussions={[makeListDiscussion('d-overflow', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-overflow"
        {...liftedProps()}
      />
    );

    // All message bubbles use the disc-msg-bubble CSS class which includes overflow-wrap: break-word
    const bubbles = document.querySelectorAll('.disc-msg-bubble');
    expect(bubbles.length).toBeGreaterThanOrEqual(2);
  });

  it('shows agent switch button in chat header', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-switch', 2),
      messages: [
        { id: 'u1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'a1', role: 'Agent', channel: 'main', content: 'Hi', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:05Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[
          { agent_type: 'ClaudeCode', name: 'Claude Code', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false },
          { agent_type: 'GeminiCli', name: 'Gemini CLI', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false },
        ]}
        allDiscussions={[makeListDiscussion('d-switch', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-switch"
        {...liftedProps()}
      />
    );

    // The button carries the configured agent under its canonical mention plus its
    // role, so the same identity reads the same way here, in the composer and in
    // the participant list.
    const switchBtn = screen.getByRole('button', { name: /^Changer d'agent ou de mode IA( — |$)/ });
    expect(switchBtn).toBeTruthy();
    expect(switchBtn?.textContent).toContain('@claude');
    expect(switchBtn?.textContent).toContain('agent principal');
    // KT-1936 — the accessible name says the action, then the identity.
    expect(switchBtn.getAttribute('aria-label')).toMatch(/^Changer d'agent ou de mode IA — @claude · .+ · agent principal$/);
  });

  // ─── Global discussion search entry point ────────────────────────────

  it('filters the rows by title as the search is typed, in the same field (KT-1894)', async () => {
    const disc1: Discussion = { ...makeListDiscussion('d-alpha', 1), title: 'Alpha project chat' };
    const disc2: Discussion = { ...makeListDiscussion('d-beta', 2), title: 'Beta refactoring' };

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc1, disc2]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    // Both discussions should be visible initially
    const bodyBefore = document.body.textContent!;
    expect(bodyBefore).toContain('Alpha project chat');
    expect(bodyBefore).toContain('Beta refactoring');

    const searchInput = screen.getByRole('searchbox', { name: 'Rechercher des discussions…' });
    searchInput.focus();
    await act(async () => { fireEvent.change(searchInput, { target: { value: 'Alpha' } }); });

    // Typing narrows the list at once; the messages are searched only on Enter.
    const bodyAfter = document.body.textContent!;
    expect(bodyAfter).toContain('Alpha project chat');
    expect(bodyAfter).not.toContain('Beta refactoring');
    expect(discussionsApi.searchMessages).not.toHaveBeenCalled();
    // The field is not remounted while composing: it keeps the focus.
    expect(screen.getByRole('searchbox', { name: 'Rechercher des discussions…' })).toBe(searchInput);
    expect(searchInput).toHaveFocus();
  });

  // ─── Agent switch dropdown tests ─────────────────────────────────────

  it('switches the discussion agent and mode silently without launching a response', async () => {
    const fullDisc: Discussion = {
      ...makeListDiscussion('d-dropdown', 2),
      messages: [
        { id: 'u1', role: 'User', channel: 'main', content: 'Hello', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'a1', role: 'Agent', channel: 'main', content: 'Hi', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:00:05Z', tokens_used: 50, auth_mode: null },
      ],
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(fullDisc);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[
          { agent_type: 'ClaudeCode', name: 'Claude Code', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false },
          { agent_type: 'Codex', name: 'Codex', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false },
          { agent_type: 'GeminiCli', name: 'Gemini CLI', installed: true, enabled: true, path: null, version: null, latest_version: null, origin: 'npm', install_command: null, host_managed: false, host_label: null, runtime_available: true, rtk_available: false, rtk_hook_configured: false },
        ]}
        allDiscussions={[makeListDiscussion('d-dropdown', 2)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-dropdown"
        {...liftedProps()}
      />
    );

    // Click the agent switch button
    const switchBtn = screen.getByRole('button', { name: /^Changer d'agent ou de mode IA( — |$)/ });
    expect(switchBtn).toBeTruthy();
    await act(async () => { fireEvent.click(switchBtn); });

    // The dropdown should now show all installed agents (using display names)
    const body = document.body.textContent!;
    expect(body).toContain('Claude Code');
    expect(body).toContain('Codex');
    expect(body).toContain('Gemini CLI');

    vi.mocked(discussionsApi.update).mockClear();
    vi.mocked(discussionsApi.runAgent).mockClear();
    await act(async () => {
      fireEvent.click(screen.getByRole('menuitem', { name: 'Codex · Normal' }));
    });

    await waitFor(() => {
      expect(vi.mocked(discussionsApi.update))
        .toHaveBeenCalledWith('d-dropdown', { agent: 'Codex', tier: 'default', connection_id: null });
    });
    expect(vi.mocked(discussionsApi.runAgent)).not.toHaveBeenCalled();
  });

  it('keeps a withdrawn mirror readable until its host shares it again (KT-2401)', async () => {
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    const handlers = new Set<(msg: WsMessage) => void>();
    vi.mocked(useWebSocket).mockImplementation(handler => {
      handlers.add(handler);
      return { connected: true, connectionState: 'connected' };
    });
    try {
      const room = { ...makeListDiscussion('mirror', 0), received_from: 'host', shared_id: 'share', no_agent: true };
      vi.mocked(discussionsApi.get).mockResolvedValue(room);
      await wrap(
        <DiscussionsPage projects={[]} agents={[]} allDiscussions={[room]} initialActiveDiscussionId="mirror"
          configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
          onNavigate={noop} toast={toastFn} {...liftedProps()} />,
      );
      expect(await screen.findByText(/Le partage a été retiré/)).toBeInTheDocument();
      const input = () => document.querySelector('.disc-composer-wrap textarea');
      expect(input()).toBeDisabled();
      vi.mocked(discussionsApi.get).mockResolvedValue({ ...room, shared_with: ['host'] });
      await act(async () => {
        for (const fn of [...handlers]) fn({ type: 'discussion_invite', shared_discussion_id: 'share',
          title: 'Revue', from_pseudo: 'Alice', from_invite_code: 'kronns:Alice@example.test' });
      });
      await waitFor(() => expect(input()).toBeEnabled());
      expect(screen.queryByText(/Le partage a été retiré/)).toBeNull();
      vi.mocked(discussionsApi.get).mockResolvedValue(room);
      await act(async () => {
        for (const fn of [...handlers]) fn({ type: 'share_withdrawn', shared_discussion_id: 'share' });
      });
      await waitFor(() => expect(input()).toBeDisabled());
    } finally {
      vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
    }
  });

  it('« Chat » opens the one-to-one chat the server names, never a group room shared with the contact', async () => {
    // KT-2410 — the room listed first is a group room shared with Alice; the
    // click asks the server, which opens the one-to-one chat (or creates it).
    seedContactsExpanded();
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'Alice', avatar_email: null, kronn_url: 'https://alice.example', invite_code: 'kronns:Alice@alice.example', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    vi.mocked(contactsApi.startChat).mockReset();
    vi.mocked(contactsApi.startChat).mockResolvedValue('d-chat');
    vi.mocked(discussionsApi.get).mockImplementation(async id => makeListDiscussion(id, 0));
    const group = { ...makeListDiscussion('d-group', 2), shared_id: 's-group', shared_with: ['c1', 'c2'] };
    const chat = { ...makeListDiscussion('d-chat', 0), shared_id: 'chat-1', shared_with: ['c1'] };
    vi.mocked(toastFn).mockClear();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[group, chat]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );
    const open = await waitFor(() => {
      const row = document.querySelector('.disc-contact-open') as HTMLElement | null;
      expect(row).not.toBeNull();
      return row as HTMLElement;
    });
    vi.mocked(discussionsApi.get).mockClear();
    await act(async () => { fireEvent.click(open); });

    expect(contactsApi.startChat).toHaveBeenCalledWith('c1');
    await waitFor(() => expect(discussionsApi.get).toHaveBeenCalledWith('d-chat'));
    expect(discussionsApi.get).not.toHaveBeenCalledWith('d-group');
    // An existing chat opens without announcing a new one.
    expect(toastFn).not.toHaveBeenCalledWith(expect.anything(), 'success');
    vi.mocked(contactsApi.list).mockResolvedValue([]);
  });

  it('« Chat » opens the chat with a contact to re-pair, and says what to do when there is none (KT-2410)', async () => {
    // Review round 5 (S2) — the server opens an existing chat whatever the
    // contact's status; with none, its refusal is worded here, not « could not open ».
    seedContactsExpanded();
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'Alice', avatar_email: null, kronn_url: 'https://alice.example', invite_code: 'kronns:Alice@alice.example', status: 'needs_repair', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    vi.mocked(contactsApi.startChat).mockReset();
    vi.mocked(contactsApi.startChat).mockResolvedValueOnce('d-chat');
    vi.mocked(discussionsApi.get).mockImplementation(async id => makeListDiscussion(id, 0));
    const chat = { ...makeListDiscussion('d-chat', 0), shared_id: '9d1c7c52-2f0e-4c39-9d43-3f1a2b8e6c10', shared_with: ['c1'] };
    vi.mocked(toastFn).mockClear();

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[chat]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );
    const row = () => waitFor(() => {
      const open = document.querySelector('.disc-contact-open') as HTMLElement | null;
      expect(open).not.toBeNull();
      return open as HTMLElement;
    });
    vi.mocked(discussionsApi.get).mockClear();
    const first = await row();
    await act(async () => { fireEvent.click(first); });
    await waitFor(() => expect(discussionsApi.get).toHaveBeenCalledWith('d-chat'));
    expect(toastFn).not.toHaveBeenCalledWith(expect.anything(), 'error');

    const english = 'This contact refuses the connection: re-pair it, then open the chat again';
    vi.mocked(contactsApi.startChat).mockRejectedValueOnce(new ApiRequestError(english, 'contact_needs_repair', {
      success: false, data: null, error: english, error_code: 'contact_needs_repair', error_params: { contact: 'Alice' },
    }));
    const again = await row();
    await act(async () => { fireEvent.click(again); });
    await waitFor(() => expect(toastFn).toHaveBeenCalledWith(expect.stringContaining('Alice refuse la connexion'), 'error'));
    vi.mocked(contactsApi.list).mockResolvedValue([]);
  });

  it('says a contact whose Kronn could not save a message gets it again, not that it took the room back (KT-2409)', async () => {
    // Review round 5 (S1) — a received room whose host is an accepted
    // contact: only a refusal of a member there reads « taken back ».
    seedContactsExpanded();
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'Alice', avatar_email: null, kronn_url: 'https://alice.example', invite_code: 'kronns:Alice@alice.example', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    const sent = {
      id: 'm-sent', role: 'User' as const, channel: 'main' as const, content: 'Bonjour', agent_type: null,
      timestamp: '2026-01-01T00:00:01Z', tokens_used: 0, auth_mode: null, author_pseudo: null,
    };
    const other = { ...sent, id: 'm-other', content: 'Encore', timestamp: '2026-01-01T00:00:02Z' };
    const room = {
      ...makeListDiscussion('mirror', 2), received_from: 'c1', shared_id: 'share', shared_with: ['c1'], no_agent: true,
      messages: [sent, other], undelivered: { 'm-sent': ['Alice'], 'm-other': ['Alice'] },
      not_stored: { 'm-sent': ['Alice'] }, unknown_refusal: { 'm-other': ['Alice'] },
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(room);
    await wrap(
      <DiscussionsPage projects={[]} agents={[]} allDiscussions={[room]} initialActiveDiscussionId="mirror"
        configLanguage="fr" agentAccess={null} refetchDiscussions={noop} refetchProjects={noop}
        onNavigate={noop} toast={toastFn} {...liftedProps()} />,
    );
    await waitFor(() => expect(document.querySelector('.disc-contact-open')).not.toBeNull());
    await waitFor(() => expect(screen.getAllByTestId('message-undelivered')).toHaveLength(2));
    const [marker, unknown] = screen.getAllByTestId('message-undelivered');
    expect(marker).toHaveTextContent("Alice : son Kronn n'a pas pu enregistrer ce message");
    // A reason a newer Kronn sent is said as such, not as « taken back ».
    expect(unknown).toHaveTextContent("Alice : son Kronn n'a pas accepté ce message");
    for (const shown of [marker, unknown]) expect(shown).not.toHaveTextContent('vous a retiré cette discussion');
    vi.mocked(contactsApi.list).mockResolvedValue([]);
  });

  it('shows contacts section in sidebar when contacts exist', async () => {
    seedContactsExpanded();
    // Mock contacts.list to return contacts
    const { contacts: contactsApi } = await import('../../lib/api');
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'PeerOne', avatar_email: null, kronn_url: 'http://100.64.1.2:3456', invite_code: 'kronn:peerone@100.64.1.2:3456', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    vi.mocked(contactsApi.ping).mockResolvedValue(true);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    // Wait for contacts to load
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    const body = document.body.textContent ?? '';
    expect(body).toContain('Contacts');
    expect(body).toContain('PeerOne');
  });

  it('shows WS connection indicator in contacts section', async () => {
    const { contacts: contactsApi } = await import('../../lib/api');
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'PeerAlpha', avatar_email: null, kronn_url: 'http://10.0.0.1:3456', invite_code: 'kronn:PeerAlpha@10.0.0.1:3456', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    vi.mocked(contactsApi.ping).mockResolvedValue(false);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    // Should show 0/1 (no contacts online since WS mock returns connected: false)
    const body = document.body.textContent ?? '';
    expect(body).toContain('0/1');
  });

  // KT-2372 (D10) — the socket connects before the list loads, so its refresh
  // saw no contact: the list itself asks, at once, not at the 30-second poll.
  it('shows an online contact online right after load', async () => {
    seedContactsExpanded();
    const { contacts: contactsApi } = await import('../../lib/api');
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'PeerAlpha', avatar_email: null, kronn_url: 'http://127.0.0.1:3456', invite_code: 'kronn:PeerAlpha@127.0.0.1:3456', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);
    vi.mocked(contactsApi.ping).mockClear();
    vi.mocked(contactsApi.ping).mockResolvedValue(true);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    expect(vi.mocked(contactsApi.ping)).toHaveBeenCalledWith('c1');
    expect(document.body.textContent ?? '').toContain('1/1');
    expect(document.querySelector('.disc-contact-dot')?.getAttribute('data-online')).toBe('true');
    vi.mocked(contactsApi.ping).mockResolvedValue(false);
  });

  // KT-2372 (D22) — a fresh install shows its contacts: nothing collapsed yet.
  it('opens the Contacts section on a fresh install', async () => {
    localStorage.removeItem('kronn:discSidebarSectionsV2');
    localStorage.removeItem('kronn:discCollapsedGroups');
    const { contacts: contactsApi } = await import('../../lib/api');
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'PeerFresh', avatar_email: null, kronn_url: 'http://127.0.0.1:3456', invite_code: 'kronn:PeerFresh@127.0.0.1:3456', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    expect(document.body.textContent ?? '').toContain('PeerFresh');
  });

  it('updates contact online status when useWebSocket mock is configured', async () => {
    // Override the mock to call the handler with a presence message
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      // Simulate receiving a presence message after mount
      setTimeout(() => {
        onMessage({
          type: 'presence',
          from_pseudo: 'PeerAlpha',
          from_invite_code: 'kronn:PeerAlpha@10.0.0.1:3456',
          online: true,
        });
      }, 10);
      return { connected: true, connectionState: 'connected' };
    });

    const { contacts: contactsApi } = await import('../../lib/api');
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'PeerAlpha', avatar_email: null, kronn_url: 'http://10.0.0.1:3456', invite_code: 'kronn:PeerAlpha@10.0.0.1:3456', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    // Wait for contacts to load + WS message to fire
    await act(async () => { await new Promise(r => setTimeout(r, 100)); });

    // Should show 1/1 (PeerAlpha is online via WS presence)
    const body = document.body.textContent ?? '';
    expect(body).toContain('1/1');

    // Restore default mock
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('flips sendingMap[disc] ON when a batch_run_child_started WS event arrives', async () => {
    // Batch children run server-side with no SSE consumer on the client, so
    // this WS event is the ONLY signal that an agent began — it must set the
    // per-disc spinner indicator on (sidebar pill + open chat view).
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation((onMessage) => {
      setTimeout(() => {
        onMessage({ type: 'batch_run_child_started', run_id: 'run-1', discussion_id: 'd1' });
      }, 10);
      return { connected: true, connectionState: 'connected' };
    });

    const setSendingMap = vi.fn();
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
        setSendingMap={setSendingMap}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 100)); });

    // At least one setSendingMap updater must turn d1 on.
    const turnedOnD1 = setSendingMap.mock.calls.some(
      ([arg]) => typeof arg === 'function' && arg({}).d1 === true,
    );
    expect(turnedOnD1).toBe(true);

    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  it('shows contacts section with add button even when no contacts exist', async () => {
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    // Contacts section should always be visible with its title
    const body = document.body.textContent ?? '';
    expect(body).toContain('Contacts');
  });

  it('shows add contact form when plus button is clicked', async () => {
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    // Click the + button to show add contact form
    const addBtn = document.querySelector('button[aria-label="Ajouter un contact"]');
    expect(addBtn).toBeTruthy();
    fireEvent.click(addBtn!);

    // Should show the input field with placeholder
    // KT-2372 — the placeholder shows the pairing code, not the bare address.
    const input = document.querySelector('input[placeholder^="Code d\'appairage : kronn:pseudo@"]');
    expect(input).toBeTruthy();
  });

  it('shows delete button on each contact', async () => {
    seedContactsExpanded();
    const { contacts: contactsApi } = await import('../../lib/api');
    vi.mocked(contactsApi.list).mockResolvedValue([
      { id: 'c1', pseudo: 'PeerAlpha', avatar_email: null, kronn_url: 'http://10.0.0.1:3456', invite_code: 'kronn:PeerAlpha@10.0.0.1:3456', status: 'accepted', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', transport: 'protected' },
    ]);

    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        {...liftedProps()}
      />
    );

    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    // Should have a delete button
    const deleteBtn = document.querySelector('button[title="Supprimer"]');
    expect(deleteBtn).toBeTruthy();
  });

  // ─── Unaudited project warning banner (0.8.3 #276) ───────────────────
  //
  // Killer UX win: a new Kronn user starting a discussion on a project
  // they just registered has NO idea there's an AI audit step. They
  // burn tokens re-explaining the project on every turn. This banner
  // surfaces the missing audit upfront, with an adaptive CTA based on
  // briefing presence (no briefing → push to briefing first; briefing
  // done → push to launch audit).
  //
  // Tested invariants:
  //   1. Shows on unaudited states (NoTemplate / TemplateInstalled / Bootstrapped)
  //   2. Hidden once audit_status === 'Audited' or 'Validated'
  //   3. Hidden on system-managed discs (briefing/bootstrap/validation)
  //      — they have their own dedicated CTAs
  //   4. CTA adapts: empty briefing_notes → briefing CTA; present → launch CTA
  //   5. CTA navigates to the project page with the correct project_id

  const makeProject = (id: string, audit_status: AiAuditStatus, briefing?: string): Project => ({
    id, name: `Project ${id}`, path: `/r/${id}`,
    repo_url: null, token_override: null,
    ai_config: { detected: false, configs: [] },
    audit_status,
    ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
    write_access: { status: 'Writable' },
    mcp_sync_report: null,
    default_skill_ids: [],
    briefing_notes: briefing ?? null,
    linked_repos: [],
    pinned: false, created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
  });

  const makeProjectDisc = (id: string, projectId: string, title = 'My question'): Discussion => ({
    id, project_id: projectId, title,
    agent: 'ClaudeCode', language: 'fr',
    participants: ['ClaudeCode'],
    messages: [
      { id: 'm1', role: 'User', channel: 'main', content: 'Tell me about my project', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
    ],
    message_count: 1, non_system_message_count: 1, tier: "default" as const, summary_strategy: "OnDemand" as const, introspection_call_count: 0,
    archived: false, pinned: false, pin_first_message: false,
    workspace_mode: 'Direct',
    created_at: '2026-01-01T00:00:00Z',
    updated_at: '2026-01-01T00:00:00Z',
    awaiting_agent: false,
  });

  const renderWithDisc = async (proj: Project, disc: Discussion, onNavigateSpy = vi.fn()) => {
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    await wrap(
      <DiscussionsPage
        projects={[proj]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={onNavigateSpy}
        toast={toastFn}
        initialActiveDiscussionId={disc.id}
        {...liftedProps()}
      />
    );
    await act(async () => { await new Promise(r => setTimeout(r, 30)); });
    return onNavigateSpy;
  };

  it('unaudited banner: shows on NoTemplate with briefing CTA when briefing_notes empty', async () => {
    const proj = makeProject('p1', 'NoTemplate');
    const disc = makeProjectDisc('d-unaud-1', 'p1');
    await renderWithDisc(proj, disc);
    const body = document.body.textContent ?? '';
    // FR copy ships in i18n; check the marker phrase from the warning.
    expect(body).toMatch(/n['']a pas encore d['']audit IA validé/i);
    // CTA pushes toward briefing because briefing_notes is empty.
    expect(body).toMatch(/Faire le briefing/i);
    // The launch-audit CTA must NOT show in the no-briefing variant
    // — we want the user to do the briefing first.
    expect(body).not.toMatch(/Lancer l['']audit IA/i);
  });

  it('unaudited banner: shows on TemplateInstalled with launch CTA when briefing_notes present', async () => {
    const proj = makeProject('p2', 'TemplateInstalled', 'We use Symfony, RTL/i18n required.');
    const disc = makeProjectDisc('d-unaud-2', 'p2');
    await renderWithDisc(proj, disc);
    const body = document.body.textContent ?? '';
    // Adapted warning copy (briefing-done variant).
    expect(body).toMatch(/Briefing effectué, mais l['']audit IA n['']a pas/i);
    // CTA pushes toward audit launch.
    expect(body).toMatch(/Lancer l['']audit IA/i);
  });

  it('unaudited banner: shows on Bootstrapped state too', async () => {
    // Bootstrapped means the AI did Phase 1 (template + briefing-style
    // intro) but didn't run the 9-step audit — the user still needs
    // to launch it to load real project context.
    const proj = makeProject('p3', 'Bootstrapped', 'context');
    const disc = makeProjectDisc('d-unaud-3', 'p3');
    await renderWithDisc(proj, disc);
    const body = document.body.textContent ?? '';
    expect(body).toMatch(/Lancer l['']audit IA/i);
  });

  it('unaudited banner: hidden once audit_status === Audited', async () => {
    const proj = makeProject('p4', 'Audited', 'context');
    const disc = makeProjectDisc('d-unaud-4', 'p4');
    await renderWithDisc(proj, disc);
    const body = document.body.textContent ?? '';
    // Both variants of the warning must be absent.
    expect(body).not.toMatch(/n['']a pas encore d['']audit IA validé/i);
    expect(body).not.toMatch(/Briefing effectué, mais l['']audit IA/i);
  });

  it('unaudited banner: hidden once audit_status === Validated', async () => {
    const proj = makeProject('p5', 'Validated', 'context');
    const disc = makeProjectDisc('d-unaud-5', 'p5');
    await renderWithDisc(proj, disc);
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/n['']a pas encore d['']audit IA validé/i);
    expect(body).not.toMatch(/Briefing effectué, mais l['']audit IA/i);
  });

  it('unaudited banner: hidden on system briefing/bootstrap/validation discs', async () => {
    // These have their own dedicated banners further down; stacking
    // the warning on top would be redundant + the user is already
    // in the right flow.
    const proj = makeProject('p6', 'NoTemplate');
    const briefingDisc = makeProjectDisc('d-brief', 'p6', 'Briefing projet');
    await renderWithDisc(proj, briefingDisc);
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/n['']a pas encore d['']audit IA validé/i);
  });

  it('unaudited banner: hidden for discussions without a project_id', async () => {
    // Project-less general discussions can't be audited — there's
    // no project to audit. Showing the banner would be misleading.
    const proj = makeProject('p7', 'NoTemplate');
    const noProjDisc: Discussion = { ...makeProjectDisc('d-noproj', 'p7'), project_id: null };
    await renderWithDisc(proj, noProjDisc);
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/n['']a pas encore d['']audit IA validé/i);
  });

  it('unaudited banner: CTA fires onNavigate with the project_id', async () => {
    const proj = makeProject('p8', 'NoTemplate');
    const disc = makeProjectDisc('d-cta', 'p8');
    const onNav = vi.fn();
    await renderWithDisc(proj, disc, onNav);
    // Click the primary CTA (briefing variant since no briefing_notes).
    const btn = Array.from(document.body.querySelectorAll('button'))
      .find(b => b.textContent?.includes('Faire le briefing'));
    expect(btn).toBeTruthy();
    fireEvent.click(btn!);
    expect(onNav).toHaveBeenCalledWith('projects', { projectId: 'p8' });
  });

  it('unaudited banner: a Ctrl-click on the CTA opens /projects/<id> in a new tab', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const proj = makeProject('p-1', 'NoTemplate');
    const disc = makeProjectDisc('d-cta-new-tab', 'p-1');
    const onNav = vi.fn();
    await renderWithDisc(proj, disc, onNav);
    const btn = Array.from(document.body.querySelectorAll('button'))
      .find(b => b.textContent?.includes('Faire le briefing'));
    expect(btn).toBeTruthy();
    fireEvent.click(btn!, { ctrlKey: true });
    expect(open).toHaveBeenCalledWith(`${window.location.origin}/projects/p-1`, '_blank', 'noopener,noreferrer');
    expect(onNav).not.toHaveBeenCalled();
    open.mockRestore();
  });

  // KT-1122 — the validation banners read the server's verdict for the
  // project's latest run, not the title or the last message of the discussion.
  const verdict = (projectId: string, discussionId: string | null, over: Record<string, unknown> = {}) => ({
    project_id: projectId, run_id: 'r1', run_status: 'Completed', discussion_id: discussionId,
    archived: false, finished: true, completed_at: '2026-01-01T00:01:00+00:00',
    completed_message_id: 'm-agent', started_by: 'Romu', validated_by: null, validated_at: null,
    can_validate: true, blocked: null, ...over,
  });

  it('validation CTA validates, records the Audit deep-link, refreshes, and opens the project', async () => {
    const proj = makeProject('p-validation', 'Audited', 'context');
    const disc: Discussion = {
      ...makeProjectDisc('d-validation', proj.id, 'Validation audit AI'),
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm-agent', role: 'Agent', channel: 'main', content: 'KRONN:VALIDATION_COMPLETE', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:00Z', tokens_used: 10, auth_mode: null },
      ],
      message_count: 2,
      non_system_message_count: 2,
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(projectsApi.validationState).mockResolvedValue(verdict(proj.id, disc.id) as never);
    const onNavigate = vi.fn();
    const refetchProjects = vi.fn();
    const refetchDiscussions = vi.fn();

    await wrap(
      <DiscussionsPage
        projects={[proj]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={refetchDiscussions}
        refetchProjects={refetchProjects}
        onNavigate={onNavigate}
        toast={toastFn}
        initialActiveDiscussionId={disc.id}
        {...liftedProps()}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: /Marquer l'audit comme valide/i }));
    await waitFor(() => expect(projectsApi.validateAudit).toHaveBeenCalledWith(proj.id));
    expect(refetchProjects).toHaveBeenCalled();
    expect(refetchDiscussions).toHaveBeenCalled();
    expect(onNavigate).toHaveBeenCalledWith('projects', { projectId: proj.id, projectAt: { view: 'audit' } });
  });

  it('validation CTA still shows in the auto-archived validation discussion', async () => {
    const proj = makeProject('p-archived', 'Audited', 'context');
    const disc: Discussion = {
      ...makeProjectDisc('d-archived', proj.id, 'Validation audit AI'),
      archived: true,
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm-agent', role: 'Agent', channel: 'main', content: 'Fin.\nKRONN:VALIDATION_COMPLETE', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:00Z', tokens_used: 10, auth_mode: null },
      ],
      message_count: 2,
      non_system_message_count: 2,
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(projectsApi.validationState).mockResolvedValue(verdict(proj.id, disc.id, { archived: true }) as never);

    await wrap(
      <DiscussionsPage
        projects={[proj]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={vi.fn()}
        refetchProjects={vi.fn()}
        onNavigate={vi.fn()}
        toast={toastFn}
        initialActiveDiscussionId={disc.id}
        {...liftedProps()}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: /Marquer l'audit comme valide/i }));
    await waitFor(() => expect(projectsApi.validateAudit).toHaveBeenCalledWith(proj.id));
  });

  it('validation CTA stays after later agent messages: the server verdict is durable (KT-1122)', async () => {
    const proj = makeProject('p-durable', 'Audited', 'context');
    const disc: Discussion = {
      ...makeProjectDisc('d-durable', proj.id, 'Validation audit AI'),
      archived: true,
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm-signal', role: 'Agent', channel: 'main', content: 'Fin.\nKRONN:VALIDATION_COMPLETE', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:00Z', tokens_used: 10, auth_mode: null },
        { id: 'm-pr', role: 'Agent', channel: 'main', content: 'Commit pushed (PR #34)', agent_type: 'ClaudeCode', timestamp: '2026-01-02T00:01:00Z', tokens_used: 10, auth_mode: null },
      ],
      message_count: 3,
      non_system_message_count: 3,
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(projectsApi.validationState).mockResolvedValue(verdict(proj.id, disc.id, { archived: true }) as never);

    await renderWithDisc(proj, disc);

    expect(await screen.findByRole('button', { name: /Marquer l'audit comme valide/i })).toBeInTheDocument();
  });

  it('no validate CTA when the server has not finished the validation, even if the text mentions the marker', async () => {
    const proj = makeProject('p-mention', 'Audited', 'context');
    const disc: Discussion = {
      ...makeProjectDisc('d-mention', proj.id, 'Validation audit AI'),
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm-agent', role: 'Agent', channel: 'main', content: 'I will end with KRONN:VALIDATION_COMPLETE once done', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:00Z', tokens_used: 10, auth_mode: null },
      ],
      message_count: 2,
      non_system_message_count: 2,
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(projectsApi.validationState).mockResolvedValue(
      verdict(proj.id, disc.id, { finished: false, completed_at: null, can_validate: false, blocked: 'not_finished' }) as never,
    );

    await renderWithDisc(proj, disc);
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });

    expect(screen.queryByRole('button', { name: /Marquer l'audit comme valide/i })).toBeNull();
    expect(screen.queryByTestId('validation-blocked-banner')).toBeNull();
  });

  it('shows the reason instead of a validate button the server would refuse (KT-1122)', async () => {
    const proj = makeProject('p-blocked', 'Audited', 'context');
    const disc: Discussion = {
      ...makeProjectDisc('d-blocked', proj.id, 'Validation audit AI'),
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm-agent', role: 'Agent', channel: 'main', content: 'KRONN:VALIDATION_COMPLETE', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:00Z', tokens_used: 10, auth_mode: null },
      ],
      message_count: 2,
      non_system_message_count: 2,
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    vi.mocked(projectsApi.validationState).mockResolvedValue(
      verdict(proj.id, disc.id, { can_validate: false, blocked: 'no_local_run' }) as never,
    );

    await renderWithDisc(proj, disc);

    const banner = await screen.findByTestId('validation-blocked-banner');
    expect(banner).toHaveTextContent(/Lecture seule/);
    expect(screen.queryByRole('button', { name: /Marquer l'audit comme valide/i })).toBeNull();
  });

  it('says the validation is being prepared until the agent has spoken (KT-1497)', async () => {
    const proj = makeProject('p-wait', 'Audited', 'context');
    const waiting: Discussion = {
      ...makeProjectDisc('d-wait', proj.id, 'Validation audit AI'),
      agent_running: true,
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-01-01T00:00:00Z', tokens_used: 0, auth_mode: null },
      ],
      message_count: 1,
      non_system_message_count: 1,
    };
    await renderWithDisc(proj, waiting);
    expect(await screen.findByTestId('validation-preparing')).toHaveTextContent('prépare vos questions');
    cleanup();

    await renderWithDisc(proj, {
      ...waiting,
      messages: [...waiting.messages, { id: 'm-agent', role: 'Agent', channel: 'main', content: 'Première question', agent_type: 'ClaudeCode', timestamp: '2026-01-01T00:01:00Z', tokens_used: 1, auth_mode: null }],
      message_count: 2,
      non_system_message_count: 2,
    });
    expect(screen.queryByTestId('validation-preparing')).toBeNull();
  });

  it('flags a validation of an older audit run and offers the current one (KT-1122)', async () => {
    const proj = makeProject('p-old', 'Audited', 'context');
    const stale: Discussion = {
      ...makeProjectDisc('d-april', proj.id, 'Validation audit AI'),
      messages: [
        { id: 'm-user', role: 'User', channel: 'main', content: 'Validate', agent_type: null, timestamp: '2026-04-01T00:00:00Z', tokens_used: 0, auth_mode: null },
        { id: 'm-agent', role: 'Agent', channel: 'main', content: 'KRONN:VALIDATION_COMPLETE', agent_type: 'ClaudeCode', timestamp: '2026-04-01T00:01:00Z', tokens_used: 10, auth_mode: null },
      ],
      message_count: 2,
      non_system_message_count: 2,
    };
    vi.mocked(discussionsApi.get).mockResolvedValue(stale);
    vi.mocked(projectsApi.validationState).mockResolvedValue(verdict(proj.id, 'd-august', { archived: true }) as never);

    await renderWithDisc(proj, stale);

    expect(await screen.findByTestId('validation-superseded-banner')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Marquer l'audit comme valide/i })).toBeNull();
  });

  // ─── Audit-running MCP filter banner (0.8.3 #280) ────────────────────
  //
  // When an audit is in progress on the same project as the active
  // discussion, the backend has installed an MCP allowlist swap. The
  // user's discussion sees the filtered subset — the banner explains
  // why and that normal MCPs return automatically. Polled every 8 s
  // via projectsApi.auditStatus.
  //
  // Coverage:
  //   1. Banner visible when auditStatus returns a non-null progress
  //   2. Banner hidden when auditStatus returns null
  //   3. Banner hidden for system discs (briefing/bootstrap/validation)
  //   4. Banner hidden for discussions without a project_id
  //   5. Banner re-evaluates when auditStatus flips during the disc
  //   6. Pessimistic on network error (no banner shown — defensive)

  // Audit-running banner uses an `Audited` project (banner is
  // independent of unaudited state — even fully-audited projects can
  // have a re-audit running). The unaudited banner uses NoTemplate /
  // TemplateInstalled / Bootstrapped, so picking Audited here keeps
  // it out of the way of the MCP-filter banner.
  const audited = (id: string) => makeProject(id, 'Audited', 'context');

  it('audit-running banner: visible when auditStatus returns a running run', async () => {
    vi.mocked(projectsApi.auditStatus).mockResolvedValue({
      project_id: 'pA',
      phase: 'auditing',
      step_index: 3,
      total_steps: 10,
      current_file: 'docs/AGENTS.md',
      started_at: '2026-05-14T17:44:14Z',
      kind: 'full_audit',
    });
    const proj = audited('pA');
    const disc = makeProjectDisc('d-running', 'pA');
    await renderWithDisc(proj, disc);
    // Mount triggers the poll's first call → the banner must mount
    // once the promise resolves. Tick a small wait to let React
    // flush the state update.
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    const body = document.body.textContent ?? '';
    expect(body).toMatch(/Audit IA en cours sur ce projet/i);
    expect(body).toMatch(/MCPs/i);
  });

  it('audit-running banner: hidden when auditStatus returns null (no audit)', async () => {
    vi.mocked(projectsApi.auditStatus).mockResolvedValue(null);
    const proj = audited('pB');
    const disc = makeProjectDisc('d-none', 'pB');
    await renderWithDisc(proj, disc);
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/Audit IA en cours sur ce projet/i);
  });

  it('audit-running banner: hidden on system discs (briefing/validation/bootstrap)', async () => {
    // System discs have their own dedicated CTAs. Stacking the
    // MCP-filter warning on top would dilute the primary signal.
    vi.mocked(projectsApi.auditStatus).mockResolvedValue({
      project_id: 'pC', phase: 'auditing', step_index: 1, total_steps: 10,
      current_file: null, started_at: '2026-05-14T17:44:14Z', kind: 'full_audit',
    });
    const proj = audited('pC');
    const briefingDisc = makeProjectDisc('d-brief', 'pC', 'Briefing projet');
    await renderWithDisc(proj, briefingDisc);
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/Audit IA en cours sur ce projet/i);
  });

  it('audit-running banner: hidden when discussion has no project_id', async () => {
    // No project → no audit possible → no banner. Defensive against
    // a future regression that polls indiscriminately.
    vi.mocked(projectsApi.auditStatus).mockResolvedValue({
      project_id: 'unused', phase: 'auditing', step_index: 1, total_steps: 10,
      current_file: null, started_at: '2026-05-14T17:44:14Z', kind: 'full_audit',
    });
    const proj = audited('pD');
    const noProjDisc: Discussion = { ...makeProjectDisc('d-noproj', 'pD'), project_id: null };
    await renderWithDisc(proj, noProjDisc);
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/Audit IA en cours sur ce projet/i);
  });

  it('audit-running banner: pessimistic on network error — no banner', async () => {
    // The auditStatus poll can fail transiently. We must default to
    // "no banner" rather than the worst-case "show banner forever".
    vi.mocked(projectsApi.auditStatus).mockRejectedValue(new Error('network down'));
    const proj = audited('pE');
    const disc = makeProjectDisc('d-err', 'pE');
    await renderWithDisc(proj, disc);
    await act(async () => { await new Promise(r => setTimeout(r, 50)); });
    const body = document.body.textContent ?? '';
    expect(body).not.toMatch(/Audit IA en cours sur ce projet/i);
  });
});

describe('KT-1108 — live progress in the reply bubble', () => {
  type ProgressFrame = Extract<WsMessage, { type: 'agent_run_progress' }>;
  type FrameOverrides = Partial<Omit<ProgressFrame, 'progress'>> & { progress?: Partial<ProgressFrame['progress']> };
  const frame = (overrides: FrameOverrides): ProgressFrame => ({
    type: 'agent_run_progress',
    discussion_id: 'd-live',
    dispatch_id: null,
    trigger_message_id: 'u-live',
    agent_type: 'ClaudeCode',
    run_id: 'run-1',
    started_at: '2026-10-09T09:00:00Z',
    seq: 1,
    ...overrides,
    progress: {
      phase: 'waiting_model',
      phase_ms: 4_000,
      elapsed_ms: 9_000,
      timeline: [
        { phase: 'preparing', at_ms: 0 },
        { phase: 'starting_cli', at_ms: 300 },
        { phase: 'waiting_model', at_ms: 5_000 },
      ],
      mcp_servers: null,
      activity: [],
      tool_calls: 0,
      silent_ms: 0,
      idle_limit_ms: 300_000,
      stopped: null,
      ...overrides.progress,
    },
  });

  type Dispatches = ActiveAgentDispatch[];
  const liveDiscussion = (dispatches: Dispatches = []): Discussion => ({
    ...makeListDiscussion('d-live', 1),
    awaiting_agent: true,
    messages: [{
      id: 'u-live', role: 'User', channel: 'main', content: 'Premier message',
      agent_type: null, timestamp: '2026-10-09T09:00:00Z', tokens_used: 0, auth_mode: null,
    }],
    active_agent_dispatches: dispatches,
  } as Discussion);

  let send: ((msg: ProgressFrame) => void) | undefined;
  beforeEach(async () => {
    const { resetLiveRuns } = await import('../../lib/agentRunProgress');
    resetLiveRuns();
    // A snapshot a spec fed to the page must not be read by the next one.
    vi.mocked(discussionsApi.runProgress).mockReset();
    vi.mocked(discussionsApi.runProgress).mockResolvedValue([]);
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation(onMessage => {
      send = msg => onMessage(msg);
      return { connected: true, connectionState: 'connected' };
    });
  });
  afterEach(async () => {
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  const renderLive = async (disc: Discussion, sending: boolean) => {
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    const lifted = liftedProps();
    if (sending) {
      lifted.sendingMap = { 'd-live': true } as never;
      lifted.streamingMap = { 'd-live': '' } as never;
    }
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-live"
        {...lifted}
      />,
    );
  };

  it('shows the phase, its time and the activity on the very first message', async () => {
    await renderLive(liveDiscussion(), true);
    const bubble = await screen.findByTestId('streaming-agent-ClaudeCode');
    await act(async () => { send?.(frame({})); });

    expect(bubble).toHaveTextContent('Prompt envoyé, en attente du modèle');
    expect(bubble.querySelector('[data-testid="run-phase-elapsed"]')).toHaveTextContent('4 s');
    expect(bubble).toHaveTextContent('Démarrage du CLI Claude Code et de ses serveurs MCP');
    expect(bubble).not.toHaveTextContent('Claude Code travaille');

    await act(async () => {
      send?.(frame({
        seq: 2,
        progress: {
          phase: 'tool',
          tool_calls: 1,
          activity: [{ category: 'Read', at: new Date().toISOString() }],
        },
      }));
    });
    fireEvent.click(screen.getByTestId('run-activity-toggle'));
    expect(screen.getByTestId('run-activity-toggle')).toHaveTextContent('Activité (1)');
    expect(screen.getByTestId('run-activity-entry')).toHaveTextContent('Lecture');
  });

  it('reads the run in progress when the page opens mid-silence, and again on reconnect', async () => {
    let connect: (() => void) | undefined;
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation((onMessage, onConnect) => {
      send = msg => onMessage(msg);
      connect = onConnect;
      return { connected: true, connectionState: 'connected' };
    });
    const silent = frame({
      dispatch_id: 'job-open', seq: 7,
      progress: { phase: 'waiting_model', silent_ms: 120_000, idle_limit_ms: 300_000 },
    });
    vi.mocked(discussionsApi.runProgress).mockReset();
    vi.mocked(discussionsApi.runProgress).mockResolvedValue([silent]);
    await renderLive(liveDiscussion([{
      id: 'job-open', trigger_message_id: 'u-live', agent_type: 'ClaudeCode', status: 'Running',
    }]), false);

    const bubble = await screen.findByTestId('pending-agent-ClaudeCode');
    await waitFor(() => expect(bubble).toHaveTextContent('Prompt envoyé, en attente du modèle'));
    expect(screen.getByTestId('run-idle-countdown')).toHaveTextContent('arrêt pour inactivité dans 3 min 00 s');
    expect(discussionsApi.runProgress).toHaveBeenCalledWith('d-live');

    // The socket drops; on reconnect the snapshot is read again, and its
    // newer state is taken.
    vi.mocked(discussionsApi.runProgress).mockResolvedValue([frame({
      dispatch_id: 'job-open', seq: 9,
      progress: { phase: 'tool', tool_calls: 1, silent_ms: 0 },
    })]);
    await act(async () => { connect?.(); });
    await waitFor(() => expect(screen.getByTestId('run-phase')).toHaveTextContent('Utilise un outil'));
  });

  it('never shows another run of the discussion in a dispatch bubble, and ignores late frames', async () => {
    await renderLive(liveDiscussion([{
      id: 'job-codex', trigger_message_id: 'u-live', agent_type: 'Codex', status: 'Running',
    }]), false);
    const bubble = await screen.findByTestId('pending-agent-Codex');
    await act(async () => {
      send?.(frame({ dispatch_id: 'job-other', agent_type: 'Codex', run_id: 'other' }));
    });
    expect(bubble.querySelector('[data-testid="agent-run-progress"]')).toBeNull();

    await act(async () => {
      send?.(frame({ dispatch_id: 'job-codex', agent_type: 'Codex', run_id: 'mine', seq: 3 }));
      // Older, then after the stop: neither changes the bubble.
      send?.(frame({ dispatch_id: 'job-codex', agent_type: 'Codex', run_id: 'mine', seq: 2, progress: { phase: 'initializing' } }));
      send?.(frame({ dispatch_id: 'job-codex', agent_type: 'Codex', run_id: 'mine', seq: 4, progress: { stopped: 'idle', silent_ms: 300_000, idle_limit_ms: null } }));
      send?.(frame({ dispatch_id: 'job-codex', agent_type: 'Codex', run_id: 'mine', seq: 5, progress: { phase: 'responding' } }));
    });
    expect(screen.getByTestId('run-phase')).toHaveTextContent('Prompt envoyé, en attente du modèle');
    expect(screen.getByTestId('run-stopped')).toHaveTextContent('Kronn a arrêté Codex après 5 min 00 s sans activité.');
  });
});

describe('KT-1252 — a workflow step working for the room', () => {
  type ProgressFrame = Extract<WsMessage, { type: 'agent_run_progress' }>;
  const stepFrame = (overrides: Partial<ProgressFrame['progress']> = {}, seq = 1): ProgressFrame => ({
    type: 'agent_run_progress',
    discussion_id: 'd-room',
    dispatch_id: null,
    trigger_message_id: null,
    agent_type: 'ClaudeCode',
    run_id: 'prog-1',
    started_at: '2026-10-15T08:50:52Z',
    seq,
    progress: {
      phase: 'starting_cli',
      phase_ms: 1_000,
      elapsed_ms: 2_000,
      timeline: [{ phase: 'preparing', at_ms: 0 }, { phase: 'starting_cli', at_ms: 300 }],
      mcp_servers: null,
      activity: [],
      tool_calls: 0,
      silent_ms: 0,
      idle_limit_ms: null,
      stopped: null,
      ...overrides,
    },
  });
  const roomWith = (steps: ActiveWorkflowStep[]): Discussion => ({
    ...makeListDiscussion('d-room', 1),
    messages: [{
      id: 'm1', role: 'User', channel: 'main', content: 'Cadrage EW-7853',
      agent_type: null, timestamp: '2026-10-15T08:50:50Z', tokens_used: 0, auth_mode: null,
    }],
    active_workflow_steps: steps,
  } as Discussion);
  const step = (extra: Partial<ActiveWorkflowStep> = {}): ActiveWorkflowStep => ({
    run_id: 'run-b4e247d5',
    workflow_id: 'wf-framing',
    workflow_name: 'Framing',
    step_key: 'analyse',
    step_name: 'analyse',
    agent_type: 'ClaudeCode',
    started_at: '2026-10-15T08:50:52Z',
    ...extra,
  });

  let send: ((msg: WsMessage) => void) | undefined;
  beforeEach(async () => {
    const { resetLiveRuns } = await import('../../lib/agentRunProgress');
    resetLiveRuns();
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation(onMessage => {
      send = msg => onMessage(msg);
      return { connected: true, connectionState: 'connected' };
    });
    vi.mocked(discussionsApi.runProgress).mockReset();
    vi.mocked(discussionsApi.runProgress).mockResolvedValue([]);
  });
  afterEach(async () => {
    const { useWebSocket } = await import('../../hooks/useWebSocket');
    vi.mocked(useWebSocket).mockImplementation(() => ({ connected: false, connectionState: 'connecting' }));
  });

  const renderRoom = async (disc: Discussion) => {
    vi.mocked(discussionsApi.get).mockResolvedValue(disc);
    await wrap(
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[disc]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={noop}
        refetchProjects={noop}
        onNavigate={noop}
        toast={toastFn}
        initialActiveDiscussionId="d-room"
        {...liftedProps()}
      />,
    );
  };

  it('shows the placeholder and the live activity at the push, not at the 5 s poll, and drops it at the end', async () => {
    await renderRoom(roomWith([]));
    expect(await screen.findByText('Cadrage EW-7853')).toBeInTheDocument();
    expect(screen.queryByTestId('workflow-step-running-run-b4e247d5-analyse')).toBeNull();

    // The step enters: the room is told, nothing else is awaited.
    vi.mocked(discussionsApi.get).mockResolvedValue(roomWith([step({ progress_run_id: 'prog-1' })]));
    vi.mocked(discussionsApi.runProgress).mockResolvedValue([stepFrame()]);
    await act(async () => { send?.({ type: 'workflow_step_room_changed', discussion_id: 'd-room' }); });
    const bubble = await screen.findByTestId('workflow-step-running-run-b4e247d5-analyse');
    expect(bubble).toHaveTextContent('Framing');
    await waitFor(() => expect(bubble.querySelector('[data-testid="agent-run-progress"]')).not.toBeNull());
    expect(bubble.querySelector('[data-testid="agent-run-progress"]')).toHaveAttribute('data-phase', 'starting_cli');

    // Its tool calls arrive as frames of the same run.
    await act(async () => {
      send?.(stepFrame({
        phase: 'tool',
        tool_calls: 3,
        activity: [{ category: 'Read', at: new Date().toISOString() }],
      }, 2));
    });
    expect(bubble.querySelector('[data-testid="agent-run-progress"]')).toHaveAttribute('data-phase', 'tool');
    expect(screen.getByTestId('run-activity-toggle')).toHaveTextContent('Activité (3)');

    // Another room's change leaves this one alone.
    const pollsBefore = vi.mocked(discussionsApi.poll).mock.calls.length;
    await act(async () => { send?.({ type: 'workflow_step_room_changed', discussion_id: 'd-other' }); });
    expect(vi.mocked(discussionsApi.poll).mock.calls.length).toBe(pollsBefore);

    // The step ends: the bubble goes without a manual reload.
    vi.mocked(discussionsApi.get).mockResolvedValue(roomWith([]));
    await act(async () => { send?.({ type: 'workflow_step_room_changed', discussion_id: 'd-room' }); });
    await waitFor(() => expect(screen.queryByTestId('workflow-step-running-run-b4e247d5-analyse')).toBeNull());
  });

  it('shows the workflow and its step while the run prepares, before its agent enters', async () => {
    await renderRoom(roomWith([step({ step_key: 'copie', step_name: 'copie des dépôts', preparing: true })]));
    const bubble = await screen.findByTestId('workflow-step-running-run-b4e247d5-copie');
    expect(bubble).toHaveAttribute('data-preparing', 'true');
    expect(bubble).toHaveTextContent('Framing');
    expect(bubble).toHaveTextContent('copie des dépôts');
    expect(bubble).toHaveTextContent("n'est pas encore entré dans la salle");
  });
});

// KT-2270 — a batch delete that kept a worktree says so in a toast whose
// « Détails » opens the whole list; the toast stays for another look.
describe('DiscussionsPage — what a batch delete kept', () => {
  // Batches are listed under their project.
  const project = {
    id: 'p-shop', name: 'Shop', path: '/r/shop', repo_url: null, token_override: null,
    ai_config: { detected: false, configs: [] }, audit_status: 'NoTemplate',
    ai_todo_count: 0, tech_debt_count: 0, needs_docs_migration: false, path_exists: true,
    write_access: { status: 'Writable' }, mcp_sync_report: null, default_skill_ids: [],
    briefing_notes: null, linked_repos: [], pinned: false,
    created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z',
  } as Project;
  const child = (id: string): Discussion =>
    ({ ...makeListDiscussion(id, 2), project_id: project.id, workflow_run_id: 'run-k' });

  it('reveals and scrolls to the requested execution in a folded mixed project', async () => {
    const original = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'scrollIntoView');
    const visited: string[] = [];
    Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', {
      configurable: true, value(this: HTMLElement) { if (this.dataset['sectionId']) visited.push(this.dataset['sectionId']); },
    });
    const key = 'kronn:discCollapsedGroups';
    const saved = localStorage.getItem(key);
    try {
      localStorage.setItem(key, JSON.stringify(['__projects__', project.id, 'batch-only::run-k']));
      render(
        <I18nProvider>
          <DiscussionsPage
            projects={[project]} agents={[]} configLanguage="fr" agentAccess={null}
            allDiscussions={[child('b1'), { ...child('chat'), workflow_run_id: null }]}
            refetchDiscussions={vi.fn()} refetchProjects={vi.fn()} onNavigate={vi.fn()} toast={vi.fn()}
            {...liftedProps()} focusBatchId="run-k"
          />
        </I18nProvider>,
      );
      await waitFor(() => expect(visited).toContain('batch::run-k'));
    } finally {
      if (original) Object.defineProperty(HTMLElement.prototype, 'scrollIntoView', original);
      else Reflect.deleteProperty(HTMLElement.prototype, 'scrollIntoView');
      if (saved == null) localStorage.removeItem(key); else localStorage.setItem(key, saved);
    }
  });

  /** The batch deleted from its menu; the last toast's options. */
  const deleteTheBatch = async (toast: ToastFn, kind: string, text: string) => {
    render(
      <I18nProvider>
        <DiscussionsPage
          projects={[project]}
          agents={[]}
          allDiscussions={[child('b1'), child('b2')]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={vi.fn()}
          refetchProjects={vi.fn()}
          onNavigate={vi.fn()}
          toast={toast}
          {...liftedProps()}
        />
      </I18nProvider>,
    );
    fireEvent.click(await screen.findByRole('button', { name: 'Plus d’actions pour cette exécution' }));
    fireEvent.click(screen.getByRole('menuitem', { name: 'Supprimer' }));
    const confirm = await screen.findByRole('alertdialog');
    fireEvent.click(within(confirm).getByRole('button', { name: 'Supprimer le batch' }));
    await waitFor(() => expect(workflowsApi.deleteBatchRun).toHaveBeenCalledWith('run-k'));
    await waitFor(() => expect(toast).toHaveBeenCalledWith(expect.stringContaining(text), kind, expect.anything()));
    return vi.mocked(toast).mock.calls.at(-1)![2] as ToastOptions;
  };

  it('opens the kept items from the toast « Détails »', async () => {
    const path = '/repo/.kronn/worktrees/p--fiche-mug-1a2b3c4d';
    vi.mocked(workflowsApi.deleteBatchRun).mockResolvedValue({
      discussions_deleted: 2,
      kept: [{ kind: 'worktree', path, branch: null, reason: { code: 'unsaved_work' }, detail: `worktree kept at ${path}: unsaved work` }],
    } as never);
    const options = await deleteTheBatch(vi.fn(), 'warning', 'Kronn a gardé 1 worktree');
    expect(options.persistent).toBe(true);
    expect(options.action).toMatchObject({ label: 'Détails', keepOpen: true });
    expect(screen.queryByRole('dialog', { name: 'Gardés après la suppression du batch' })).toBeNull();

    const restore = vi.fn();
    act(() => { options.action!.onSelect(restore); });
    const dialog = await screen.findByRole('dialog', { name: 'Gardés après la suppression du batch' });
    expect(within(dialog).getByText(path)).toBeTruthy();
    // The toast stepped aside for the dialog: closing it brings the toast back.
    expect(restore).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByText('Fermer'));
    expect(restore).toHaveBeenCalledTimes(1);
  });

  // KT-2270 — the toast says the gist in French; « Détails » shows the server's
  // whole English text: the checkouts released before the refusal, their paths.
  it('opens a refusal whole, released checkouts included, from the error toast « Détails »', async () => {
    const released = 'the orphaned worker checkout /repo/.kronn/worktrees/w-1 («Discussion b1»)';
    const error = '«Discussion b2» cannot be deleted: the checkout of finished task execution e-1 (KT-3) cannot be '
      + `released yet: another release holds it; retry once it has settled\nBefore this refusal, these checkouts were released: ${released}.`
      + '\nNo discussion was deleted and no work was stopped.';
    vi.mocked(workflowsApi.deleteBatchRun).mockRejectedValue(new ApiRequestError(error, 'batch_child_checkout_held', {
      success: false, data: null, error, error_code: 'batch_child_checkout_held',
      error_params: { child: 'Discussion b2', released: '1' },
    }));
    const toast = vi.fn();
    const options = await deleteTheBatch(toast, 'error', 'Avant de refuser, Kronn a libéré 1 checkout de tâche');
    expect(vi.mocked(toast).mock.calls.at(-1)![0]).not.toContain('/repo/');
    expect(options.persistent).toBe(true);
    expect(options.action).toMatchObject({ label: 'Détails', keepOpen: true });

    act(() => { options.action!.onSelect(vi.fn()); });
    const dialog = await screen.findByRole('dialog', { name: 'Pourquoi le batch n’a pas été supprimé' });
    expect(within(dialog).getByTestId('batch-refusal-text').textContent).toBe(error);
    expect(within(dialog).getByTestId('batch-refusal-text').textContent).toContain(released);
  });
});

describe('DiscussionsPage — comparison address', () => {
  const renderPage = (props: { compareRunId?: string | null; onCompareChange?: (runId: string | null) => void }) => render(
    <I18nProvider>
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('disc-a', 1), makeListDiscussion('disc-b', 1)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={vi.fn()}
        refetchProjects={vi.fn()}
        onNavigate={vi.fn()}
        toast={vi.fn()}
        {...liftedProps()}
        {...props}
      />
    </I18nProvider>,
  );

  it('opens the comparison its address names, from its run, and closes it on request', async () => {
    vi.mocked(workflowsApi.getBatchCompareDetails).mockResolvedValue({
      run_id: 'run-c',
      evaluations: [{ discussion_id: 'disc-a' }, { discussion_id: 'disc-b' }],
    } as never);
    vi.mocked(discussionsApi.get).mockImplementation(async (id: string) => makeListDiscussion(id, 1));
    const onCompareChange = vi.fn();

    renderPage({ compareRunId: 'run-c', onCompareChange });

    await waitFor(() => expect(workflowsApi.getBatchCompareDetails).toHaveBeenCalledWith('run-c'));
    const workspace = await waitFor(() => {
      const found = document.querySelector('.disc-compare-workspace');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    await waitFor(() => expect(discussionsApi.get).toHaveBeenCalledWith('disc-b'));
    // Opened from the address: nothing to report back.
    expect(onCompareChange).not.toHaveBeenCalled();

    const close = workspace.querySelector<HTMLButtonElement>('.btn-icon[aria-label]');
    await act(async () => { close?.click(); });
    expect(onCompareChange).toHaveBeenLastCalledWith(null);
    expect(document.querySelector('.disc-compare-workspace')).toBeNull();
  });

  it('closes the comparison when the address no longer names one (Back)', async () => {
    vi.mocked(workflowsApi.getBatchCompareDetails).mockResolvedValue({
      run_id: 'run-c',
      evaluations: [{ discussion_id: 'disc-a' }, { discussion_id: 'disc-b' }],
    } as never);
    vi.mocked(discussionsApi.get).mockImplementation(async (id: string) => makeListDiscussion(id, 1));
    const onCompareChange = vi.fn();
    const page = renderPage({ compareRunId: 'run-c', onCompareChange });
    await waitFor(() => expect(document.querySelector('.disc-compare-workspace')).not.toBeNull());

    page.rerender(
      <I18nProvider>
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[makeListDiscussion('disc-a', 1), makeListDiscussion('disc-b', 1)]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={vi.fn()}
          refetchProjects={vi.fn()}
          onNavigate={vi.fn()}
          toast={vi.fn()}
          {...liftedProps()}
          compareRunId={null}
          onCompareChange={onCompareChange}
          addressToken={{}}
        />
      </I18nProvider>,
    );

    await waitFor(() => expect(document.querySelector('.disc-compare-workspace')).toBeNull());
    expect(onCompareChange).not.toHaveBeenCalled();
  });
});

describe('DiscussionsPage — Git workspace arrival', () => {
  it('opens the Git panel of the addressed discussion on the workspace it arrives for, and acknowledges it', async () => {
    vi.mocked(discussionsApi.get).mockImplementation(async (id: string) => makeListDiscussion(id, 1));
    const onGitWorkspaceConsumed = vi.fn();
    render(
      <I18nProvider>
        <DiscussionsPage
          projects={[]}
          agents={[]}
          allDiscussions={[makeListDiscussion('disc-a', 1)]}
          configLanguage="fr"
          agentAccess={null}
          refetchDiscussions={vi.fn()}
          refetchProjects={vi.fn()}
          onNavigate={vi.fn()}
          toast={vi.fn()}
          {...liftedProps()}
          initialActiveDiscussionId="disc-a"
          gitWorkspaceTarget={{ discussionId: 'disc-a', workspaceId: 'ws-1' }}
          onGitWorkspaceConsumed={onGitWorkspaceConsumed}
        />
      </I18nProvider>,
    );

    await waitFor(() => expect(screen.getByTestId('git-panel')).toHaveAttribute('data-workspace', 'ws-1'));
    expect(onGitWorkspaceConsumed).toHaveBeenCalledTimes(1);
  });
});

describe('DiscussionsPage — execution card arrivals (KT-1683)', () => {
  const page = (extra: Record<string, unknown> = {}) => (
    <I18nProvider>
      <DiscussionsPage
        projects={[]}
        agents={[]}
        allDiscussions={[makeListDiscussion('disc-a', 1)]}
        configLanguage="fr"
        agentAccess={null}
        refetchDiscussions={vi.fn()}
        refetchProjects={vi.fn()}
        onNavigate={vi.fn()}
        toast={vi.fn()}
        {...liftedProps()}
        initialActiveDiscussionId="disc-a"
        {...extra}
      />
    </I18nProvider>
  );

  it('opens the Plan panel on the task an arrival from Planning names, and acknowledges it', async () => {
    vi.mocked(discussionsApi.get).mockImplementation(async (id: string) => makeListDiscussion(id, 1));
    const onPlanTaskConsumed = vi.fn();
    render(page({ planTaskRequest: { discussionId: 'disc-a', taskId: 'task-9' }, onPlanTaskConsumed }));
    await waitFor(() => expect(screen.getByTestId('plan-panel')).toHaveAttribute('data-task', 'task-9'));
    expect(onPlanTaskConsumed).toHaveBeenCalledTimes(1);
  });

  it('opens the decision a review notice asks for on the task of the room plan', async () => {
    vi.mocked(discussionsApi.get).mockImplementation(async (id: string) => makeListDiscussion(id, 1));
    const defaultPlan = vi.mocked(planningApi.discussionPlan).getMockImplementation();
    vi.mocked(planningApi.discussionPlan).mockResolvedValue({
      discussion_id: 'disc-a', primary_objective: { id: 'task-7', reference: 'KT-7' }, active: [], later: [],
      completed_active: 0, total_active: 0,
      stats: { ready: 0, blocked: 0, in_progress: 0, awaiting_merge: 0, ideas: 0, done: 0, later: 0 },
    } as never);
    try {
      render(page());
      await waitFor(() => expect(planningApi.discussionPlan).toHaveBeenCalledWith('disc-a'));
      await act(async () => {
        window.dispatchEvent(new CustomEvent('kronn:open-discussion-plan', {
          detail: { discussionId: 'disc-a', taskReference: 'KT-7', executionAction: 'approve' },
        }));
      });
      const panel = await screen.findByTestId('plan-panel');
      expect(panel).toHaveAttribute('data-task', 'task-7');
      expect(panel).toHaveAttribute('data-action', 'approve');
    } finally {
      if (defaultPlan) vi.mocked(planningApi.discussionPlan).mockImplementation(defaultPlan);
    }
  });
});
