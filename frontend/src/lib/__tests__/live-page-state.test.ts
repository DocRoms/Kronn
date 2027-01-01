import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { pages } from '../api';
import { ApiRequestError } from '../apiRequestError';
import { servePageState } from '../live-page-state';

vi.mock('../api', () => ({ pages: { state: vi.fn() } }));
const state = vi.mocked(pages.state);
let stop: () => void;

function send(op: string, json?: string, channel = 'doc', source: Window | null = window, if_version?: string) {
  const receive = vi.fn();
  const event = new MessageEvent('message', {
    data: { type: 'kronn:page-state', version: 1, channel_id: channel, op, json, if_version, page_id: 'other', project_id: 'other' },
    source,
  });
  Object.defineProperty(event, 'ports', { value: [{ postMessage: receive, close: vi.fn() }] });
  window.dispatchEvent(event);
  return receive;
}

describe('the shared Artifact save', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    state.mockReset().mockResolvedValue({ json: null, version: 'v', limit: 1_000_000 });
    stop = servePageState(() => window, 'doc', 'page', 'project');
  });
  afterEach(() => {
    stop();
    vi.useRealTimers();
  });

  it('only serves the bound document and uses the host identity', async () => {
    send('save', '1', 'old');
    send('clear', undefined, 'doc', null);
    const answer = send('load');
    await vi.runAllTimersAsync();
    expect(state).toHaveBeenCalledTimes(1);
    expect(state).toHaveBeenCalledWith('page', 'project', { op: 'load' });
    expect(answer).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
  });

  it('acknowledges a burst only after the last value is committed', async () => {
    let finish!: () => void;
    state.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve({ json: null, version: 'v', limit: 1_000_000 }); }));
    const first = send('save', '1');
    const second = send('save', '2');
    expect(state).not.toHaveBeenCalled();
    await vi.runAllTimersAsync();
    expect(state).toHaveBeenCalledExactlyOnceWith('page', 'project', { op: 'save', json: '2' });
    expect(first).not.toHaveBeenCalled();
    expect(second).not.toHaveBeenCalled();
    finish();
    await vi.runAllTimersAsync();
    expect(first).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
    expect(second).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
  });

  it('clear cancels a pending save and is ordered before the next load', async () => {
    const saved = send('save', '42');
    send('clear');
    send('load');
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2].op)).toEqual(['clear', 'load']);
    expect(saved).toHaveBeenCalledWith(expect.objectContaining({ ok: false, code: 'cleared' }));
  });

  it('a new document reads after an earlier save and distinguishes a read failure from empty', async () => {
    state.mockResolvedValueOnce({ json: null, version: 'v', limit: 1_000_000 }).mockRejectedValueOnce(new Error('offline'));
    send('save', '42');
    stop();
    stop = servePageState(() => window, 'new', 'page', 'project');
    const reply = send('load', undefined, 'new');
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2].op)).toEqual(['save', 'load']);
    expect(reply).toHaveBeenCalledWith(expect.objectContaining({ ok: false, code: 'unavailable' }));
  });

  it('leaves the limit to the server and repeats the one it names', async () => {
    state.mockRejectedValueOnce(new ApiRequestError('The save exceeds 1 MB', 'asset_too_large', { error_params: { limit: '1' } }));
    const reply = send('save', JSON.stringify('a'.repeat(1_000_000)));
    await vi.runAllTimersAsync();
    expect(reply).toHaveBeenCalledWith({ ok: false, code: 'too_large', message: 'The save exceeds 1 MB' });
  });

  it('never piles saves up behind a slow disk, and a clear cancels the one that waits', async () => {
    let finish!: () => void;
    state.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve({ json: null, version: 'v', limit: 1_000_000 }); }));
    const replies = [];
    for (let value = 1; value <= 10; value++) {
      replies.push(send('save', String(value)));
      await vi.advanceTimersByTimeAsync(200);
    }
    const cleared = send('clear');
    expect(state).toHaveBeenCalledTimes(1);
    finish();
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2])).toEqual([{ op: 'save', json: '1' }, { op: 'clear' }]);
    expect(replies[0]).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
    for (const reply of replies.slice(1)) expect(reply).toHaveBeenCalledWith(expect.objectContaining({ code: 'cleared' }));
    expect(cleared).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
  });

  it('writes only the last value that waited, and keeps a read behind it', async () => {
    let finish!: () => void;
    state.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve({ json: null, version: 'v', limit: 1_000_000 }); }));
    for (const value of ['1', '2', '3']) {
      send('save', value);
      await vi.advanceTimersByTimeAsync(200);
    }
    send('load');
    finish();
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2])).toEqual([{ op: 'save', json: '1' }, { op: 'save', json: '3' }, { op: 'load' }]);
  });

  it('never tells a value over the limit it was saved with the smaller one that followed', async () => {
    const large = send('save', JSON.stringify('a'.repeat(1_000_000)));
    const small = send('save', '1');
    await vi.runAllTimersAsync();
    expect(large).toHaveBeenCalledWith(expect.objectContaining({ ok: false, code: 'too_large' }));
    expect(small).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
  });

  it('tells every value over the limit, and only those, that they are too large', async () => {
    state.mockRejectedValueOnce(new ApiRequestError('The save exceeds 1 MB', 'asset_too_large', { error_params: { limit: '1' } }));
    const larger = send('save', JSON.stringify('a'.repeat(2_000_000)));
    const small = send('save', '1');
    const large = send('save', JSON.stringify('a'.repeat(1_000_000)));
    await vi.runAllTimersAsync();
    for (const reply of [larger, large]) expect(reply).toHaveBeenCalledWith(expect.objectContaining({ code: 'too_large' }));
    expect(small).toHaveBeenCalledWith(expect.objectContaining({ code: 'unavailable' }));
  });

  it('keeps a save and the read asked after it in order once an earlier burst was sent ahead', async () => {
    send('save', '1');
    send('load');
    await vi.advanceTimersByTimeAsync(100);
    send('save', '2');
    await vi.advanceTimersByTimeAsync(60);
    send('load');
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2])).toEqual([
      { op: 'save', json: '1' }, { op: 'load' }, { op: 'save', json: '2' }, { op: 'load' },
    ]);
  });

  it('a read keeps the value asked before it, and a third value is refused meanwhile', async () => {
    let finish!: () => void;
    state.mockImplementationOnce(() => new Promise(resolve => { finish = () => resolve({ json: null, version: 'v', limit: 1_000_000 }); }));
    send('save', '1');
    await vi.advanceTimersByTimeAsync(200);
    for (const value of ['2', '3']) {
      send('save', value);
      send('load');
    }
    expect(send('save', '4')).toHaveBeenCalledWith(expect.objectContaining({ code: 'unavailable' }));
    finish();
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2].op === 'save' ? call[2].json : call[2].op)).toEqual(['1', '2', 'load', '3', 'load']);
  });

  it('does not copy a large save to every caller', async () => {
    const json = JSON.stringify('a'.repeat(30_000_000));
    state.mockResolvedValue({ json, version: 'v', limit: 32_000_000 });
    send('save', '1');
    const replies = Array.from({ length: 10 }, () => send('load'));
    await vi.runAllTimersAsync();
    expect(replies.filter(reply => reply.mock.calls[0]?.[0].ok)).toHaveLength(2);
    expect(replies[9]).toHaveBeenCalledWith(expect.objectContaining({ code: 'unavailable' }));
  });

  it('bounds the callers that wait', async () => {
    state.mockImplementation(() => new Promise(() => {}));
    stop();
    stop = servePageState(() => window, 'doc', 'busy', 'project');
    send('load');
    for (let call = 0; call < 1000; call++) send('load');
    expect(send('load')).toHaveBeenCalledWith(expect.objectContaining({ code: 'unavailable' }));
  });

  it('repeats the server when it refuses what is not JSON', async () => {
    state.mockRejectedValueOnce(new ApiRequestError('The save must be JSON', 'validation'));
    const reply = send('save', 'NaN');
    await vi.runAllTimersAsync();
    expect(reply).toHaveBeenCalledWith(expect.objectContaining({ ok: false, code: 'invalid_json' }));
  });

  it('counts bytes before queueing', () => {
    expect(send('save', JSON.stringify('é'.repeat(16_000_000)))).toHaveBeenCalledWith(expect.objectContaining({ code: 'too_large' }));
    expect(state).not.toHaveBeenCalled();
  });

  it('sends a write over a named save alone, in its turn, and nothing cancels it', async () => {
    state.mockImplementation(async (_id, _project, action) => {
      if (action.op === 'save' && action.if_version === 'old') throw new ApiRequestError('It changed', 'conflict');
      return { json: null, version: 'v', limit: 1_000_000 };
    });
    const over = (op: string, version: string, json?: string) => send(op, json, 'doc', window, version);
    const first = send('save', '1');
    const second = over('save', 'v1', '2');
    const third = send('save', '3');
    const late = over('clear', 'v2');
    send('clear');
    await vi.runAllTimersAsync();
    expect(state.mock.calls.map(call => call[2])).toEqual([
      { op: 'save', json: '1' }, { op: 'save', json: '2', if_version: 'v1' },
      { op: 'clear', if_version: 'v2' }, { op: 'clear' },
    ]);
    for (const reply of [first, second, late]) expect(reply).toHaveBeenCalledWith({ ok: true, json: null, version: 'v' });
    expect(third).toHaveBeenCalledWith(expect.objectContaining({ code: 'cleared' }));
    const refused = over('save', 'old', '4');
    await vi.runAllTimersAsync();
    expect(refused).toHaveBeenCalledWith({ ok: false, code: 'conflict', message: 'It changed' });
  });
});
