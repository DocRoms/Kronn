/**
 * 2026-05-29 — SSE-streaming methods of api.ts that drive the live UIs
 * (audit progress, multi-agent debate, workflow run view). `_streamSSE`
 * (chat) is covered by `streaming.test.ts` and `fullAuditStream` by
 * `api.fullAuditStream.legacyDocs.test.ts`; this file pins the remaining
 * streamers:
 *   - projects.auditStream / partialAuditStream  (fetchAndParseSSE based)
 *   - discussions.orchestrate                    (inline getReader loop)
 *   - discussions.sendMessageStream / runAgent   (delegate to _streamSSE)
 *   - workflows.triggerStream                    (inline getReader loop)
 *   - workflows.testStepStream                   (parseSSEStream based)
 *
 * These are the paths where "client sees a spinner but the event never
 * fires" bugs hide — so we assert the full event→handler dispatch table,
 * the HTTP-error path, and the abort path on a representative subset.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import fr from '../i18n/locales/fr';

function makeSSEStream(events: string[]): ReadableStream<Uint8Array> {
  const encoder = new TextEncoder();
  return new ReadableStream({
    start(controller) {
      for (const event of events) controller.enqueue(encoder.encode(event));
      controller.close();
    },
  });
}

/** Mock fetch to stream the given raw SSE event strings. */
function mockStreamingFetch(events: string[], status = 200) {
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue({
    ok: status >= 200 && status < 300,
    status,
    body: makeSSEStream(events),
    headers: { get: () => null },
  }));
}

/** Mock fetch that rejects with an AbortError (signal aborted before/at fetch). */
function mockAbortingFetch() {
  const err = Object.assign(new Error('aborted'), { name: 'AbortError' });
  vi.stubGlobal('fetch', vi.fn().mockRejectedValue(err));
}

function sse(event: string, data: unknown): string {
  return `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
}

beforeEach(() => { vi.resetModules(); });
afterEach(() => { vi.restoreAllMocks(); });

describe('ollama.pull', () => {
  it('preserves the SSE event name when event and data arrive in separate network chunks', async () => {
    mockStreamingFetch([
      'event: success\n',
      'data: {"status":"success","digest":null,"completed":null,"total":null}\n\n',
    ]);
    const { ollama } = await import('../api');
    const onSuccess = vi.fn();
    const onError = vi.fn();
    await ollama.pull('llama3.2:1b', { onProgress: vi.fn(), onSuccess, onError }, new AbortController().signal);
    expect(onSuccess).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();
  });

  it('turns a clean EOF without a terminal event into an actionable error', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    mockStreamingFetch([sse('progress', { status: 'pulling manifest', digest: null, completed: null, total: null })]);
    await (await import('../i18n')).loadLocale('fr');
    const { ollama } = await import('../api');
    const onError = vi.fn();
    await ollama.pull('llama3.2:1b', { onProgress: vi.fn(), onSuccess: vi.fn(), onError }, new AbortController().signal);
    // KT-2386 — a lost download stopped: the person starts it again.
    expect(onError).toHaveBeenCalledWith(fr['stream.downloadLost']);
  });

  it('surfaces the shared SSE limiter error payload', async () => {
    mockStreamingFetch([sse('error', { error: 'sse stream idle for 600s, server closed' })]);
    const { ollama } = await import('../api');
    const onError = vi.fn();
    await ollama.pull('llama3.2:1b', { onProgress: vi.fn(), onSuccess: vi.fn(), onError }, new AbortController().signal);
    expect(onError).toHaveBeenCalledWith('sse stream idle for 600s, server closed');
  });

  it('aborting an active pull cancels the fetch body reader without reporting an error', async () => {
    const encoder = new TextEncoder();
    let upstreamCancelled = false;
    let streamController!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        streamController = controller;
        controller.enqueue(encoder.encode(sse('progress', {
          status: 'downloading', digest: 'sha256:abc', completed: 1, total: 10,
        })));
      },
    });
    vi.stubGlobal('fetch', vi.fn((_url: string, options: RequestInit) => {
      options.signal?.addEventListener('abort', () => {
        upstreamCancelled = true;
        streamController.error(new DOMException('aborted', 'AbortError'));
      }, { once: true });
      return Promise.resolve({ ok: true, status: 200, body, headers: { get: () => null } });
    }));
    const { ollama } = await import('../api');
    const controller = new AbortController();
    const onProgress = vi.fn();
    const onError = vi.fn();
    const pulling = ollama.pull('llama3.2:1b', { onProgress, onSuccess: vi.fn(), onError }, controller.signal);
    await vi.waitFor(() => expect(onProgress).toHaveBeenCalledTimes(1));
    controller.abort();
    await pulling;
    expect(upstreamCancelled).toBe(true);
    expect(onError).not.toHaveBeenCalled();
  });
});

// ════════════════════════════════════════════════════════════════════════════
// projects.partialAuditStream — carries the generic SSE dispatch coverage
// (HTTP error, double-done, abort-as-done) since the legacy auditStream /
// POST /ai-audit pair was removed with its lease-bypassing backend route.
// ════════════════════════════════════════════════════════════════════════════
describe('projects.partialAuditStream', () => {
  const REQ = { agent: 'ClaudeCode', steps: [1] } as never;

  it('step_error is NON-terminal (onStepError), event:error is terminal (onError, onDone sealed)', async () => {
    mockStreamingFetch([
      sse('step_error', { error: 'step 3 blew up', step: 3 }),
      sse('error', { error: 'fatal' }),
    ]);
    const { projects } = await import('../api');
    const onError = vi.fn();
    const onStepError = vi.fn();
    const onDone = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onStepError, onDone, onError,
    });
    expect(onStepError).toHaveBeenCalledWith('step 3 blew up', 3);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith('fatal');
    expect(onDone).not.toHaveBeenCalled();
  });

  it('surfaces an HTTP error as a single terminal onError — onDone never fires', async () => {
    mockStreamingFetch([], 500);
    const { projects } = await import('../api');
    const onError = vi.fn();
    const onDone = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith('HTTP 500');
    expect(onDone).not.toHaveBeenCalled();
  });

  // Satisfies every matrix-v2 invariant for REQ (steps: [1]).
  const START_OK = { total_steps: 1, requested_steps: [1] };
  const DONE_OK = { status: 'complete', succeeded_steps: [1], unchanged_steps: [], failed_steps: [],
                    discussion_id: 'd-ok', audit_run_id: 'r-ok' };

  it('calls onDone exactly once even if a done event precedes stream close', async () => {
    mockStreamingFetch([sse('start', START_OK), sse('done', DONE_OK), sse('done', DONE_OK)]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError: vi.fn(),
    });
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it('reports a single-agent refresh without ending the stream', async () => {
    mockStreamingFetch([
      sse('start', START_OK),
      sse('single_agent', { message: 'single-agent' }),
      sse('done', { ...DONE_OK, cross_agent_skipped: true }),
    ]);
    const { projects } = await import('../api');
    const onSingleAgent = vi.fn();
    const onDone = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onSingleAgent, onDone, onError: vi.fn(),
    });
    expect(onSingleAgent).toHaveBeenCalledTimes(1);
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(onDone.mock.calls[0][0]?.status).toBe('complete');
  });

  it('treats an aborted fetch as a clean done (no error)', async () => {
    mockAbortingFetch();
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    const controller = new AbortController();
    controller.abort();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    }, controller.signal);
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(onDone).toHaveBeenCalledWith(undefined);
    expect(onError).not.toHaveBeenCalled();
  });

  it('an EOF without any terminal event is a terminal failure, never a clean done', async () => {
    // A backend crash / proxy cut after start must not bypass the terminal
    // seal by simply closing the socket (the MCP bridge distinguishes
    // stream_closed the same way).
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    mockStreamingFetch([sse('start', START_OK)]);
    await (await import('../i18n')).loadLocale('fr');
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost']);
    expect(onDone).not.toHaveBeenCalled();
  });

  it('dispatches validation_created and the done payload (A5 scoped validation)', async () => {
    mockStreamingFetch([
      sse('start', { total_steps: 1, requested_steps: [1] }),
      sse('step_start', { step: 3, progress: 1, total: 1, file: 'x' }),
      sse('step_done', { step: 3, success: true }),
      sse('validation_created', { discussion_id: 'd-scoped' }),
      sse('done', { status: 'complete', discussion_id: 'd-scoped', audit_run_id: 'run-9',
                    succeeded_steps: [1], unchanged_steps: [], failed_steps: [] }),
    ]);
    const { projects } = await import('../api');
    const onValidationCreated = vi.fn();
    const onDone = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(),
      onValidationCreated, onDone, onError: vi.fn(),
    });
    expect(onValidationCreated).toHaveBeenCalledWith('d-scoped');
    expect(onDone).toHaveBeenCalledWith({
      status: 'complete', discussionId: 'd-scoped', auditRunId: 'run-9',
      succeededSteps: [1], unchangedSteps: [], failedSteps: [],
    });
  });

  it('an interrupted done carries its status, null ids and the partition', async () => {
    mockStreamingFetch([
      sse('start', { total_steps: 2, requested_steps: [3, 8] }),
      sse('step_unchanged', { step: 3, file: 'docs/repo-map.md' }),
      sse('done', { status: 'interrupted', succeeded_steps: [], unchanged_steps: [3], failed_steps: [8],
                    audit_run_id: 'r-int' }),
    ]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onStepUnchanged = vi.fn();
    await projects.partialAuditStream('p-1', { agent: 'ClaudeCode', steps: [3, 8] } as never, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onStepUnchanged, onDone, onError: vi.fn(),
    });
    expect(onStepUnchanged).toHaveBeenCalledWith(3, 'docs/repo-map.md');
    expect(onDone).toHaveBeenCalledWith({
      status: 'interrupted', discussionId: null, auditRunId: 'r-int',
      succeededSteps: [], unchangedSteps: [3], failedSteps: [8],
    });
  });

  it('POSTs to /partial-audit and dispatches events', async () => {
    mockStreamingFetch([
      sse('start', { total_steps: 1, requested_steps: [4] }),
      sse('step_start', { step: 4, total: 4, file: 'x' }),
      sse('step_done', { step: 4, success: false }),
      sse('done', { status: 'interrupted', succeeded_steps: [], unchanged_steps: [], failed_steps: [4],
                    audit_run_id: 'r-4' }),
    ]);
    const { projects } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    const h = { onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone: vi.fn(), onError: vi.fn() };
    await projects.partialAuditStream('p-1', { agent: 'ClaudeCode', steps: [4] }, h);
    expect(fetchSpy.mock.calls[0][0]).toMatch(/\/api\/projects\/p-1\/partial-audit$/);
    expect(h.onStepStart).toHaveBeenCalledWith(4, 4, 'x');
    expect(h.onStepDone).toHaveBeenCalledWith(4, false);
    expect(h.onDone).toHaveBeenCalledTimes(1);
  });

  /** A refused done payload: onError exactly once, onDone NEVER — the error
   *  callback owns the closure, a second callback would double the toasts. */
  async function expectRefused(payload: unknown, errorMatch: string) {
    mockStreamingFetch([sse('start', START_OK), sse('done', payload)]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(expect.stringContaining(errorMatch));
    expect(onDone).not.toHaveBeenCalled();
  }

  it('an empty done payload is refused — onError once, onDone never', async () => {
    await expectRefused({}, 'Malformed audit done event');
  });

  it('an unknown done status is refused, not coerced to complete', async () => {
    await expectRefused(
      { status: 'accepted', succeeded_steps: [1], unchanged_steps: [], failed_steps: [] },
      'Malformed audit done event',
    );
  });

  it('a malformed step list is refused even with a valid status', async () => {
    await expectRefused(
      { status: 'complete', succeeded_steps: 'all', unchanged_steps: [], failed_steps: [] },
      'succeededSteps',
    );
  });

  it('a done without audit_run_id is refused whatever the status', async () => {
    await expectRefused(
      { status: 'interrupted', succeeded_steps: [], unchanged_steps: [], failed_steps: [1] },
      'missing audit_run_id',
    );
    await expectRefused(
      { status: 'no_change', succeeded_steps: [], unchanged_steps: [1], failed_steps: [] },
      'missing audit_run_id',
    );
  });

  it('overlapping step lists are refused', async () => {
    await expectRefused(
      { status: 'complete', succeeded_steps: [1], unchanged_steps: [1], failed_steps: [],
        discussion_id: 'd', audit_run_id: 'r' },
      'overlap',
    );
  });

  it('a partition that misses a requested step is refused', async () => {
    await expectRefused(
      { status: 'no_change', succeeded_steps: [], unchanged_steps: [], failed_steps: [] },
      'partition',
    );
  });

  it('complete without a validation discussion is refused, never a silent success', async () => {
    await expectRefused(
      { status: 'complete', succeeded_steps: [1], unchanged_steps: [], failed_steps: [],
        audit_run_id: 'r-1' },
      'validation discussion',
    );
  });

  it('interrupted carrying a discussion is refused', async () => {
    await expectRefused(
      { status: 'interrupted', succeeded_steps: [], unchanged_steps: [], failed_steps: [1],
        discussion_id: 'd-forged', audit_run_id: 'r-1' },
      'cannot carry a discussion',
    );
  });

  /** KT-1207 — done steps carry their scoped validation, whatever the status. */
  async function expectAccepted(requested: number[], payload: unknown) {
    mockStreamingFetch([sse('start', { total_steps: requested.length, requested_steps: requested }), sse('done', payload)]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', { agent: 'ClaudeCode', steps: requested } as never, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).not.toHaveBeenCalled();
    return onDone.mock.calls[0][0];
  }

  it('an interrupted run with a done step carries its scoped validation', async () => {
    const info = await expectAccepted([3, 8], {
      status: 'interrupted', succeeded_steps: [3], unchanged_steps: [], failed_steps: [8],
      discussion_id: 'd-done', audit_run_id: 'r-1',
    });
    expect(info).toMatchObject({ status: 'interrupted', discussionId: 'd-done', failedSteps: [8] });
  });

  it('a re-verified run carries a validation or none', async () => {
    const opened = await expectAccepted([3], {
      status: 'no_change', succeeded_steps: [], unchanged_steps: [3], failed_steps: [],
      discussion_id: 'd-reverified', audit_run_id: 'r-1',
    });
    expect(opened).toMatchObject({ status: 'no_change', discussionId: 'd-reverified' });
    const restored = await expectAccepted([3], {
      status: 'no_change', succeeded_steps: [], unchanged_steps: [3], failed_steps: [],
      audit_run_id: 'r-2',
    });
    expect(restored).toMatchObject({ status: 'no_change', discussionId: null });
  });

  it('a baseline reorder is legitimate: the done partition follows the CANONICAL start list', async () => {
    // The request names pre-reorder step 3; the backend re-routes it (by
    // ai_file) to slot 4 and says so in `start.requested_steps` — the done
    // partition [4] must be accepted even though req.steps was [3].
    mockStreamingFetch([
      sse('start', { total_steps: 1, requested_steps: [4] }),
      sse('done', { status: 'complete', succeeded_steps: [4], unchanged_steps: [], failed_steps: [],
                    discussion_id: 'd-reroute', audit_run_id: 'r-reroute' }),
    ]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', { agent: 'ClaudeCode', steps: [3] } as never, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).not.toHaveBeenCalled();
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({
      status: 'complete', succeededSteps: [4],
    }));
  });

  it('after a reorder, a done partition over the ORIGINAL request numbers is refused', async () => {
    mockStreamingFetch([
      sse('start', { total_steps: 1, requested_steps: [4] }),
      sse('done', { status: 'complete', succeeded_steps: [3], unchanged_steps: [], failed_steps: [],
                    discussion_id: 'd', audit_run_id: 'r' }),
    ]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', { agent: 'ClaudeCode', steps: [3] } as never, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).toHaveBeenCalledWith(expect.stringContaining('partition'));
    expect(onDone).not.toHaveBeenCalled();
  });

  it('a done before any start is refused — no canonical list to validate against', async () => {
    mockStreamingFetch([sse('done', DONE_OK)]);
    const { projects } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onDone, onError,
    });
    expect(onError).toHaveBeenCalledWith(expect.stringContaining('done before start'));
    expect(onDone).not.toHaveBeenCalled();
  });

  it('a mid-run spawn failure flows step_error → step_done → done interrupted, no terminal onError', async () => {
    mockStreamingFetch([
      sse('start', START_OK),
      sse('step_error', { error: 'spawn failed', step: 1 }),
      sse('step_done', { step: 1, success: false, outcome: 'failed', file: 'docs/x.md' }),
      sse('done', { status: 'interrupted', succeeded_steps: [], unchanged_steps: [], failed_steps: [1],
                    audit_run_id: 'r-1' }),
    ]);
    const { projects } = await import('../api');
    const onStepError = vi.fn();
    const onStepDone = vi.fn();
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone, onStepError, onDone, onError,
    });
    expect(onStepError).toHaveBeenCalledWith('spawn failed', 1);
    expect(onStepDone).toHaveBeenCalledWith(1, false);
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ status: 'interrupted' }));
    expect(onError).not.toHaveBeenCalled();
  });

  it('a mid-run stamp warning is non-terminal: the step still closes and done stays complete', async () => {
    mockStreamingFetch([
      sse('start', START_OK),
      sse('warning', { message: 'Step 1 (docs/x.md): audit-date stamp failed: disk full' }),
      sse('step_done', { step: 1, success: true, outcome: 'succeeded', file: 'docs/x.md' }),
      sse('done', DONE_OK),
    ]);
    const { projects } = await import('../api');
    const onWarning = vi.fn();
    const onStepDone = vi.fn();
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone, onWarning, onDone, onError,
    });
    expect(onWarning).toHaveBeenCalledWith(expect.stringContaining('stamp failed'));
    expect(onStepDone).toHaveBeenCalledWith(1, true);
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ status: 'complete' }));
    expect(onError).not.toHaveBeenCalled();
  });

  it('a post-commit baseline warning is non-terminal: onWarning then done complete', async () => {
    mockStreamingFetch([
      sse('start', START_OK),
      sse('warning', { message: 'Baseline write failed: disk full' }),
      sse('done', DONE_OK),
    ]);
    const { projects } = await import('../api');
    const onWarning = vi.fn();
    const onDone = vi.fn();
    const onError = vi.fn();
    await projects.partialAuditStream('p-1', REQ, {
      onStepStart: vi.fn(), onChunk: vi.fn(), onStepDone: vi.fn(), onWarning, onDone, onError,
    });
    expect(onWarning).toHaveBeenCalledWith(expect.stringContaining('Baseline write failed'));
    expect(onDone).toHaveBeenCalledWith(expect.objectContaining({ status: 'complete' }));
    expect(onError).not.toHaveBeenCalled();
  });
});

// ════════════════════════════════════════════════════════════════════════════
// discussions.orchestrate (inline reader loop, richer event set)
// ════════════════════════════════════════════════════════════════════════════
describe('discussions.orchestrate', () => {
  it('dispatches system / round / agent_start / chunk / agent_done / done', async () => {
    mockStreamingFetch([
      sse('system', { text: 'debate starting' }),
      sse('round', { round: 1, total: 3 }),
      sse('agent_start', { agent: 'Alpha', agent_type: 'ClaudeCode', round: 1 }),
      sse('chunk', { text: 'my take', agent: 'Alpha', agent_type: 'ClaudeCode', round: 1 }),
      sse('agent_done', { agent: 'Alpha', agent_type: 'ClaudeCode', round: 1 }),
      sse('done', {}),
    ]);
    const { discussions } = await import('../api');
    const h = {
      onSystem: vi.fn(), onRound: vi.fn(), onAgentStart: vi.fn(),
      onChunk: vi.fn(), onAgentDone: vi.fn(), onDone: vi.fn(), onError: vi.fn(),
    };
    await discussions.orchestrate('d-1', {} as never, h);
    expect(h.onSystem).toHaveBeenCalledWith('debate starting');
    expect(h.onRound).toHaveBeenCalledWith(1, 3);
    expect(h.onAgentStart).toHaveBeenCalledWith('Alpha', 'ClaudeCode', 1);
    expect(h.onChunk).toHaveBeenCalledWith('my take', 'Alpha', 'ClaudeCode', 1);
    expect(h.onAgentDone).toHaveBeenCalledWith('Alpha', 'ClaudeCode', 1);
    expect(h.onDone).toHaveBeenCalledTimes(1);
  });

  it('surfaces an HTTP error', async () => {
    mockStreamingFetch([], 503);
    const { discussions } = await import('../api');
    const onError = vi.fn();
    await discussions.orchestrate('d-1', {} as never, {
      onSystem: vi.fn(), onRound: vi.fn(), onAgentStart: vi.fn(),
      onChunk: vi.fn(), onAgentDone: vi.fn(), onDone: vi.fn(), onError,
    });
    expect(onError).toHaveBeenCalledWith('HTTP 503');
  });

  it('treats an aborted fetch as a clean done', async () => {
    mockAbortingFetch();
    const { discussions } = await import('../api');
    const onDone = vi.fn();
    const onError = vi.fn();
    await discussions.orchestrate('d-1', {} as never, {
      onSystem: vi.fn(), onRound: vi.fn(), onAgentStart: vi.fn(),
      onChunk: vi.fn(), onAgentDone: vi.fn(), onDone, onError,
    });
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();
  });
});

// ════════════════════════════════════════════════════════════════════════════
// discussions.sendMessageStream / reviseMessageStream / runAgent — delegate to _streamSSE
// ════════════════════════════════════════════════════════════════════════════
describe('discussions.sendMessageStream / reviseMessageStream / runAgent', () => {
  it('words a refused send in the stored language with its byte limit and no receipt', async () => {
    await (await import('../i18n')).loadLocale('fr');
    mockStreamingFetch([sse('error', { error: 'Message too long', error_code: 'discussion_text_limit', error_params: { max: '12345' } })]);
    const { discussions } = await import('../api');
    const onError = vi.fn();
    const accepted = vi.fn();
    await discussions.sendMessageStream('d-1', { content: 'message' } as never, vi.fn(), vi.fn(), onError, undefined, undefined, undefined, accepted);
    expect(onError).toHaveBeenCalledWith(
      fr['refusal.discussionTextLimit']?.replace('{0}', '12345'),
      expect.objectContaining({ code: 'discussion_text_limit' }),
    );
    expect(accepted).not.toHaveBeenCalled();
  });

  it('keeps the invalid target alongside the translated guidance on an HTTP revision refusal', async () => {
    await (await import('../i18n')).loadLocale('fr');
    const { discussions } = await import('../api');
    const raw = 'CLI target 102 is not part of this discussion';
    vi.spyOn(globalThis, 'fetch').mockResolvedValueOnce(Response.json({
      error: raw, error_code: 'discussion_targets',
    }, { status: 400 }));
    const onError = vi.fn();
    await discussions.reviseMessageStream('d-1', {} as never, vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith(
      fr['refusal.discussionTargets'] + '\n' + raw, expect.objectContaining({ code: 'discussion_targets' }),
    );
  });

  it('keeps the previous recovery signal for the retry banner', async () => {
    mockStreamingFetch([sse('error', { error: 'partial_pending', blocking_message_id: 'prior' })]);
    const { discussions } = await import('../api');
    const onError = vi.fn();
    await discussions.sendMessageStream('d-1', { content: 'message' } as never, vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith('partial_pending');
  });

  it('sendMessageStream streams chunks then done, POSTing to /messages', async () => {
    mockStreamingFetch([sse('chunk', { text: 'hi' }), sse('done', {})]);
    const { discussions } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    const onChunk = vi.fn(); const onDone = vi.fn(); const onError = vi.fn();
    await discussions.sendMessageStream('d-1', { content: 'hi' } as never, onChunk, onDone, onError);
    expect(fetchSpy.mock.calls[0][0]).toMatch(/\/api\/discussions\/d-1\/messages$/);
    expect(onChunk).toHaveBeenCalledWith('hi');
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();
  });

  it('treats an accepted stream EOF without done as an interruption', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    mockStreamingFetch([
      sse('accepted', { message_id: 'u-1', sort_order: 1, duplicate: false }),
      sse('chunk', { text: 'saved prefix' }),
    ]);
    await (await import('../i18n')).loadLocale('fr');
    const { discussions } = await import('../api');
    const onChunk = vi.fn();
    const onDone = vi.fn();
    const onError = vi.fn();
    const onAccepted = vi.fn();

    await discussions.sendMessageStream(
      'd-1',
      { content: 'hi' } as never,
      onChunk,
      onDone,
      onError,
      undefined,
      undefined,
      undefined,
      onAccepted,
    );

    expect(onAccepted).toHaveBeenCalledWith({
      message_id: 'u-1', sort_order: 1, duplicate: false,
    });
    expect(onChunk).toHaveBeenCalledWith('saved prefix');
    expect(onDone).not.toHaveBeenCalled();
    // KT-2386 — the reply goes on server-side: the person reopens it.
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost']);
  });

  it('passes on whether the custom-API description was placed masked (KT-2343)', async () => {
    mockStreamingFetch([
      sse('accepted', { message_id: 'u-2', sort_order: 3, duplicate: false, description_masked: true }),
      sse('done', {}),
    ]);
    const { discussions } = await import('../api');
    const onAccepted = vi.fn();

    await discussions.sendMessageStream(
      'd-1',
      { content: 'hi', assistant_description: 'use token=abc' } as never,
      vi.fn(),
      vi.fn(),
      vi.fn(),
      undefined,
      undefined,
      undefined,
      onAccepted,
    );

    expect(onAccepted).toHaveBeenCalledWith({
      message_id: 'u-2', sort_order: 3, duplicate: false, description_masked: true,
    });
  });

  it('runAgent POSTs to /run with a null body', async () => {
    mockStreamingFetch([sse('chunk', { text: 'go' }), sse('done', {})]);
    const { discussions } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    const onChunk = vi.fn(); const onDone = vi.fn();
    await discussions.runAgent('d-1', onChunk, onDone, vi.fn());
    expect(fetchSpy.mock.calls[0][0]).toMatch(/\/api\/discussions\/d-1\/run$/);
    expect((fetchSpy.mock.calls[0][1] as { body?: string }).body).toBeUndefined();
    expect(onChunk).toHaveBeenCalledWith('go');
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it('runAgent reuses the supplied idempotency key', async () => {
    mockStreamingFetch([sse('done', {})]);
    const { discussions } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    await discussions.runAgent(
      'd-1',
      vi.fn(),
      vi.fn(),
      vi.fn(),
      undefined,
      undefined,
      'f26d0055-8f73-443f-b05e-92c77e3eefc8',
    );
    const opts = fetchSpy.mock.calls[0][1] as { body?: string };
    expect(JSON.parse(opts.body ?? '{}')).toEqual({
      idempotency_key: 'f26d0055-8f73-443f-b05e-92c77e3eefc8',
    });
  });

  // KT-1607 — `/run` on a job that is not streamable: a settled failure is a
  // terminal `error`, a job still owed its automatic retry is only a `log`.
  it('runAgent reports a settled failure as an error', async () => {
    mockStreamingFetch([
      sse('error', { error: 'The agent run failed: HTTP 413', dispatch_id: 'j-1' }),
      sse('complete', {}),
    ]);
    const { discussions } = await import('../api');
    const onLog = vi.fn(); const onError = vi.fn();
    await discussions.runAgent('d-1', vi.fn(), vi.fn(), onError, undefined, onLog);
    expect(onError).toHaveBeenCalledWith('The agent run failed: HTTP 413');
    expect(onLog).not.toHaveBeenCalled();
  });

  it('runAgent shows a job waiting to retry as a log, not as an error', async () => {
    const retry = 'Retrying: the agent run failed (boom); next attempt at 2026-11-10T10:00:00+00:00';
    mockStreamingFetch([
      sse('log', { text: retry, dispatch_id: 'j-1', retry_at: '2026-11-10T10:00:00+00:00' }),
      sse('complete', {}),
    ]);
    const { discussions } = await import('../api');
    const onLog = vi.fn(); const onError = vi.fn(); const onDone = vi.fn();
    await discussions.runAgent('d-1', vi.fn(), onDone, onError, undefined, onLog);
    expect(onLog).toHaveBeenCalledWith(retry);
    expect(onError).not.toHaveBeenCalled();
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it('reviseMessageStream forwards the atomic revision receipt', async () => {
    const receipt = {
      event_id: 'revision-event',
      message_id: 'user-message',
      sort_order: 43,
      revision: '2026-07-26T10:00:00Z',
      dispatch_job_id: 'dispatch-job',
      duplicate: false,
    };
    mockStreamingFetch([
      sse('message_revised', receipt),
      sse('chunk', { text: 'new reply' }),
      sse('done', {}),
    ]);
    const { discussions } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    const onChunk = vi.fn();
    const onRevised = vi.fn();
    await discussions.reviseMessageStream(
      'd-1',
      {
        message_id: 'user-message',
        content: 'edited',
        expected_revision: '2026-07-26T09:00:00Z',
        idempotency_key: 'revision-key',
      } as never,
      onChunk,
      vi.fn(),
      vi.fn(),
      undefined,
      undefined,
      undefined,
      onRevised,
    );

    expect(fetchSpy.mock.calls[0][0]).toMatch(/\/api\/discussions\/d-1\/messages\/revise$/);
    expect(JSON.parse((fetchSpy.mock.calls[0][1] as { body: string }).body)).toMatchObject({
      message_id: 'user-message',
      idempotency_key: 'revision-key',
    });
    expect(onRevised).toHaveBeenCalledWith({ ...receipt, dropped_targets: 0 });
    expect(onChunk).toHaveBeenCalledWith('new reply');
  });

  it('reviseMessageStream reports how many departed targets the server dropped', async () => {
    mockStreamingFetch([
      sse('message_revised', {
        event_id: 'e', message_id: 'm', sort_order: 3, revision: 'r',
        dispatch_job_id: null, duplicate: false, dropped_targets: 2,
      }),
      sse('done', {}),
    ]);
    const { discussions } = await import('../api');
    const onRevised = vi.fn();
    await discussions.reviseMessageStream(
      'd-1',
      { message_id: 'm', content: 'x', expected_revision: 'r', idempotency_key: 'k' } as never,
      vi.fn(), vi.fn(), vi.fn(), undefined, undefined, undefined, onRevised,
    );
    expect(onRevised).toHaveBeenCalledWith(expect.objectContaining({ dropped_targets: 2 }));
  });

  it.each([
    ['a plain-text reason is appended', { error: 'An agent response is already in progress' }, 'HTTP 409: An agent response is already in progress'],
    ['a JSON-encoded reason is left out', { error: '{"error":"revision_conflict"}' }, 'HTTP 409'],
    ['no reason leaves the bare status', { success: false }, 'HTTP 409'],
  ])('a refused revise: %s', async (_name, body, expected) => {
    vi.stubGlobal('fetch', vi.fn().mockResolvedValue(new Response(JSON.stringify(body), {
      status: 409,
      headers: { 'content-type': 'application/json' },
    })));
    const { discussions } = await import('../api');
    const onError = vi.fn();
    await discussions.reviseMessageStream(
      'd-1',
      { message_id: 'm', content: 'x', expected_revision: 'r', idempotency_key: 'k' } as never,
      vi.fn(), vi.fn(), onError,
    );
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(expected);
  });

  it('forwards log events to onLog', async () => {
    mockStreamingFetch([sse('log', { text: '🔧 ran a tool' }), sse('done', {})]);
    const { discussions } = await import('../api');
    const onLog = vi.fn();
    await discussions.sendMessageStream('d-1', { content: 'x' } as never, vi.fn(), vi.fn(), vi.fn(), undefined, undefined, onLog);
    expect(onLog).toHaveBeenCalledWith('🔧 ran a tool');
  });

  it('forwards the durable accepted receipt before stream chunks', async () => {
    mockStreamingFetch([
      sse('accepted', {
        message_id: 'bb995ddb-a19f-4536-810e-3cb1ec08f012',
        sort_order: 42,
        duplicate: false,
      }),
      sse('chunk', { text: 'reply' }),
      sse('done', {}),
    ]);
    const { discussions } = await import('../api');
    const calls: string[] = [];
    const onAccepted = vi.fn(() => calls.push('accepted'));
    const onChunk = vi.fn(() => calls.push('chunk'));

    await discussions.sendMessageStream(
      'd-1',
      {
        content: 'hello',
        client_message_id: 'bb995ddb-a19f-4536-810e-3cb1ec08f012',
      } as never,
      onChunk,
      vi.fn(),
      vi.fn(),
      undefined,
      undefined,
      undefined,
      onAccepted,
    );

    expect(onAccepted).toHaveBeenCalledWith({
      message_id: 'bb995ddb-a19f-4536-810e-3cb1ec08f012',
      sort_order: 42,
      duplicate: false,
    });
    expect(calls).toEqual(['accepted', 'chunk']);
  });
});

// ════════════════════════════════════════════════════════════════════════════
// workflows.triggerStream (inline reader loop + run_start/step_progress)
// ════════════════════════════════════════════════════════════════════════════
describe('workflows.triggerStream', () => {
  it('dispatches run_start / step_start / step_progress / step_done / run_done', async () => {
    mockStreamingFetch([
      sse('run_start', { run_id: 'run-42' }),
      sse('step_start', { step_name: 'build', step_index: 0, total_steps: 2 }),
      sse('step_progress', { text: 'compiling' }),
      sse('step_done', { name: 'build', status: 'Ok' }),
      sse('run_done', { status: 'Completed' }),
    ]);
    const { workflows } = await import('../api');
    const onStepStart = vi.fn(); const onStepDone = vi.fn(); const onRunDone = vi.fn();
    const onError = vi.fn(); const onStepProgress = vi.fn(); const onRunStart = vi.fn();
    await workflows.triggerStream('wf-1', onStepStart, onStepDone, onRunDone, onError, undefined, undefined, onStepProgress, onRunStart);
    expect(onRunStart).toHaveBeenCalledWith('run-42');
    expect(onStepStart).toHaveBeenCalledWith({ step_name: 'build', step_index: 0, total_steps: 2 });
    expect(onStepProgress).toHaveBeenCalledWith('compiling');
    expect(onStepDone).toHaveBeenCalledWith({ name: 'build', status: 'Ok' });
    expect(onRunDone).toHaveBeenCalledWith({ status: 'Completed' });
    expect(onError).not.toHaveBeenCalled();
  });

  it('sends variables as a JSON body when provided', async () => {
    mockStreamingFetch([sse('run_done', { status: 'Completed' })]);
    const { workflows } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    await workflows.triggerStream('wf-1', vi.fn(), vi.fn(), vi.fn(), vi.fn(), undefined, { env: 'prod' });
    const opts = fetchSpy.mock.calls[0][1] as { headers: Record<string, string>; body: string };
    expect(opts.headers['Content-Type']).toBe('application/json');
    expect(JSON.parse(opts.body)).toEqual({ variables: { env: 'prod' } });
  });

  it('omits the body when variables is empty', async () => {
    mockStreamingFetch([sse('run_done', { status: 'Completed' })]);
    const { workflows } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    await workflows.triggerStream('wf-1', vi.fn(), vi.fn(), vi.fn(), vi.fn(), undefined, {});
    expect((fetchSpy.mock.calls[0][1] as { body?: string }).body).toBeUndefined();
  });

  it('surfaces an HTTP error', async () => {
    mockStreamingFetch([], 500);
    const { workflows } = await import('../api');
    const onError = vi.fn();
    await workflows.triggerStream('wf-1', vi.fn(), vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith('HTTP 500');
  });

  // Round 3 (SHOULD-FIX 4) — a trigger refused on its configuration reaches the
  // page coded, and the page words it in its language, never in the English sentence.
  it('hands a coded refusal to the page, which words it in the interface language', async () => {
    const english = 'Workflow not launched, no run was created: step « call » runs the sub-workflow « Revue », which is disabled: a human reviews and enables it in Kronn, then launches this one again.';
    const params = { step: 'call', child: 'Revue', child_id: 'wf-child' };
    mockStreamingFetch([sse('error', { error: english, error_code: 'sub_workflow_child_disabled', error_params: params })]);
    const i18n = await import('../i18n');
    await i18n.loadLocale('fr');
    const { workflows } = await import('../api');
    const { configRefusalText } = await import('../agentLaunch');
    const onError = vi.fn();
    await workflows.triggerStream('wf-1', vi.fn(), vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith(english, { code: 'sub_workflow_child_disabled', params });
    const [, refusal] = onError.mock.calls[0] as [string, { code: string; params: Record<string, string> }];
    const shown = configRefusalText((key, ...args) => i18n.t('fr', key, ...args), refusal.code, refusal.params);
    const { default: words } = await import('../i18n/locales/fr');
    expect(shown).toBe(words['refusal.subWorkflowChildDisabled'].replace('{0}', 'call').replace('{1}', 'Revue'));
    expect(shown).not.toContain('Workflow not launched');
  });
});

// ════════════════════════════════════════════════════════════════════════════
// workflows.testStepStream (parseSSEStream based, dry-run)
// ════════════════════════════════════════════════════════════════════════════
describe('workflows.testStepStream', () => {
  it('POSTs to /workflows/test-step and dispatches the dry-run events', async () => {
    mockStreamingFetch([
      sse('step_start', { step_name: 's', step_index: 0, total_steps: 1 }),
      sse('step_progress', { text: 'half' }),
      sse('step_done', { name: 's', status: 'Ok' }),
      sse('run_done', { status: 'Completed' }),
    ]);
    const { workflows } = await import('../api');
    const fetchSpy = globalThis.fetch as unknown as ReturnType<typeof vi.fn>;
    const onStepStart = vi.fn(); const onStepDone = vi.fn(); const onRunDone = vi.fn();
    const onError = vi.fn(); const onProgress = vi.fn();
    await workflows.testStepStream({} as never, onStepStart, onStepDone, onRunDone, onError, undefined, onProgress);
    expect(fetchSpy.mock.calls[0][0]).toMatch(/\/api\/workflows\/test-step$/);
    expect(onStepStart).toHaveBeenCalledWith({ step_name: 's', step_index: 0, total_steps: 1 });
    expect(onProgress).toHaveBeenCalledWith('half');
    expect(onStepDone).toHaveBeenCalledWith({ name: 's', status: 'Ok' });
    expect(onRunDone).toHaveBeenCalledWith({ status: 'Completed' });
  });

  it('surfaces an HTTP error', async () => {
    mockStreamingFetch([], 422);
    const { workflows } = await import('../api');
    const onError = vi.fn();
    await workflows.testStepStream({} as never, vi.fn(), vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith('HTTP 422');
  });
});
