import { pages } from './api';
import { ApiRequestError } from './apiRequestError';
import { PAGE_STATE_BYTES } from './live-page-state-runtime';

type Result = { ok: true; json: string | null; version: string } | { ok: false; code: string; message: string };
type Reply = (result: Result) => void;
interface Waiting { reply: Reply; bytes: number }
/** `if_version`: written only over that save. It may be refused: nothing joins it, nor is cancelled for it. */
type Action = { op: 'load' } | { op: 'clear'; if_version?: string } | { op: 'save'; json: string; if_version?: string };
type Item = { waiting: Waiting[] } & (Exclude<Action, { op: 'save' }> | (Extract<Action, { op: 'save' }> & { due: boolean; timer?: ReturnType<typeof setTimeout> }));
interface Queue { running: boolean; items: Item[] }

const MAX_WAITING = 1000;
/** A read answers every caller with its own copy: past this many characters, they ask again. */
const READ_BUDGET = 64_000_000;
// By Artifact: a reload can request a read while the previous document's last save is in flight.
const queues = new Map<string, Queue>();
const unavailable: Result = { ok: false, code: 'unavailable', message: 'Could not access the save. Try again.' };
const tooLarge = (message: string): Result => ({ ok: false, code: 'too_large', message });

/** What each waiting caller is told. Only the last value of a burst was sent, so the limit
 * the server applied is held against the size of every one. */
async function send(id: string, project: string | null, item: Item): Promise<(bytes: number) => Result> {
  try {
    const expected = item.op !== 'load' && item.if_version !== undefined ? { if_version: item.if_version } : {};
    const { json, version, limit } = await pages.state(id, project, item.op === 'save'
      ? { op: 'save', json: item.json, ...expected } : { op: item.op, ...expected });
    if (json !== null && typeof json !== 'string') return () => unavailable;
    return bytes => bytes > limit
      ? tooLarge(`The save exceeds ${limit / 1_000_000} MB, the limit set in Settings › System › Disk.`)
      : { ok: true, json, version };
  } catch (cause) {
    if (!(cause instanceof ApiRequestError)) return () => unavailable;
    const { code, message } = cause;
    if (code === 'asset_too_large') {
      const params = (cause.body as { error_params?: { limit?: string } } | undefined)?.error_params;
      return bytes => bytes > Number(params?.limit) * 1_000_000 ? tooLarge(message) : unavailable;
    }
    if (code === 'conflict') return () => ({ ok: false, code, message });
    if (code === 'validation') return () => ({ ok: false, code: 'invalid_json', message });
    return () => code === 'asset_disk_full' ? { ok: false, code: 'unavailable', message } : unavailable;
  }
}

/** One request at a time, and at most two values waiting behind it: a slow disk never piles saves up. */
async function run(key: string, queue: Queue, id: string, project: string | null) {
  if (queue.running) return;
  queue.running = true;
  for (let item = queue.items[0]; item && (item.op !== 'save' || item.due); item = queue.items[0]) {
    queue.items.shift();
    if (item.op === 'save') clearTimeout(item.timer);
    const result = await send(id, project, item);
    let budget = READ_BUDGET;
    for (const { reply, bytes } of item.waiting) {
      const answer = result(bytes);
      const size = answer.ok ? answer.json?.length ?? 0 : 0;
      reply(size > budget ? unavailable : answer);
      budget -= size;
    }
  }
  queue.running = false;
  if (!queue.items.length && queues.get(key) === queue) queues.delete(key);
}

const conditional = (item: Action) => item.op !== 'load' && item.if_version !== undefined;

function enqueue(id: string, project: string | null, action: Action, reply: Reply, bytes = 0) {
  const key = JSON.stringify([id, project]);
  const queue: Queue = queues.get(key) ?? { running: false, items: [] };
  const { items } = queue;
  if (items.reduce((sum, item) => sum + item.waiting.length, 0) >= MAX_WAITING) {
    reply(unavailable);
    return;
  }
  const waiting = { reply, bytes };
  const last = items.at(-1);
  if (action.op === 'save') {
    if (last?.op === 'save' && !conditional(last) && !conditional(action)) {
      last.json = action.json;
      last.waiting.push(waiting);
      return;
    }
    // A read keeps the value asked before it: one more may wait after that read, not a third.
    if (items.filter(item => item.op === 'save').length > 1) {
      reply(unavailable);
      return;
    }
    const item: Item & { op: 'save' } = { ...action, due: false, waiting: [waiting] };
    if (conditional(action)) {
      for (const before of items) if (before.op === 'save') before.due = true;
      item.due = true;
      items.push(item);
      queues.set(key, queue);
      void run(key, queue, id, project);
      return;
    }
    // Combine a burst into one commit. A continuous stream still gets acknowledgements.
    item.timer = setTimeout(() => { item.due = true; void run(key, queue, id, project); }, 150);
    items.push(item);
    queues.set(key, queue);
    return;
  }
  queues.set(key, queue);
  if (action.op === 'load') {
    for (const item of items) if (item.op === 'save') item.due = true;
    if (last?.op === 'load') last.waiting.push(waiting);
    else items.push({ op: 'load', waiting: [waiting] });
  } else if (conditional(action)) {
    for (const item of items) if (item.op === 'save') item.due = true;
    items.push({ ...action, waiting: [waiting] });
  } else {
    const kept: Item[] = [];
    for (const item of items) {
      const before = kept.at(-1);
      if (conditional(item)) {
        kept.push(item);
      } else if (item.op === 'save') {
        clearTimeout(item.timer);
        for (const { reply: answer } of item.waiting) answer({ ok: false, code: 'cleared', message: 'The save was cleared.' });
      } else if (before?.op === item.op && !conditional(before)) {
        before.waiting.push(...item.waiting);
      } else {
        kept.push(item);
      }
    }
    // With no save left since it, a clear that still waits does for this one.
    const clear = kept.slice(kept.map(conditional).lastIndexOf(true) + 1).find(item => item.op === 'clear');
    if (clear) clear.waiting.push(waiting);
    else kept.push({ op: 'clear', waiting: [waiting] });
    queue.items = kept;
  }
  void run(key, queue, id, project);
}

/** Bind to the displayed page. No page or project supplied by a frame is used. */
export function servePageState(
  target: () => Window | null | undefined, channel: string, id: string, project: string | null,
) {
  const receive = (event: MessageEvent) => {
    const data = event.data;
    const frame = target();
    if (!frame || event.source !== frame || data?.type !== 'kronn:page-state'
      || data.version !== 1 || data.channel_id !== channel || event.ports.length !== 1) return;
    const port = event.ports[0];
    if (!port) return;
    const reply: Reply = result => {
      try { port.postMessage(result); } catch { /* The document has gone away. */ }
      finally { port.close(); }
    };
    const { op, json, if_version } = data;
    if (if_version !== undefined && (typeof if_version !== 'string' || if_version.length > 64)) {
      reply({ ok: false, code: 'conflict', message: 'No save has this version.' });
      return;
    }
    const expected = if_version === undefined ? {} : { if_version };
    if (op === 'save') {
      if (typeof json !== 'string') {
        reply({ ok: false, code: 'invalid_json', message: 'Save a JSON value.' });
        return;
      }
      const bytes = json.length > PAGE_STATE_BYTES ? json.length : new TextEncoder().encode(json).length;
      if (bytes > PAGE_STATE_BYTES) {
        reply(tooLarge('The save exceeds the most Kronn can keep (32 MB of UTF-8 JSON).'));
        return;
      }
      enqueue(id, project, { op, json, ...expected }, reply, bytes);
    } else if (op === 'load') {
      enqueue(id, project, { op }, reply);
    } else if (op === 'clear') {
      enqueue(id, project, { op, ...expected }, reply);
    } else {
      reply(unavailable);
    }
  };
  window.addEventListener('message', receive);
  return () => window.removeEventListener('message', receive);
}
