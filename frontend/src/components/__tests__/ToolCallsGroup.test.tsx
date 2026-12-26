import { describe, it, expect, vi } from 'vitest';
import { mcps } from '../../lib/api';
import { ApiRequestError } from '../../lib/apiRequestError';
import { StrongConfirmDeclined } from '../../lib/strongConfirm';

vi.mock('../../lib/api', () => ({ mcps: { installPlaywrightBrowser: vi.fn() } }));
import { render, screen, fireEvent } from '@testing-library/react';
import { ToolCallsGroup } from '../ToolCallsGroup';
import type { DiscussionMessage } from '../../types/generated';

function mkMsg(content: string, timestamp: string, idSuffix: string): DiscussionMessage {
  return {
    id: `msg-${idSuffix}`,
    role: 'System',
    channel: 'main',
    content,
    agent_type: null,
    timestamp,
    tokens_used: 0,
    auth_mode: null,
    model_tier: null,
    author_pseudo: null,
    author_avatar_email: null,
  };
}

// Passthrough t : tests assert keys, not localized strings.
const t = (key: string, ...args: (string | number)[]) =>
  args.length > 0 ? `${key}:${args.join(',')}` : key;

describe('ToolCallsGroup — saved activity', () => {
  it('shows the requested tool input separately from the result, including refusals', () => {
    const messages = [
      '[kronn-internal: git_commit({"path":"/repo/sdk","files":["docs/recette/ollama.md"],"message":"fix docs"}) → error: tool_circuit_open]',
      '[kronn-internal: git_commit() → error]',
      '[kronn-internal: git_commit({"files":["src/a.rs"],"message":"fix API"}) → ok]',
    ].map((line, i) => mkMsg(line, '2026-05-22T15:00:00Z', String(i)));
    render(<ToolCallsGroup messages={messages} t={t} />);
    fireEvent.click(screen.getByRole('button'));
    const rows = screen.getAllByRole('listitem');
    expect(rows[0]).toHaveTextContent('disc.toolRequested');
    expect(rows[0].querySelector('pre')).toHaveTextContent('git_commit(');
    expect(rows[0].querySelector('pre')).toHaveTextContent('/repo/sdk');
    expect(rows[0].querySelector('pre')).toHaveTextContent('docs/recette/ollama.md');
    expect(rows[0].querySelector('pre')).toHaveTextContent('fix docs');
    expect(rows[0].querySelector('details')).toHaveTextContent('disc.toolCircuitOpen');
    expect(rows[1]).toHaveTextContent('disc.toolInputUnavailable');
    expect(rows[1]).not.toHaveTextContent('fix docs');
    expect(rows[2].querySelector('pre')).toHaveTextContent('fix API');
  });

  it('explains failures including old calls without a recorded reason', () => {
    const messages = [
      '[kronn-internal: git_commit() → error]',
      '[kronn-internal: git_commit() → error: commit_unchanged]',
      '[kronn-internal: git_commit() → error: tool_circuit_open]',
      '[kronn-internal: git_commit() → error: commit_exit_128]',
      '[kronn-internal: read_file() → error: file missing]',
      '[agent-native: Bash(status=failed; {})]',
    ].map((line, i) => mkMsg(line, '2026-05-22T15:00:00Z', String(i)));
    render(<ToolCallsGroup messages={messages} t={t} />);
    fireEvent.click(screen.getByRole('button'));
    expect(screen.getAllByText('run.status.failed')).toHaveLength(6);
    expect(screen.getAllByText('disc.toolFailureUnknown')).toHaveLength(2);
    expect(screen.getByText('disc.toolCommitUnchanged')).toBeInTheDocument();
    expect(screen.getByText('disc.toolCircuitOpen')).toBeInTheDocument();
    expect(screen.getByText('disc.toolCommitExit:128')).toBeInTheDocument();
    expect(screen.getByText('file missing')).toBeInTheDocument();
    expect(screen.queryByText('error')).toBeNull();
  });

  // KT-1975 — a plugin that failed at startup made no call: it is listed by its
  // own name, with the CLI's detail, or says the CLI gave none.
  it('lists a plugin that failed at startup by its name, with or without detail', () => {
    const messages = [
      '[agent-native: mcp__Playwright(status=failed; arguments not reported)]',
      '[agent-native: mcp__Chrome_DevTools(status=failed; arguments not reported) → spawn npx ENOENT]',
    ].map((line, i) => mkMsg(line, '2026-05-22T15:00:00Z', String(i)));
    render(<ToolCallsGroup messages={messages} t={t} />);
    fireEvent.click(screen.getByRole('button'));
    const rows = screen.getAllByRole('listitem');
    expect(rows[0]).toHaveTextContent('Playwright');
    expect(rows[0].querySelector('code')).toHaveTextContent('disc.pluginStartup');
    expect(rows[0]).toHaveTextContent('run.status.failed');
    expect(rows[0].querySelector('details')).toHaveTextContent('disc.pluginStartNoDetail');
    expect(rows[1]).toHaveTextContent('Chrome_DevTools');
    expect(rows[1].querySelector('details')).toHaveTextContent('spawn npx ENOENT');
    expect(screen.queryByText('mcp__Playwright')).toBeNull();
  });

  it('renders nothing for an empty list (defensive — guards against bad inputs)', () => {
    const { container } = render(<ToolCallsGroup messages={[]} t={t} />);
    expect(container.firstChild).toBeNull();
  });

  it('exposes the folded group as the exact target of a global search hit', () => {
    const messages = [
      mkMsg('[kronn-internal: qa_list()]', '2026-05-22T15:00:00Z', '1'),
      mkMsg('[kronn-internal: api_call({})]', '2026-05-22T15:00:01Z', '2'),
    ];
    render(<ToolCallsGroup messages={messages} targetMessageId="msg-2" t={t} />);
    const group = screen.getByTestId('tool-calls-group');
    expect(group.getAttribute('data-message-id')).toBe('msg-2');
    expect(group.getAttribute('data-search-current')).toBe('true');
  });

  it('keeps individual calls and folded results, even for long repeated runs', () => {
    const messages = Array.from({length: 12}, (_, i) =>
      mkMsg(`[kronn-internal: qa_run({"id":${i}})]`, `2026-05-22T15:00:${String(i).padStart(2, '0')}Z`, String(i)));
    const { rerender } = render(<ToolCallsGroup messages={messages} t={t} />);
    const toggle = screen.getByRole('button');
    expect(toggle).toHaveTextContent('12');
    fireEvent.click(toggle);
    rerender(<ToolCallsGroup messages={messages} t={t} />);
    expect(screen.getAllByRole('listitem')).toHaveLength(12);
    expect(screen.getByRole('option', { name: /qa_run.*12/ })).toBeInTheDocument();
    expect(screen.queryByText(/~11s/)).toBeNull();
    expect(screen.queryByText('disc.kronnToolResult')).toBeNull();
  });

  it('does not claim success or invent timings for a legacy tool without a status', () => {
    const input = mkMsg('[agent-native: Bash({"command":"pwd"})]', '2026-05-22T15:00:00Z', '1');
    const {container} = render(<ToolCallsGroup messages={[input]} t={t} />);
    fireEvent.click(screen.getByRole('button'));
    expect(screen.getByRole('listitem')).toHaveTextContent('Bash');
    expect(screen.getByText('pwd')).toBeVisible();
    expect(container.textContent).not.toContain('~');
    expect(container.textContent).not.toContain('run.status.success');
  });

  it('keeps cancelled calls and incomplete input visible with no result attached', () => {
    const input = mkMsg('[agent-native: Read(status=cancelled; {"file":"src…)]', '2026-05-22T15:00:00Z', '1');
    render(<ToolCallsGroup messages={[input]} t={t} />);
    fireEvent.click(screen.getByRole('button'));
    expect(screen.getByRole('listitem')).toHaveTextContent('run.status.cancelled');
    expect(screen.getByRole('listitem')).toHaveTextContent('src…');
    expect(screen.queryByText('disc.kronnToolResult')).toBeNull();
  });

  it('does not render a broken record as a successful call', () => {
    const input = mkMsg('[agent-native: unfinished', '2026-05-22T15:00:00Z', '1');
    const { container } = render(<ToolCallsGroup messages={[input]} t={t} />);
    expect(container.firstChild).toBeNull();
  });
});

describe('tool calls in a reply', () => {
  const mk = (body: string, id: string) => mkMsg(body, '2026-05-22T15:00:00Z', id);
  const messages = [
    mk('[kronn-internal: read_file({"path":"readme.md"}) → excerpt]', '1'),
    mk('[agent-native: command_execution(status=completed; {"command":"git status"})]', '2'),
    mk('[agent-native: mcp__aws-cloudwatch__execute_log_insights_query(status=failed; {})]', '3'),
  ];
  it('combines counted tool and state filters and resets them when reopened', () => {
    const rows = [...messages,
      mk('[agent-native: command_execution(status=failed; {"command":"false"})]', '4'),
      mk('[kronn-internal: api_call() → ok]', '5'),
      mk('[kronn-internal: api_call() → error: denied]', '6'),
    ];
    render(<ToolCallsGroup messages={rows} t={t} />);
    const toggle = screen.getByRole('button', { name: /common.details/ });
    fireEvent.click(toggle);
    const tools = screen.getByRole('combobox', { name: 'disc.toolFilter' });
    const status = screen.getByRole('combobox', { name: 'disc.toolStateFilter' });
    expect(screen.getByRole('option', { name: /command_execution.*2/ })).toBeVisible();
    expect(screen.getByRole('option', { name: /run.status.failed.*3/ })).toBeVisible();
    expect(screen.queryByText(/mcp__aws/)).toBeNull();
    fireEvent.change(status, { target: { value: 'failed' } });
    expect(screen.getAllByRole('listitem')).toHaveLength(3);
    fireEvent.change(tools, { target: { value: 'command_execution' } });
    expect(screen.getAllByRole('listitem')).toHaveLength(1);
    expect(screen.getByRole('listitem')).toHaveTextContent('false');
    fireEvent.change(status, { target: { value: 'unknown' } });
    expect(screen.queryByRole('listitem')).toBeNull();
    expect(screen.getByText('disc.noToolMatches')).toBeVisible();
    fireEvent.change(tools, { target: { value: '' } });
    expect(screen.getByRole('listitem')).toHaveTextContent('read_file');
    fireEvent.click(toggle);
    fireEvent.click(toggle);
    expect(screen.getAllByRole('listitem')).toHaveLength(6);
  });

  it('shows only per-call durations next to the correct tool, never the gap between saved messages', () => {
    const rows = [
      { ...messages[0], duration_ms: 85 },
      { ...messages[1], duration_ms: 63_000 },
      { ...messages[2], timestamp: '2026-05-22T16:00:00Z' },
    ];
    render(<ToolCallsGroup messages={rows} t={t} />);
    fireEvent.click(screen.getByRole('button'));
    const items = screen.getAllByRole('listitem');
    expect(items[0].querySelector('.disc-tool-heading')).toHaveTextContent('85 ms');
    expect(items[1].querySelector('.disc-tool-heading')).toHaveTextContent('1 min 03 s');
    expect(items[2].querySelector('time')).toBeNull();
    expect(screen.queryByText(/~/)).toBeNull();
  });

  it('uses one details disclosure for all saved commands and calls, with explicit failures', () => {
    render(<ToolCallsGroup messages={messages} t={t} />);
    const toggle = screen.getByRole('button', { name: /common.details/ });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(toggle).toHaveTextContent('3');
    expect(screen.queryByText('read_file')).toBeNull();
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const list = screen.getAllByRole('listitem');
    expect(list).toHaveLength(3);
    expect(list[0]).toHaveTextContent('read_file');
    expect(list[0]).toHaveTextContent('readme.md');
    expect(list[0].querySelector('details')).not.toHaveAttribute('open');
    expect(list[0]).toHaveTextContent('excerpt');
    expect(list[1]).toHaveTextContent('git status');
    expect(list[1]).toHaveTextContent('disc.toolCallCompleted');
    expect(list[1]).not.toHaveTextContent('run.status.success');
    expect(list[2]).toHaveTextContent('aws-cloudwatch');
    expect(list[2]).toHaveTextContent('execute_log_insights_query');
    expect(list[2]).toHaveTextContent('run.status.failed');
    fireEvent.click(toggle);
    expect(screen.queryByRole('list')).toBeNull();
  });
});

describe('Playwright browser installation', () => {
  const hint = 'Browser "chrome-for-testing" is not installed. Run `npx -y @playwright/mcp@0.0.88 install-browser chrome-for-testing` to install';
  function trace(result = hint, tool = 'mcp__Browser__browser_navigate', state = 'failed') {
    return `[agent-native: ${tool}(status=${state}; {}) → ${result}]`;
  }
  function show(...lines: string[]) {
    const messages = lines.map((line, i) => mkMsg(line, '2026-12-26T14:00:00Z', String(i)));
    render(<ToolCallsGroup messages={messages} t={t} />);
    fireEvent.click(screen.getByRole('button'));
  }

  it('offers the exact pinned browser command and sends only the package on a click', async () => {
    const install = vi.mocked(mcps.installPlaywrightBrowser).mockResolvedValueOnce(true);
    show(trace());
    expect(install).not.toHaveBeenCalled();
    expect(screen.getByText('npx -y @playwright/mcp@0.0.88 install-browser chrome-for-testing')).toBeTruthy();
    const button = screen.getByRole('button', { name: 'disc.browserInstall.action' });
    fireEvent.click(button);
    expect(button).toBeDisabled();
    expect(install).toHaveBeenCalledExactlyOnceWith('@playwright/mcp@0.0.88');
    expect(await screen.findByText('disc.browserInstall.done')).toBeTruthy();
    expect(screen.queryByText('disc.browserInstall.action')).toBeNull();
  });

  it('offers nothing for other tools, successful calls, unpinned hints or modified commands', () => {
    show(trace(hint, 'Bash'), trace(hint, 'mcp__name__read_file'), trace(hint, undefined, 'completed'),
      trace(hint.replace('0.0.88', 'latest')), trace(hint.replace('chrome-for-testing`', 'chrome-for-testing --extra`')));
    expect(screen.queryByText('disc.browserInstall.action')).toBeNull();
  });

  it('keeps the action available after a declined confirmation and explains a version conflict', async () => {
    vi.mocked(mcps.installPlaywrightBrowser)
      .mockRejectedValueOnce(new StrongConfirmDeclined(new ApiRequestError('declined')))
      .mockRejectedValueOnce(new ApiRequestError('old', 'conflict'));
    show(trace());
    fireEvent.click(screen.getByText('disc.browserInstall.action'));
    const retry = await screen.findByText('disc.browserInstall.action');
    expect(screen.queryByRole('alert')).toBeNull();
    fireEvent.click(retry);
    expect(await screen.findByText('disc.browserInstall.conflict')).toBeTruthy();
  });
});
