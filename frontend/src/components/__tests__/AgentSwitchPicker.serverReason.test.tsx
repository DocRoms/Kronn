// KT-2003 — the reason the server writes under an agent that cannot be chosen
// is written from the locale files: GitHub Copilot without full access reads,
// in French, a French sentence whose menu path uses the interface's own tab
// and section names. A third-party text stays quoted as received; an unknown
// code falls back to the English sentence.
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { buildApiMock } from '../../test/apiMock';
import type { CatalogModelEntry, CatalogReasonCode, CatalogTierVerdict, ModelCatalogView } from '../../types/generated';

const { list } = vi.hoisted(() => ({ list: vi.fn() }));
vi.mock('../../lib/api', () => buildApiMock({ modelCatalogApi: { list: list as never } }));

import { AgentSwitchPicker, type AgentSwitchTarget } from '../AgentSwitchPicker';
import { I18nProvider } from '../../lib/I18nContext';
import { loadLocale, setUILocale } from '../../lib/i18n';
import fr from '../../lib/i18n/locales/fr';

const ENGLISH = 'GitHub Copilot runs only with full access. Enable it in Settings › Agents and models › GitHub Copilot › Full access, or choose another agent.';
const FULL_ACCESS: CatalogReasonCode = { code: 'native_full_access_required', agent: 'GitHub Copilot' };

function model(runtime: string, id: string, agent: CatalogModelEntry['agent_type']): CatalogModelEntry {
  return {
    id: `${runtime}/${id}`, runtime_target_id: runtime, agent_type: agent, model_id: id, display_name: id,
    tier_assignment: null, provenance: 'live', availability: 'available', capabilities: ['chat'], reasoning_modes: [],
    manual_origin: false, first_seen_at: '2026-11-23T00:00:00Z', last_checked_at: '2026-11-23T00:00:00Z',
    created_at: '2026-11-23T00:00:00Z', updated_at: '2026-11-23T00:00:00Z',
  } as CatalogModelEntry;
}

const refused = (verdict: Partial<CatalogTierVerdict>): CatalogTierVerdict[] =>
  (['economy', 'default', 'reasoning'] as const).map(tier => ({
    tier, requested_model: null, effective_model: null, launchable: false, reason: 'provider_error', ...verdict,
  }));

function catalog(copilot: CatalogTierVerdict[]) {
  return { targets: [
    { runtime_target_id: 'agent:claude-code', agent_type: 'ClaudeCode', stale: false, live_refresh_ok: true,
      models: [model('agent:claude-code', 'claude-sonnet-4-5', 'ClaudeCode')] },
    { runtime_target_id: 'agent:copilot-cli', agent_type: 'CopilotCli', stale: true, live_refresh_ok: false,
      models: [], tier_verdicts: copilot },
  ] as ModelCatalogView[] };
}

const TARGETS: AgentSwitchTarget[] = [{ agent: 'ClaudeCode' }, { agent: 'CopilotCli' }];

async function openInFrench() {
  await loadLocale('fr');
  setUILocale('fr');
  render(
    <I18nProvider>
      <AgentSwitchPicker currentAgent="ClaudeCode" currentTier="default" availableAgents={[]} availableTargets={TARGETS}
        onTargetSelectionChange={vi.fn()} title="Agent" ariaLabel="Agent" />
    </I18nProvider>,
  );
  await act(async () => { fireEvent.click(screen.getByRole('button', { name: /^Agent( — |$)/ })); });
  await waitFor(() => expect(list).toHaveBeenCalled());
  await act(async () => {});
}

const reasonOf = (name: string) => within(screen.getByRole('group', { name })).getByTestId('agent-switch-reason');

beforeEach(() => { list.mockReset(); });
afterEach(() => { cleanup(); setUILocale('fr'); });

describe('the reason under an unavailable agent, in French (KT-2003)', () => {
  it('writes the enable refusal from the French locale, with the interface’s own menu path', async () => {
    list.mockResolvedValue(catalog(refused({ detail: ENGLISH, detail_code: FULL_ACCESS })));
    await openInFrench();
    const path = [fr['nav.config'], fr['settings.pages.agents.title'], 'GitHub Copilot', fr['config.fullAccessName']].join(' › ');
    const reason = reasonOf('GitHub Copilot');
    expect(reason).toHaveTextContent(
      `GitHub Copilot ne fonctionne qu'une fois activé. Activez-le dans ${path}, ou choisissez un autre agent.`,
    );
    expect(reason.textContent).not.toContain('runs only');
    expect(reason.textContent).not.toContain('Full access');
    // The badge's tooltip says the same, in French too.
    expect(within(screen.getByRole('group', { name: 'GitHub Copilot' })).getByTestId('agent-unavailable').getAttribute('title') ?? '')
      .not.toContain('runs only');
  });

  it('quotes a third-party text as received under a French sentence', async () => {
    list.mockResolvedValue(catalog(refused({ detail: 'copilot: not logged in (exit 1)', reason: 'auth_required' })));
    await openInFrench();
    expect(reasonOf('GitHub Copilot')).toHaveTextContent(
      `${fr['serverReason.lead.auth_required']} : « copilot: not logged in (exit 1) »`,
    );
  });

  it('writes a discovery sentence Kronn itself wrote in French, with no English quote', async () => {
    // The Claude CLI missing: the server keeps « Claude CLI is not installed »
    // and sends its code; nothing of the English sentence reaches the line.
    list.mockResolvedValue(catalog(refused({
      reason: 'cli_missing',
      detail: 'Claude CLI is not installed',
      detail_code: { code: 'agent_cli_missing', agent: 'GitHub Copilot' },
    })));
    await openInFrench();
    const reason = reasonOf('GitHub Copilot');
    expect(reason).toHaveTextContent('La CLI de GitHub Copilot n\'est pas installée ou ne peut pas être lancée.');
    expect(reason.textContent).not.toContain('«');
    expect(reason.textContent).not.toContain('not installed');
  });

  it('falls back to the English sentence for a code this interface does not know', async () => {
    list.mockResolvedValue(catalog(refused({
      detail: ENGLISH, detail_code: { code: 'a_newer_reason', agent: 'GitHub Copilot' } as unknown as CatalogReasonCode,
    })));
    await openInFrench();
    expect(reasonOf('GitHub Copilot')).toHaveTextContent(ENGLISH);
  });
});

// KT-2327 — Codex whose binary cannot start: the sandbox's own catalogue
// (an OS error without a code, the default mode judged launchable).
describe('an agent whose CLI cannot start (KT-2327)', () => {
  const OS_ERROR = 'No such file or directory (os error 2)';
  const codex = (): ModelCatalogView => ({
    runtime_target_id: 'agent:codex', agent_type: 'Codex', stale: true, live_refresh_ok: false,
    last_error_reason: 'cli_missing', last_error_detail: OS_ERROR,
    models: [{ ...model('agent:codex', 'gpt-5.6-luna', 'Codex'), tier_assignment: 'economy' },
      { ...model('agent:codex', 'gpt-5.6-sol', 'Codex'), tier_assignment: 'reasoning' }],
    tier_verdicts: [
      { tier: 'economy', requested_model: 'gpt-5.6-luna', launchable: false, reason: 'cli_missing', detail: OS_ERROR },
      { tier: 'default', launchable: true },
      { tier: 'reasoning', requested_model: 'gpt-5.6-sol', launchable: false, reason: 'cli_missing', detail: OS_ERROR },
    ],
  } as unknown as ModelCatalogView);

  async function openWithCodex() {
    list.mockResolvedValue({ targets: [catalog([]).targets[0], codex()] });
    await loadLocale('fr');
    setUILocale('fr');
    render(
      <I18nProvider>
        <AgentSwitchPicker currentAgent="ClaudeCode" currentTier="default" availableAgents={[]}
          availableTargets={[{ agent: 'ClaudeCode' }, { agent: 'Codex' }]}
          onTargetSelectionChange={vi.fn()} title="Agent" ariaLabel="Agent" />
      </I18nProvider>,
    );
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: /^Agent( — |$)/ })); });
    await waitFor(() => expect(list).toHaveBeenCalled());
    await act(async () => {});
  }

  it('says it in plain words, with the system text only in the tooltip', async () => {
    await openWithCodex();
    const reason = reasonOf('Codex');
    expect(reason).toHaveTextContent('La CLI de Codex n\'est pas installée ou ne peut pas être lancée.');
    expect(reason.textContent).not.toContain('os error');
    expect(reason).toHaveAttribute('title', OS_ERROR);
  });

  it('offers none of its modes, the one judged without a model included', async () => {
    await openWithCodex();
    const rows = within(screen.getByRole('group', { name: 'Codex' })).getAllByRole('menuitem');
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) expect(row).toBeDisabled();
  });
});
