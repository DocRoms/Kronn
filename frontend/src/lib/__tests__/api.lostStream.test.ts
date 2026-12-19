// KT-2386 (round 4) — a lost stream says what happened to what it carried: a run
// Kronn confirmed goes on; a step test, an unconfirmed send or launch does not.
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import en from '../i18n/locales/en';
import es from '../i18n/locales/es';
import fr from '../i18n/locales/fr';
import zh from '../i18n/locales/zh';

const enc = new TextEncoder();
const sse = (event: string, data: unknown) => `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;

/** A body that ends cleanly (EOF) after the given events. */
function eofBody(events: string[]) {
  return new ReadableStream<Uint8Array>({
    start(c) { for (const e of events) c.enqueue(enc.encode(e)); c.close(); },
  });
}
/** A body whose connection is reset after the given events, as Chrome reports it. */
function resetBody(events: string[]) {
  let sent = false;
  return new ReadableStream<Uint8Array>({
    pull(c) {
      if (!sent) { sent = true; for (const e of events) c.enqueue(enc.encode(e)); return; }
      c.error(new TypeError('network error'));
    },
  });
}
function mockFetch(body: ReadableStream<Uint8Array>) {
  vi.stubGlobal('fetch', vi.fn().mockResolvedValue({ ok: true, status: 200, body, headers: { get: () => null } }));
}

async function api() {
  await (await import('../i18n')).loadLocale('fr');
  return import('../api');
}

beforeEach(() => { vi.resetModules(); vi.spyOn(console, 'warn').mockImplementation(() => {}); });
afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

describe('a lost step test', () => {
  it('says the test stopped, never that Kronn goes on (EOF)', async () => {
    mockFetch(eofBody([sse('step_start', { step_name: 's', step_index: 0, total_steps: 1 })]));
    const { workflows } = await api();
    const onError = vi.fn();
    await workflows.testStepStream({} as never, vi.fn(), vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith(fr['stream.stepTestLost']);
  });

  it('says so on a reset too', async () => {
    mockFetch(resetBody([sse('step_start', { step_name: 's', step_index: 0, total_steps: 1 })]));
    const { workflows } = await api();
    const onError = vi.fn();
    await workflows.testStepStream({} as never, vi.fn(), vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith(fr['stream.stepTestLost']);
  });
});

describe('a lost discussion stream', () => {
  const send = async (body: ReadableStream<Uint8Array>) => {
    mockFetch(body);
    const { discussions } = await api();
    const onError = vi.fn();
    const onAccepted = vi.fn();
    await discussions.sendMessageStream('d1', { content: 'x' } as never, vi.fn(), vi.fn(), onError, undefined, undefined, undefined, onAccepted);
    return { onError, onAccepted };
  };

  it('before its receipt, says the message was not sent and stayed in the box (EOF)', async () => {
    const { onError, onAccepted } = await send(eofBody([]));
    expect(onAccepted).not.toHaveBeenCalled();
    expect(onError).toHaveBeenCalledWith(fr['stream.sendLost']);
  });

  it('before its receipt, says the same on a reset', async () => {
    const { onError } = await send(resetBody([]));
    expect(onError).toHaveBeenCalledWith(fr['stream.sendLost']);
  });

  it('after its receipt, says Kronn keeps running the reply (reset)', async () => {
    const { onError, onAccepted } = await send(resetBody([sse('accepted', { message_id: 'm1', sort_order: 1 })]));
    expect(onAccepted).toHaveBeenCalledTimes(1);
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost']);
  });

  it('a revision before its receipt says it did not go through', async () => {
    mockFetch(eofBody([]));
    const { discussions } = await api();
    const onError = vi.fn();
    await discussions.reviseMessageStream('d1', {} as never, vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith(fr['stream.reviseLost']);
  });

  it('a run of the discussion reset mid-stream is worded, never thrown', async () => {
    mockFetch(resetBody([sse('chunk', { text: 'a' })]));
    const { discussions } = await api();
    const onError = vi.fn();
    await expect(discussions.runAgent('d1', vi.fn(), vi.fn(), onError)).resolves.toBeUndefined();
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost']);
  });

  it('a reset after the last event ends it as done', async () => {
    mockFetch(resetBody([sse('chunk', { text: 'a' }), sse('done', {})]));
    const { discussions } = await api();
    const onDone = vi.fn();
    const onError = vi.fn();
    await discussions.runAgent('d1', vi.fn(), onDone, onError);
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();
  });
});

describe('a lost workflow launch', () => {
  const trigger = async (body: ReadableStream<Uint8Array>) => {
    mockFetch(body);
    const { workflows } = await api();
    const onError = vi.fn();
    const onRunDone = vi.fn();
    await workflows.triggerStream('w1', vi.fn(), vi.fn(), onRunDone, onError);
    return { onError, onRunDone };
  };

  it('with its run id, says Kronn keeps running it (reset)', async () => {
    const { onError } = await trigger(resetBody([sse('run_start', { run_id: 'r1' })]));
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost'], undefined, { runId: 'r1' });
  });

  it('with its run id, says the same on an EOF', async () => {
    const { onError, onRunDone } = await trigger(eofBody([sse('run_start', { run_id: 'r1' })]));
    expect(onRunDone).not.toHaveBeenCalled();
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost'], undefined, { runId: 'r1' });
  });

  it('before its run id, says the launch did not go through', async () => {
    const { onError } = await trigger(eofBody([]));
    expect(onError).toHaveBeenCalledWith(fr['stream.launchLost'], undefined, { runId: null });
  });

  it('a server never reached is the same unconfirmed launch', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('Failed to fetch')));
    const { workflows } = await api();
    const onError = vi.fn();
    await workflows.triggerStream('w1', vi.fn(), vi.fn(), vi.fn(), onError);
    expect(onError).toHaveBeenCalledWith(fr['stream.launchLost'], undefined, { runId: null });
  });

  it('a run that ends says nothing more', async () => {
    const { onError, onRunDone } = await trigger(eofBody([sse('run_start', { run_id: 'r1' }), sse('run_done', { status: 'Success' })]));
    expect(onRunDone).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();
  });
});

describe('a lost debate', () => {
  const handlers = () => ({
    onSystem: vi.fn(), onRound: vi.fn(), onAgentStart: vi.fn(),
    onChunk: vi.fn(), onAgentDone: vi.fn(), onDone: vi.fn(), onError: vi.fn(),
  });

  it('ended without its last word says Kronn goes on, never done (EOF)', async () => {
    mockFetch(eofBody([sse('round', { round: 1, total: 2 })]));
    const { discussions } = await api();
    const h = handlers();
    await discussions.orchestrate('d1', {} as never, h);
    expect(h.onDone).not.toHaveBeenCalled();
    expect(h.onError).toHaveBeenCalledWith(fr['stream.debateLost']);
  });

  it('reset mid-stream says the same, never thrown', async () => {
    mockFetch(resetBody([sse('round', { round: 1, total: 2 })]));
    const { discussions } = await api();
    const h = handlers();
    await expect(discussions.orchestrate('d1', {} as never, h)).resolves.toBeUndefined();
    expect(h.onError).toHaveBeenCalledWith(fr['stream.debateLost']);
  });

  it('a server never reached is an error, never thrown', async () => {
    vi.stubGlobal('fetch', vi.fn().mockRejectedValue(new TypeError('Failed to fetch')));
    const { discussions } = await api();
    const h = handlers();
    await expect(discussions.orchestrate('d1', {} as never, h)).resolves.toBeUndefined();
    expect(h.onError).toHaveBeenCalledWith('TypeError: Failed to fetch');
  });

  it('stopped by the server ends as done', async () => {
    mockFetch(eofBody([sse('round', { round: 1, total: 2 }), sse('done', { status: 'stopped' })]));
    const { discussions } = await api();
    const h = handlers();
    await discussions.orchestrate('d1', {} as never, h);
    expect(h.onDone).toHaveBeenCalledTimes(1);
    expect(h.onError).not.toHaveBeenCalled();
  });
});

// Round 5 — every stream reads through one SSE reader: an event whose lines a
// network read cut apart keeps its type, and a data line cut in two is joined.
describe('an event split across network reads', () => {
  const handlers = () => ({
    onSystem: vi.fn(), onRound: vi.fn(), onAgentStart: vi.fn(),
    onChunk: vi.fn(), onAgentDone: vi.fn(), onDone: vi.fn(), onError: vi.fn(),
  });

  it('a run_done whose data comes in the next read ends the run, never as lost', async () => {
    mockFetch(eofBody([sse('run_start', { run_id: 'r1' }), 'event: run_done\n', `data: ${JSON.stringify({ status: 'Success' })}\n\n`]));
    const { workflows } = await api();
    const onError = vi.fn();
    const onRunDone = vi.fn();
    await workflows.triggerStream('w1', vi.fn(), vi.fn(), onRunDone, onError);
    expect(onRunDone).toHaveBeenCalledWith({ status: 'Success' });
    expect(onError).not.toHaveBeenCalled();
  });

  it('a run_start split the same way still gives the run its id', async () => {
    mockFetch(resetBody(['event: run_start\n', `data: ${JSON.stringify({ run_id: 'r1' })}\n\n`]));
    const { workflows } = await api();
    const onError = vi.fn();
    const onRunStart = vi.fn();
    await workflows.triggerStream('w1', vi.fn(), vi.fn(), vi.fn(), onError, undefined, undefined, undefined, onRunStart);
    expect(onRunStart).toHaveBeenCalledWith('r1');
    expect(onError).toHaveBeenCalledWith(fr['stream.runLost'], undefined, { runId: 'r1' });
  });

  it('a data line cut in the middle of its JSON is read whole', async () => {
    mockFetch(eofBody([sse('run_start', { run_id: 'r1' }), 'event: run_done\ndata: {"sta', 'tus":"Success"}\n\n']));
    const { workflows } = await api();
    const onRunDone = vi.fn();
    await workflows.triggerStream('w1', vi.fn(), vi.fn(), onRunDone, vi.fn());
    expect(onRunDone).toHaveBeenCalledWith({ status: 'Success' });
  });

  it('a debate whose done comes in two reads is done, never lost', async () => {
    mockFetch(eofBody([sse('system', { text: 'x' }), 'event: done\n', `data: ${JSON.stringify({ status: 'complete' })}\n\n`]));
    const { discussions } = await api();
    const h = handlers();
    await discussions.orchestrate('d1', {} as never, h);
    expect(h.onDone).toHaveBeenCalledTimes(1);
    expect(h.onError).not.toHaveBeenCalled();
  });

  it('a send whose receipt comes in two reads is accepted', async () => {
    mockFetch(eofBody(['event: accepted\n', `data: ${JSON.stringify({ message_id: 'm1', sort_order: 1 })}\n\n`, sse('done', {})]));
    const { discussions } = await api();
    const onAccepted = vi.fn();
    const onError = vi.fn();
    await discussions.sendMessageStream('d1', { content: 'x' } as never, vi.fn(), vi.fn(), onError, undefined, undefined, undefined, onAccepted);
    expect(onAccepted).toHaveBeenCalledTimes(1);
    expect(onError).not.toHaveBeenCalled();
  });
});

// Round 5 — a run whose runner ended without a last event: the server closes the
// stream with the run's saved state, which the launch reports as such.
describe('a launch the server closes with the run it saved', () => {
  const trigger = async (events: string[]) => {
    mockFetch(eofBody([sse('run_start', { run_id: 'r1' }), ...events]));
    const { workflows } = await api();
    const onError = vi.fn();
    const onRunDone = vi.fn();
    await workflows.triggerStream('w1', vi.fn(), vi.fn(), onRunDone, onError);
    return { onError, onRunDone };
  };

  it('a failure gives its reason, never a lost connection', async () => {
    const { onError, onRunDone } = await trigger([sse('error', { error: 'Workflow run aborted: the pin was refused' })]);
    expect(onError).toHaveBeenCalledWith('Workflow run aborted: the pin was refused', undefined);
    expect(onRunDone).not.toHaveBeenCalled();
  });

  it('a cancellation ends the run as cancelled', async () => {
    const { onError, onRunDone } = await trigger([sse('run_done', { status: 'Cancelled' })]);
    expect(onRunDone).toHaveBeenCalledWith({ status: 'Cancelled' });
    expect(onError).not.toHaveBeenCalled();
  });
});

describe('the lost-stream sentences', () => {
  afterEach(() => { localStorage.removeItem('kronn:ui-locale'); });

  // The pages show them through `userError`: none may read as a stack or a network failure.
  it.each([['en', en], ['es', es], ['zh', zh], ['fr', fr]] as const)('reach the person whole in %s', async (locale, words) => {
    localStorage.setItem('kronn:ui-locale', locale);
    const { userError } = await import('../userError');
    const keys = Object.keys(words).filter(key => key.startsWith('stream.'));
    expect(keys).toEqual(expect.arrayContaining(['stream.runLost', 'stream.sendLost', 'stream.stepTestLost', 'stream.launchLost', 'stream.debateLost', 'stream.reviseLost']));
    for (const key of keys) {
      const sentence = (words as Record<string, string>)[key];
      expect(userError(sentence), `${locale} ${key}`).toBe(sentence);
    }
  });
});
