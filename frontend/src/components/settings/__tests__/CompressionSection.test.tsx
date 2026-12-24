// Unit tests for CompressionSection — the RTK (Rust Token Killer) "Eco mode"
// banner at the top of the Agents list.
//
// Scope: the 3 activation states (none/partial/all), hidden when no
// applicable agent is installed, install modal flow when the binary is
// missing, API-only agents excluded from the count.

import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { buildApiMock } from '../../../test/apiMock';
import { RTK_HOOK_IGNORED_AGENTS } from '../../../lib/agentUserConfig';
import type { AgentDetection, AgentType } from '../../../types/generated';

const { activateMock, savingsMock, versionMock, versionCheckMock } = vi.hoisted(() => ({
  activateMock: vi.fn(),
  savingsMock: vi.fn(),
  versionMock: vi.fn(),
  versionCheckMock: vi.fn(),
}));
vi.mock('../../../lib/api', () => buildApiMock({
  agents: { versionCheck: versionCheckMock as never },
  rtk: {
    activate: activateMock as never,
    savings: savingsMock as never,
    version: versionMock as never,
  },
}));

import { CompressionSection } from '../CompressionSection';

const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

function mkAgent(over: Partial<AgentDetection> & { agent_type: AgentType }): AgentDetection {
  return {
    name: over.name ?? 'Agent',
    agent_type: over.agent_type,
    installed: over.installed ?? true,
    enabled: over.enabled ?? true,
    path: over.path ?? '/usr/bin/fake',
    version: over.version ?? null,
    latest_version: null,
    origin: 'US',
    install_command: null,
    host_managed: false,
    host_label: null,
    runtime_available: over.runtime_available ?? true,
    rtk_available: over.rtk_available ?? true,
    rtk_hook_configured: over.rtk_hook_configured ?? false,
  };
}

describe('CompressionSection', () => {
  beforeEach(() => {
    activateMock.mockReset();
    activateMock.mockResolvedValue({ success: true, stdout: '', stderr: '' });
    savingsMock.mockReset();
    savingsMock.mockResolvedValue({ available: false, total_tokens_saved: 0, ratio_percent: 0, sample_count: 0 });
    versionMock.mockReset();
    versionCheckMock.mockReset().mockResolvedValue([]);
    // Default: same version installed as latest — keeps the freshness
    // pill hidden in the base render assertions. Tests that explicitly
    // care about the pill flip this on a per-case basis.
    versionMock.mockResolvedValue({
      available: true,
      installed: '0.37.2',
      latest_known: '0.37.2',
      checked_at: null,
      check_error: null,
      update_available: false,
      update_command: 'curl -fsSL https://example.com/install.sh | sh',
      ccusage: {
        installed: '20.1.0', latest: '20.1.0', checked_at: '2026-09-14T10:00:00Z',
        check_error: null, update_available: false, update_command: null,
      },
    });
  });

  it('hides entirely when no RTK-applicable agent is installed', () => {
    const { container } = render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'Vibe' }), mkAgent({ agent_type: 'Ollama' })]}
        t={t}
      />,
    );
    // Vibe + Ollama are both API-only / hookless — nothing to show.
    expect(container.firstChild).toBeNull();
  });

  it('renders the "none activated" state when no hook is configured', () => {
    render(
      <CompressionSection
        agents={[
          mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: false }),
          mkAgent({ agent_type: 'Codex', rtk_hook_configured: false }),
        ]}
        t={t}
      />,
    );
    expect(screen.getByText('config.rtk.stateNone')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /config\.rtk\.activateAll/ })).toBeInTheDocument();
  });

  it('renders the partial state with the remaining count', () => {
    render(
      <CompressionSection
        agents={[
          mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true }),
          mkAgent({ agent_type: 'Codex', rtk_hook_configured: false }),
          mkAgent({ agent_type: 'GeminiCli', rtk_hook_configured: false }),
        ]}
        t={t}
      />,
    );
    // 1 configured out of 3 applicable.
    expect(screen.getByText('config.rtk.statePartial.other:3,1')).toBeInTheDocument();
    // "Activate on the 2 remaining"
    expect(screen.getByRole('button', { name: /config\.rtk\.activateRemaining:2/ })).toBeInTheDocument();
  });

  it('renders the "all active" green state and hides the CTA when everything is configured', () => {
    render(
      <CompressionSection
        agents={[
          mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true }),
          mkAgent({ agent_type: 'Codex', rtk_hook_configured: true }),
        ]}
        t={t}
      />,
    );
    expect(screen.getByText('config.rtk.stateAll')).toBeInTheDocument();
    // No activation CTA when all configured — prevents noise.
    expect(screen.queryByRole('button', { name: /config\.rtk\.activate/ })).not.toBeInTheDocument();
  });

  it('does not count a hook that the personal-settings switch keeps from running', () => {
    render(
      <CompressionSection
        agents={[
          mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true }),
          mkAgent({ agent_type: 'Codex', rtk_hook_configured: true }),
          mkAgent({ agent_type: 'GeminiCli', rtk_hook_configured: true }),
        ]}
        ignoredAgents={RTK_HOOK_IGNORED_AGENTS}
        t={t}
      />,
    );
    // Codex keeps reading ~/.codex/AGENTS.md, its hook included: only Claude's is out, 2 of 3.
    expect(screen.getByText('config.rtk.statePartial.other:3,2')).toBeInTheDocument();
    expect(screen.queryByText('config.rtk.stateAll')).not.toBeInTheDocument();
    // The hooks are written already: enabling again would change nothing.
    expect(screen.queryByRole('button', { name: /config\.rtk\.activate/ })).not.toBeInTheDocument();
    expect(screen.getByText('config.rtk.badgeIgnoredHint')).toBeInTheDocument();
    // Disabling removes every hook written, Claude's ignored one included: 3, not 2.
    expect(screen.getByRole('button', { name: 'config.rtk.deactivate:3' })).toBeInTheDocument();
  });

  it('excludes API-only and hookless agents from the count', () => {
    render(
      <CompressionSection
        agents={[
          mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true }),
          // Vibe (API) and Ollama (no hook) must NOT count against the total.
          mkAgent({ agent_type: 'Vibe', rtk_hook_configured: false }),
          mkAgent({ agent_type: 'Ollama', rtk_hook_configured: false }),
        ]}
        t={t}
      />,
    );
    expect(screen.getByText('config.rtk.stateAll')).toBeInTheDocument();
  });

  it('shows "install RTK" CTA when the binary is missing', () => {
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_available: false, rtk_hook_configured: false })]}
        t={t}
      />,
    );
    expect(screen.getByText('config.rtk.notInstalled')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /config\.rtk\.installCta/ })).toBeInTheDocument();
  });

  it('opens the install modal with the command and a GitHub link when the install CTA is clicked', () => {
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_available: false, rtk_hook_configured: false })]}
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.installCta/ }));
    expect(screen.getByText('config.rtk.installHelp')).toBeInTheDocument();
    // Install command is shown in a <pre> — we assert by substring so the
    // exact URL/script form can evolve without breaking the test.
    expect(document.body.textContent).toContain('install.sh');
    expect(screen.getByRole('link', { name: /config\.rtk\.viewOnGithub/ })).toHaveAttribute('href', expect.stringContaining('github.com/rtk-ai/rtk'));
  });

  it('activate button calls rtk.activate and notifies parent via onActivated', async () => {
    const onActivated = vi.fn();
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_available: true, rtk_hook_configured: false })]}
        onActivated={onActivated}
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.activateAll/ }));
    await waitFor(() => expect(activateMock).toHaveBeenCalledTimes(1));
    // The activate handler defers `onActivated` via setTimeout(200) so
    // RTK's filesystem writes have time to flush before the parent
    // re-runs `agentsApi.detect()`. waitFor polls until the deferred
    // call fires.
    await waitFor(() => expect(onActivated).toHaveBeenCalledTimes(1));
  });

  it('disables the activate button and shows the spinner label while the request is in flight', async () => {
    activateMock.mockImplementation(() => new Promise(() => { /* never resolves */ }));
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: false })]}
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.activateAll/ }));
    await waitFor(() => {
      expect(screen.getByRole('button', { name: /config\.rtk\.activating/ })).toBeDisabled();
    });
    // Second click while disabled must not fire a second request.
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.activating/ }));
    expect(activateMock).toHaveBeenCalledTimes(1);
  });

  it('renders the savings counter when RTK reports availability with a non-zero total', async () => {
    savingsMock.mockResolvedValue({ available: true, total_tokens_saved: 42_000, ratio_percent: 0.89, sample_count: 120 });
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true })]}
        t={t}
      />,
    );
    await waitFor(() => {
      // formatTokens(42000) = "42k"
      expect(document.body.textContent).toMatch(/config\.rtk\.savings:42k/);
    });
  });

  it('leaves ccusage out of the RTK block, whose card carries it (KT-1956)', async () => {
    render(<CompressionSection agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_available: false })]} t={t} />);
    expect(await screen.findByText('config.rtkVersion:0.37.2,0.37.2')).toBeInTheDocument();
    expect(screen.queryByText(/ccusage/)).not.toBeInTheDocument();
    expect(savingsMock).not.toHaveBeenCalled();
  });

  it('says a stale latest version is unconfirmed when the release check failed (KT-1956)', async () => {
    versionMock.mockResolvedValue({
      available: true, installed: '0.37.2', latest_known: '0.37.3',
      checked_at: '2026-09-14T10:00:00Z', check_error: 'Official source returned HTTP 403 Forbidden.',
      update_available: true, update_command: 'brew upgrade rtk',
      ccusage: { installed: '20.1.0', latest: '20.1.2', checked_at: null, check_error: null, update_available: true, update_command: null },
    });
    render(<CompressionSection agents={[mkAgent({ agent_type: 'ClaudeCode' })]} t={t} />);
    expect(await screen.findByText('config.releaseCheckFailed:Official source returned HTTP 403 Forbidden.')).toBeInTheDocument();
    expect(screen.getByText('config.releaseCheckedAt:2026-09-14T10:00:00Z')).toBeInTheDocument();
    const pill = screen.getByTestId('rtk-update-pill');
    expect(pill).toHaveAttribute('data-unconfirmed', 'true');
    expect(pill).toHaveTextContent('config.update.pillUnconfirmed');
    fireEvent.click(pill);
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveTextContent('config.update.unconfirmed');
    expect(dialog).toHaveTextContent('brew upgrade rtk');
  });

  // KT-2613 — agents of the host run the host's RTK, not the image's.
  it('warns only when the host RTK is older than the image', async () => {
    const info = {
      available: true, installed: '1.4.0', latest_known: '1.4.0', checked_at: null, check_error: null, update_available: false, update_command: null,
      ccusage: { installed: null, latest: null, checked_at: null, check_error: null, update_available: false, update_command: null },
    };
    for (const [state, text] of [['missing', /hostMissing/], ['unknown', /hostUnknown/], ['matching', null], ['newer', null]] as const) {
      versionMock.mockResolvedValue({ ...info, host: { state, version: null } });
      const { unmount } = render(<CompressionSection agents={[mkAgent({ agent_type: 'ClaudeCode' })]} t={t} />);
      await screen.findByText('config.rtkVersion:1.4.0,1.4.0');
      expect(screen.queryByTestId('rtk-host-older')).toBeNull();
      if (text) expect(screen.getByText(text)).toBeInTheDocument();
      else expect(screen.queryByText(/config\.rtk\.host/)).toBeNull();
      unmount();
    }
    versionMock.mockResolvedValue({ ...info, host: { state: 'older', version: '0.42.4' } });
    render(<CompressionSection agents={[mkAgent({ agent_type: 'ClaudeCode' })]} t={t} />);
    // No command: a second install would stay hidden behind the older one.
    expect((await screen.findByTestId('rtk-host-older')).textContent).toBe('config.rtk.hostOlder:0.42.4,1.4.0');
  });

  it('deduplicates synchronous rechecks and preserves the snapshot after a failed request', async () => {
    let rejectCheck!: (error: Error) => void;
    versionCheckMock.mockReturnValue(new Promise((_, reject) => { rejectCheck = reject; }));
    const toast = vi.fn();
    render(<CompressionSection agents={[mkAgent({ agent_type: 'ClaudeCode' })]} toast={toast} t={t} />);
    await screen.findByText('config.rtkVersion:0.37.2,0.37.2');
    const button = screen.getByRole('button', { name: 'config.recheckVersions' });
    act(() => { fireEvent.click(button); fireEvent.click(button); });
    expect(versionCheckMock).toHaveBeenCalledTimes(1);
    await act(async () => { rejectCheck(new Error('request unavailable')); });
    expect(screen.getByText('config.rtkVersion:0.37.2,0.37.2')).toBeInTheDocument();
    expect(toast).toHaveBeenCalledWith('config.releaseCheckRequestFailed', 'error');
    expect(button).not.toBeDisabled();
    versionCheckMock.mockResolvedValue([]);
    fireEvent.click(button);
    await waitFor(() => expect(versionMock).toHaveBeenCalledTimes(2));
  });

  it('renders the freshness pill when the backend reports an outdated RTK', async () => {
    // Regression: pre-fix the section had no way to surface that the
    // user's `rtk` binary was lagging the latest known stable version.
    // Backend now sends `update_available: true` and the pill links to
    // a modal with a copyable re-install command (RTK install.sh is
    // idempotent).
    versionMock.mockResolvedValue({
      available: true,
      installed: '0.30.0',
      latest_known: '0.37.2',
      update_available: true,
      update_command: 'curl -fsSL https://example.com/install.sh | sh',
    });
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true })]}
        t={t}
      />,
    );
    const pill = await screen.findByTestId('rtk-update-pill');
    expect(pill).toHaveTextContent('config.update.pill');
    expect(pill).not.toHaveAttribute('data-unconfirmed');
    // Clicking the pill opens the update modal carrying the command.
    fireEvent.click(pill);
    expect(screen.getByText('config.update.modalTitle')).toBeInTheDocument();
    expect(screen.getByText(/curl -fsSL/)).toBeInTheDocument();
    expect(screen.queryByText('config.update.unconfirmed')).not.toBeInTheDocument();
  });

  it('gives no command for an install RTK documents no upgrade for (KT-1956)', async () => {
    versionMock.mockResolvedValue({
      available: true, installed: '0.30.0', latest_known: '0.37.2', checked_at: null, check_error: null,
      update_available: true, update_command: null,
      ccusage: { installed: null, latest: null, checked_at: null, check_error: null, update_available: false, update_command: null },
    });
    render(<CompressionSection agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true })]} t={t} />);
    fireEvent.click(await screen.findByTestId('rtk-update-pill'));
    expect(screen.getByRole('dialog')).toHaveTextContent('config.update.noCommand');
    expect(screen.getByRole('dialog').querySelector('pre')).toBeNull();
  });

  it('hides the freshness pill when versions match', async () => {
    // Default `versionMock` returns matching versions — the pill must
    // not appear. Belt-and-suspenders: an explicit assertion guards
    // against a regression where `update_available: false` still
    // renders the pill (e.g. truthiness check on `installed` alone).
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true })]}
        t={t}
      />,
    );
    // Give the version fetch a tick to settle, then assert no pill.
    await waitFor(() => expect(savingsMock).toHaveBeenCalled());
    expect(screen.queryByTestId('rtk-update-pill')).not.toBeInTheDocument();
  });

  it('hides the savings line when RTK is unavailable', () => {
    savingsMock.mockResolvedValue({ available: false, total_tokens_saved: 0, ratio_percent: 0, sample_count: 0 });
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: false })]}
        t={t}
      />,
    );
    expect(document.body.textContent).not.toMatch(/config\.rtk\.savings:/);
  });

  it('shows a persistent error toast with the stderr payload as copyable when activate returns success:false', async () => {
    activateMock.mockResolvedValue({ success: false, stdout: '', stderr: 'rtk error: HOME not writable' });
    const toast = vi.fn();
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: false })]}
        toast={toast}
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.activateAll/ }));
    await waitFor(() => expect(toast).toHaveBeenCalledTimes(1));
    // Human-facing title is the i18n key (stable); stderr ships in `copyable`
    // for the user to select/copy into Slack. `persistent: true` is the
    // hook's default for `error`, so we don't pass it explicitly.
    expect(toast).toHaveBeenCalledWith('config.rtk.activateError', 'error', {
      copyable: 'rtk error: HOME not writable',
    });
  });

  it('calls toast success (ephemeral) when activate returns success:true', async () => {
    activateMock.mockResolvedValue({ success: true, stdout: 'wired 3 agents', stderr: '' });
    const toast = vi.fn();
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: false })]}
        toast={toast}
        t={t}
      />,
    );
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.activateAll/ }));
    await waitFor(() => expect(toast).toHaveBeenCalledTimes(1));
    expect(toast).toHaveBeenCalledWith('config.rtk.activateSuccess', 'success');
  });

  it('expanding details reveals the 3 stat cards (tokens / ratio / samples)', async () => {
    savingsMock.mockResolvedValue({ available: true, total_tokens_saved: 50_000, ratio_percent: 87, sample_count: 1234 });
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true })]}
        t={t}
      />,
    );
    // Details toggle only appears when savings.total > 0; wait for fetch.
    const toggle = await screen.findByRole('button', { name: /config\.rtk\.detailsToggle/ });
    // Collapsed by default: stats invisible.
    expect(screen.queryByText('config.rtk.statTokens')).not.toBeInTheDocument();
    fireEvent.click(toggle);
    expect(screen.getByText('config.rtk.statTokens')).toBeInTheDocument();
    expect(screen.getByText('config.rtk.statRatio')).toBeInTheDocument();
    expect(screen.getByText('config.rtk.statSamples')).toBeInTheDocument();
    // Ratio rendered rounded.
    expect(screen.getByText('87%')).toBeInTheDocument();
  });

  it('opens the responsible AI note in the shared contextual-help popup', async () => {
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: false })]}
        t={t}
      />,
    );
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.queryByText('config.rtk.sobrietyBody')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /config\.rtk\.sobrietyTitle/ }));
    expect(screen.getByRole('dialog')).toHaveTextContent('config.rtk.sobrietyBody');
    // The anchored layer takes focus once placed; Escape closes it from there (KT-2327).
    await waitFor(() => expect(screen.getByRole('dialog')).toContainElement(document.activeElement as HTMLElement));
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(screen.queryByText('config.rtk.sobrietyBody')).not.toBeInTheDocument();
  });

  it('always surfaces the "Powered by RTK" attribution link', () => {
    render(
      <CompressionSection
        agents={[mkAgent({ agent_type: 'ClaudeCode', rtk_hook_configured: true })]}
        t={t}
      />,
    );
    const link = screen.getByRole('link', { name: /RTK/ });
    expect(link).toHaveAttribute('href', expect.stringContaining('github.com/rtk-ai/rtk'));
    expect(link).toHaveAttribute('target', '_blank');
  });
});
