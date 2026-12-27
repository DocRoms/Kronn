import { useId, useState } from 'react';
import { Clock } from 'lucide-react';
import { mcps } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import { isStrongDeclined } from '../lib/strongConfirm';
import { Button } from './ui/Button';
import { Select } from './ui/Select';
import { formatStepDuration } from '../lib/agentRunProgress';
import { ActivityToggle } from './ActivityToggle';
import { StatusBadge } from './ui/StatusBadge';
import type { DiscussionMessage } from '../types/generated';
import { parseKronnToolMessage, groupToolCallsByName } from '../lib/kronnToolParser';
import type { KronnToolCall } from '../lib/kronnToolParser';
import './ToolCallsGroup.css';

interface ToolCallsGroupProps {
  messages: DiscussionMessage[];
  targetMessageId?: string | undefined;
  t: (key: string, ...args: (string | number)[]) => string;
}

const states = {
  completed: ['neutral', 'disc.toolCallCompleted'],
  failed: ['danger', 'run.status.failed'],
  cancelled: ['neutral', 'run.status.cancelled'],
  in_progress: ['info', 'run.status.running'],
  unknown: ['neutral', 'disc.toolStateUnknown'],
} as const;

// Reuse the bounded, redacted excerpt. A partial JSON record remains readable.
function describe(call: KronnToolCall) {
  const match = /^status=(completed|failed|cancelled|in_progress|unknown);\s*/.exec(call.args ?? '');
  // HTTP agents emit an explicit ok/error result instead of a status prefix.
  const result = call.source === 'kronn-internal' ? call.result : null;
  const state = match ? match[1] as keyof typeof states
    : result === 'ok' ? 'completed'
    : /^error(?::|$)/i.test(result ?? '') ? 'failed' : 'unknown';
  let input = (call.args ?? '').slice(match?.[0].length ?? 0);
  if (input === '{}' || input === 'arguments not reported') input = '';
  if (input.startsWith('{')) {
    try {
      const parsed = JSON.parse(input);
      if (typeof parsed.command === 'string' && Object.keys(parsed).length === 1) input = parsed.command;
    } catch { /* The transcript may contain only an excerpt. */ }
  }
  return { state, input, ...toolName(call) };
}

function toolName(call: KronnToolCall) {
  const mcp = /^mcp__(.+?)__(.+)$/.exec(call.name);
  // KT-1975 — a plugin that failed at startup is listed by its own name, with no tool.
  const server = mcp ? null : /^mcp__(.+)$/.exec(call.name);
  const source = mcp?.[1] ?? server?.[1] ?? (call.source === 'kronn-internal' ? 'Kronn' : null);
  return { source, name: mcp?.[2] ?? call.name, startup: server !== null };
}

export function ToolCallsGroup({ messages, targetMessageId, t }: ToolCallsGroupProps) {
  const listId = useId();
  const [expanded, setExpanded] = useState(false);
  const calls = messages.flatMap(message => {
    const call = parseKronnToolMessage(message.content);
    return call ? [{ message, call }] : [];
  });
  if (!calls.length) return null;
  const target = targetMessageId && calls.some(({ message }) => message.id === targetMessageId);
  return (
    <div className="disc-tool-calls-group" data-testid="tool-calls-group"
      data-message-id={target ? targetMessageId : undefined} data-search-current={target || undefined}>
      <ActivityToggle controls={listId} open={expanded} onToggle={() => setExpanded(value => !value)}>
        {t('common.details')} ({calls.length})
      </ActivityToggle>
      {expanded && (
        <ToolHistory key={targetMessageId} id={listId} calls={calls} targetMessageId={targetMessageId} t={t} />
      )}
    </div>
  );
}

interface ToolHistoryProps extends Pick<ToolCallsGroupProps, 't' | 'targetMessageId'> {
  id: string;
  calls: { message: DiscussionMessage; call: KronnToolCall }[];
}

function ToolHistory({ id, calls, targetMessageId, t }: ToolHistoryProps) {
  const [tool, setTool] = useState('');
  const [status, setStatus] = useState('');
  const rows = calls.map(({ message, call }) => ({ message, call, ...describe(call) }));
  const byName = new Map(rows.map(row => [row.call.name, row]));
  const counts = groupToolCallsByName(calls.map(({ call }) => call));
  const tools = counts.map(({ name: value, count }) => {
    const { name, source, startup } = byName.get(value) ?? { name: value, source: null, startup: false };
    const label = startup ? t('disc.pluginStartup') : name;
    return { value, label: `${label}${source ? ` · ${source}` : ''} (${count})` };
  });
  const statuses = (Object.keys(states) as (keyof typeof states)[]).flatMap(value => {
    const count = rows.filter(row => row.state === value).length;
    return count ? [{ value, label: `${t(states[value][1])} (${count})` }] : [];
  });
  const visible = rows.filter(({ call, state }) => (!tool || call.name === tool) && (!status || state === status));
  return (
    <div className="disc-tool-history" id={id}>
      <div className="disc-tool-filters">
        <Select size="sm" aria-label={t('disc.toolFilter')} placeholder={t('disc.allTools')}
          value={tool} onChange={setTool} options={tools} />
        <Select size="sm" aria-label={t('disc.toolStateFilter')} placeholder={t('disc.allToolStates')}
          value={status} onChange={setStatus} options={statuses} />
        {(tool || status) && (
          <div className="disc-tool-filter-result">
            <span role="status">{visible.length} / {calls.length}</span>
            <Button size="sm" variant="ghost" onClick={() => { setTool(''); setStatus(''); }}>
              {t('collection.clearFilters')}
            </Button>
          </div>
        )}
      </div>
      {visible.length === 0 ? <p className="disc-tool-empty">{t('disc.noToolMatches')}</p> : (
        <ol key={JSON.stringify([tool, status])}>
          {visible.map(({ message, call, source, name, input, state, startup }) => {
            const duration = message.duration_ms;
            const response = responseText(call, state, startup, t);
            const browser = state === 'failed' ? missingBrowser(call) : null;
            return (
              <li key={message.id} data-current={message.id === targetMessageId || undefined}>
                <div className="disc-tool-heading">
                  {source && <span>{source}</span>}
                  <code>{startup ? t('disc.pluginStartup') : name}</code>
                  {duration != null && Number.isFinite(duration) && duration >= 0 && (
                    <time dateTime={`PT${duration / 1000}S`} title={t('disc.toolDuration')}>
                      <Clock size={12} aria-hidden="true" />
                      {duration < 1000 ? `${duration} ms` : formatStepDuration(duration)}
                    </time>
                  )}
                  <StatusBadge size="sm" tone={states[state][0]}>{t(states[state][1])}</StatusBadge>
                </div>
                {name === 'git_commit' ? (
                  <div className="disc-tool-request">
                    {input ? <>
                      {t('disc.toolRequested')}
                      <pre>{commitRequest(input)}</pre>
                    </> : t('disc.toolInputUnavailable')}
                  </div>
                ) : input && <pre>{input}</pre>}
                {browser && <BrowserInstall key={browser} packageName={browser} t={t} />}
                {response && (
                  <details>
                    <summary>{t('disc.kronnToolResult')}</summary>
                    <pre>{response}</pre>
                  </details>
                )}
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
}

// HTTP tool failures carry an allowlisted reason or a bounded workspace
// diagnostic. Never infer the cause from a neighbouring call or agent reply.
const failureReasons = new Map([
  ['commit_hook', 'disc.toolCommitHook'],
  ['commit_missing', 'disc.toolCommitMissing'],
  ['commit_unchanged', 'disc.toolCommitUnchanged'],
  ['commit_repositories', 'disc.toolCommitRepositories'],
  ['commit_busy', 'disc.toolCommitBusy'],
  ['commit_stage', 'disc.toolCommitStage'],
  ['commit_message', 'disc.toolCommitMessage'],
  ['commit_access', 'disc.toolCommitAccess'],
  ['commit_root', 'disc.toolCommitRoot'],
  ['commit_files', 'disc.toolCommitFiles'],
  ['commit_git_failed', 'disc.toolCommitGitFailed'],
  ['tool_circuit_open', 'disc.toolCircuitOpen'],
  ['repeated_call_refused', 'disc.toolRepeatRefused'],
  ['round_ceiling_reached', 'disc.toolRoundLimit'],
  ['budget_exhausted', 'disc.toolBudgetLimit'],
]);

function responseText(call: KronnToolCall, state: keyof typeof states, startup: boolean, t: ToolCallsGroupProps['t']) {
  if (state !== 'failed') return call.result;
  const raw = call.result?.trim();
  if (!raw || /^error\s*:?$/i.test(raw)) return t(startup ? 'disc.pluginStartNoDetail' : 'disc.toolFailureUnknown');
  if (call.source !== 'kronn-internal' || !/^error:/i.test(raw)) return raw;
  const reason = raw.slice(6).trim();
  if (call.name === 'git_commit') {
    const exit = /^commit_exit_(\d{1,3})$/.exec(reason);
    if (exit) return t('disc.toolCommitExit', exit[1]);
  }
  const key = failureReasons.get(reason);
  return key ? t(key) : reason;
}

// The agent requested a tool. Git may never have started, so a reconstructed
// shell command would misrepresent a refusal or a replay.
function commitRequest(input: string) {
  try {
    return `git_commit(${JSON.stringify(JSON.parse(input), null, 2)})`;
  } catch {
    // Older CLI traces can be truncated. Do not complete missing arguments.
    return input;
  }
}

// KT-1975. Recognise only the pinned missing-browser hint on a failed native
// browser call. The server verifies the version and supplies every argument.
function missingBrowser(call: KronnToolCall) {
  if (call.source !== 'agent-native' || !/^mcp__.+?__browser_\w+$/.test(call.name)) return null;
  const text = call.result ?? '';
  if (!text.includes('Browser "chrome-for-testing" is not installed')) return null;
  return /\x60npx -y (@playwright\/mcp@\d+\.\d+\.\d+) install-browser chrome-for-testing\x60/.exec(text)?.[1] ?? null;
}

function BrowserInstall({ packageName, t }: { packageName: string; t: ToolCallsGroupProps['t'] }) {
  const [phase, setPhase] = useState<'idle' | 'working' | 'done' | 'failed' | 'conflict' | 'missingNpx'>('idle');
  const install = async () => {
    setPhase('working');
    try {
      setPhase(await mcps.installPlaywrightBrowser(packageName) ? 'done' : 'failed');
    } catch (error) {
      if (isStrongDeclined(error)) return setPhase('idle');
      const code = error instanceof ApiRequestError ? error.code : null;
      setPhase(code === 'conflict' ? 'conflict' : code === 'agent_prerequisite_missing' ? 'missingNpx' : 'failed');
    }
  };
  return (
    <div className="disc-browser-install">
      <code>npx -y {packageName} install-browser chrome-for-testing</code>
      {phase !== 'done' && (
        <Button size="sm" onClick={install} disabled={phase === 'working'}>
          {t(phase === 'working' ? 'disc.browserInstall.working' : 'disc.browserInstall.action')}
        </Button>
      )}
      {phase === 'done' && <span role="status">{t('disc.browserInstall.done')}</span>}
      {phase !== 'idle' && phase !== 'working' && phase !== 'done' && (
        <span role="alert">{t(`disc.browserInstall.${phase}`)}</span>
      )}
    </div>
  );
}
