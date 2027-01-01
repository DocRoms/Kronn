import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import ts from 'typescript';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { buildSandboxDocument, createLivePageOpenLinkRelay } from '../live-page-sandbox';

// KT-2523 — one contract, `core.d.ts`; two runtimes: the bridge in Kronn, `core.js` outside.
const runtime = resolve(process.cwd(), '../backend/src/core/page_runtime');
const core = readFileSync(resolve(runtime, 'core.js'), 'utf8');
type Answer = { ok: boolean; value?: unknown; error?: { code: string; message: string }; version?: string };
type Op = (...args: unknown[]) => Promise<Answer>;
type Api = Record<string, Record<string, Op>> & { available: boolean; version: number; on: (name: string, fn: (value: unknown) => void) => () => void };
type PageWindow = { kronn?: Api; KronnData?: unknown };

const OPERATIONS = ['data.get', 'data.refresh', 'runs.list', 'gates.decide', 'prefs.get', 'prefs.set', 'links.open', 'files.get', 'save.get', 'save.set', 'save.clear'];
const shape = (api: Api) => Object.entries(api).flatMap(([name, value]) => value && typeof value === 'object'
  ? Object.keys(value).map(key => `${name}.${key}`) : [name]).sort();
const call = (api: Api, name: string, ...args: unknown[]) => {
  const [group, operation] = name.split('.') as [string, string];
  return api[group]![operation]!(...args);
};

const activation = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
afterEach(() => {
  vi.restoreAllMocks();
  document.body.replaceChildren();
  if (activation) Object.defineProperty(navigator, 'userActivation', activation);
  else Reflect.deleteProperty(navigator, 'userActivation');
});

/** The bridge of a page, linked to a host that keeps what it is sent. */
function inKronn(channelId: string, connect = true) {
  const script = Array.from(buildSandboxDocument('<main></main>', channelId).matchAll(/<script>([\s\S]*?)<\/script>/g))
    .map(match => match[1]).find(text => text?.includes('const channel='));
  const channel = new MessageChannel();
  const domPort = globalThis.MessagePort;
  globalThis.MessagePort = channel.port2.constructor as typeof MessagePort;
  const page: PageWindow = {};
  try { new Function('window', script!)(page); } finally { globalThis.MessagePort = domPort; }
  const received: Record<string, unknown>[] = [];
  channel.port1.onmessage = event => { received.push(event.data); };
  const tell = (data: Record<string, unknown>, ports: MessagePort[] = []) =>
    window.dispatchEvent(new MessageEvent('message', { source: window, data: { version: 1, channel_id: channelId, ...data }, ports }));
  if (connect) tell({ type: 'kronn:page-link-port' }, [channel.port2]);
  return { page, api: page.kronn!, tell, received, of: (type: string) => received.filter(message => message['type'] === type), close: () => channel.port1.close() };
}

function outside(): Api {
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  const page: PageWindow & { kronn?: Api } = {};
  new Function('window', core)(page);
  return page.kronn!;
}

describe('window.kronn', () => {
  it('has the same shape in Kronn and outside', async () => {
    const host = inKronn('shape', false);
    const away = outside();
    expect(shape(away)).toEqual(shape(host.api));
    expect(shape(away)).toEqual(expect.arrayContaining(OPERATIONS));
    expect([host.api.available, away.available, host.api.version, away.version]).toEqual([true, false, 1, 1]);
    host.close();
  });

  it('is what core.d.ts types, for a page that uses all of it', () => {
    const file = '/page.ts';
    const use = `/// <reference path="/core.d.ts" />
      const read = async () => {
        const data = await window.kronn.data.get('score');
        if (data.ok) data.value.points.length; else data.error.code satisfies 'not_found' | 'timeout' | 'kronn_unavailable' | 'failed';
        const run = await window.kronn.data.refresh('score');
        if (!run.ok && run.error.code === 'multiple_producers') return;
        const saved = await window.kronn.save.get();
        if (saved.ok) await window.kronn.save.set({ best: 3 }, { ifVersion: saved.version });
        await window.kronn.gates.decide('run', 'approve');
        window.kronn.on('runs', runs => runs.map(each => each.link))();
        // @ts-expect-error no such decision
        await window.kronn.gates.decide('run', 'merge');
        // @ts-expect-error no such event
        window.kronn.on('other', () => {});
      };
      read();`;
    const texts: Record<string, string> = { [file]: use, '/core.d.ts': readFileSync(resolve(runtime, 'core.d.ts'), 'utf8').replaceAll('export ', '').replace('declare global {\n  interface Window { kronn: Kronn }\n}', 'interface Window { kronn: Kronn }') };
    const options: ts.CompilerOptions = { strict: true, noEmit: true, target: ts.ScriptTarget.ES2022, lib: ['lib.es2022.d.ts', 'lib.dom.d.ts'], types: [] };
    const host = ts.createCompilerHost(options);
    const { getSourceFile, fileExists, readFile } = host;
    host.getSourceFile = (name, target) => name in texts ? ts.createSourceFile(name, texts[name]!, target) : getSourceFile.call(host, name, target);
    host.fileExists = name => name in texts || fileExists.call(host, name);
    host.readFile = name => texts[name] ?? readFile.call(host, name);
    const found = ts.getPreEmitDiagnostics(ts.createProgram([file], options, host));
    expect(found.map(each => ts.flattenDiagnosticMessageText(each.messageText, '\n'))).toEqual([]);
  });

  it('never throws nor rejects, whatever it is given', async () => {
    const host = inKronn('odd', false);
    vi.useFakeTimers();
    try {
      for (const name of OPERATIONS) {
        for (const args of [[], [null], [Symbol('x'), {}], [{ toString() { throw new Error('no'); } }]]) {
          const answer = call(host.api, name, ...args);
          await vi.advanceTimersByTimeAsync(600_001);
          expect(await answer, name).toMatchObject({ ok: false, error: { code: expect.any(String), message: expect.any(String) } });
        }
      }
    } finally { vi.useRealTimers(); host.close(); }
  });

  it('asks the host for fresh data on a gesture, and one gesture asks once', async () => {
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: true } });
    const host = inKronn('fresh');
    expect(await host.api['data']!['refresh']!('score')).toMatchObject({ error: { code: 'needs_click' } });
    // A click a script makes is no gesture.
    document.body.click();
    expect(await host.api['data']!['refresh']!('score')).toMatchObject({ error: { code: 'needs_click' } });
    const click = new MouseEvent('click', { bubbles: true });
    Object.defineProperty(click, 'isTrusted', { value: true });
    document.body.dispatchEvent(click);
    const pending = host.api['data']!['refresh']!('score');
    expect(await host.api['data']!['refresh']!('score')).toMatchObject({ error: { code: 'needs_click' } });
    await vi.waitFor(() => expect(host.of('kronn:page-refresh')).toHaveLength(1));
    const asked = host.of('kronn:page-refresh')[0]!;
    expect(asked['dataset']).toBe('score');
    host.tell({ type: 'kronn:page-refresh-result', request_id: asked['request_id'], ok: false, code: 'no_producer', error: 'None' });
    expect(await pending).toEqual({ ok: false, error: { code: 'no_producer', message: 'None' } });
    host.close();
  });

  it('gives a listener what is known, then each change, until it is stopped', async () => {
    const host = inKronn('listen');
    const heard: unknown[] = [];
    const page = { id: 'p', slug: 's', title: 'T', data_revision: 1 };
    const score = { kind: 'snapshot', current: 1, points: [] };
    const data = (current: number) => host.tell({ type: 'kronn:page-data', data: { version: 1, page, datasets: { score: { ...score, current } } } });
    data(1);
    const stop = host.api.on('data', value => heard.push((value as { datasets: { score: { current: number } } }).datasets.score.current));
    await Promise.resolve();
    data(2);
    stop();
    stop();
    data(3);
    expect(heard).toEqual([1, 2]);
    expect(await host.api['data']!['get']!('score')).toMatchObject({ ok: true, value: { current: 3 } });
    expect(await host.api['data']!['get']!('toString')).toMatchObject({ error: { code: 'not_found' } });
    host.close();
  });
});

// What Codex found in review: each of these left the page waiting, or listening to another frame.
describe('what the page is told when Kronn cannot answer', () => {
  it('refuses at once in a browser that cannot prove a click', async () => {
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: undefined });
    const host = inKronn('no-proof');
    for (const [name, ...args] of [['data.refresh', 'score'], ['gates.decide', 'run', 'approve'], ['links.open', 'https://example.org']] as [string, ...string[]][]) {
      expect(await call(host.api, name, ...args), name).toMatchObject({ error: { code: 'needs_click' } });
    }
    host.close();
  });

  it('listens to the window that holds it, and to no other', async () => {
    const host = inKronn('sender');
    const heard = vi.fn();
    host.api.on('runs', heard);
    const data = { type: 'kronn:page-runs', version: 1, channel_id: 'sender', runs: [] };
    window.dispatchEvent(new MessageEvent('message', { data }));
    await Promise.resolve();
    expect(heard).not.toHaveBeenCalled();
    host.tell(data);
    expect(heard).toHaveBeenCalledWith([]);
    host.close();
  });

  it('asks for a file again after one that never came', async () => {
    const asked = vi.spyOn(window, 'postMessage').mockImplementation(() => {});
    const host = inKronn('files');
    const requests = () => asked.mock.calls.filter(([message]) => (message as { type?: string }).type === 'kronn:page-file-request').length;
    vi.useFakeTimers();
    try {
      for (const tries of [1, 2]) {
        const answer = call(host.api, 'files.get', 'img/a.png');
        await vi.advanceTimersByTimeAsync(300_001);
        expect(await answer).toMatchObject({ error: { code: 'timeout' } });
        expect(requests()).toBe(tries);
      }
    } finally { vi.useRealTimers(); host.close(); }
  });
});

describe('the relay of a refresh', () => {
  it('needs a live click and a name', async () => {
    const postMessage = vi.fn();
    const onRefresh = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onRefresh });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0]![2] as MessagePort[])[0]!;
    const asked = { type: 'kronn:page-refresh', version: 1, channel_id: 'channel-1', request_id: 'r1', dataset: 'score' };
    const click = (isActive: boolean) => Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive } });
    click(false);
    port.postMessage(asked);
    await new Promise(done => setTimeout(done, 20));
    expect(onRefresh).not.toHaveBeenCalled();
    click(true);
    port.postMessage({ ...asked, channel_id: 'other' });
    port.postMessage({ ...asked, dataset: '' });
    port.postMessage({ ...asked, dataset: { name: 'score' } });
    port.postMessage(asked);
    await vi.waitFor(() => expect(onRefresh).toHaveBeenCalled());
    expect(onRefresh.mock.calls).toEqual([[{ requestId: 'r1', dataset: 'score' }]]);
    relay.dispose();
  });
});

describe('core.js, outside Kronn', () => {
  it('refuses every operation with one warning, and reaches nothing', async () => {
    const reach = [vi.spyOn(globalThis, 'fetch'), vi.spyOn(XMLHttpRequest.prototype, 'open'), vi.spyOn(window, 'postMessage')];
    const api = outside();
    for (const name of OPERATIONS) expect(await call(api, name, 'score'), name).toMatchObject({ ok: false, error: { code: 'kronn_unavailable' } });
    expect(console.warn).toHaveBeenCalledTimes(1);
    expect(vi.mocked(console.warn).mock.calls[0]![0]).toContain('https://github.com/DocRoms/Kronn');
    for (const spy of reach) expect(spy).not.toHaveBeenCalled();
    expect(core.replace('https://github.com/DocRoms/Kronn', '')).not.toMatch(/https?:|localhost|127\.0|fetch\(|XMLHttp|WebSocket|EventSource|sendBeacon|import\(/);
    const heard = vi.fn();
    api.on('data', heard)();
    expect(heard).not.toHaveBeenCalled();
  });

  it('keeps going for a page that uses the names of before', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    document.body.innerHTML = '<p id="out"></p>';
    const page = {};
    new Function('window', core)(page);
    await new Function('window', `with(window){return (async()=>{
      const done=await KronnDecideGate('run-1','approve');
      KronnPagePref('notice-dismissed',true);
      document.querySelector('#out').textContent=[done.ok,done.run_id,KronnRuns.length,KronnPageData].join(' ');
    })()}`)(page);
    expect(document.querySelector('#out')).toHaveTextContent('false run-1 0');
  });

  it('shows the buttons of Kronn disabled, those drawn later too', async () => {
    document.body.innerHTML = '<button data-kronn-action="go">Go</button><a data-kronn-action="b" title="Mine" href="#x">B</a><button id="own">Own</button>';
    outside();
    const [go, link] = Array.from(document.querySelectorAll<HTMLButtonElement>('[data-kronn-action]'));
    expect([go!.disabled, go!.title, link!.getAttribute('aria-disabled'), link!.title]).toEqual([true, 'Kronn is needed for this', 'true', 'Mine']);
    expect(document.querySelector<HTMLButtonElement>('#own')!.disabled).toBe(false);
    const later = document.createElement('button');
    later.dataset['kronnAction'] = 'later';
    document.body.append(later);
    await vi.waitFor(() => expect(later.disabled).toBe(true));
  });

  it('leaves the window.kronn of Kronn alone', () => {
    const page: PageWindow = { kronn: { mine: true } as unknown as Api };
    new Function('window', core)(page);
    expect(page.kronn).toEqual({ mine: true });
  });
});
