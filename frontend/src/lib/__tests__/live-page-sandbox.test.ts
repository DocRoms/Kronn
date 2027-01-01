import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  buildSandboxDocument,
  createLivePageOpenLinkRelay,
  LIVE_PAGE_CSP,
  LIVE_PAGE_STORAGE_SHIM,
  liveActionBindingKey,
  postLivePageActionStates,
  requestRenderedPageHtml,
  runtimeData,
} from '../live-page-sandbox';
import type { LivePageDetail } from '../../types/generated';

/** What the page's own script sees as the window that holds it. */
const realClick = () => Object.defineProperty(new MouseEvent('click', { bubbles: true, button: 0 }), 'isTrusted', { value: true });
const hostOf = (frame: unknown): never => (frame as { eval: (code: string) => never }).eval('parent');

const detail = {
  id: 'page-1', project_id: null, title: 'Adobe', slug: 'adobe',
  current_revision_id: 'rev-1', data_revision: 4,
  created_at: '2026-08-13T10:00:00Z', updated_at: '2026-08-13T10:00:00Z',
  last_published_at: '2026-08-13T10:00:00Z',
  pinned: false, archived: false, html_size_bytes: 0,
  revision: { id: 'rev-1', page_id: 'page-1', revision: 2, html: '<h1>Adobe</h1>', created_by_agent: null, created_at: '2026-08-13T10:00:00Z' },
  datasets: [{
    id: 'data-1', page_id: 'page-1', name: 'latency', kind: 'time_series',
    current: null, schema: null, max_points: 100, max_age_days: 30,
    data_size_bytes: 9,
    updated_at: '2026-08-13T10:00:00Z',
    points: [{ id: 'pt-1', dataset_id: 'data-1', observed_at: '2026-08-13T10:00:00Z', payload: { ms: 87 }, workflow_run_id: null }],
  }],
  slug_aliases: [],
} satisfies LivePageDetail;

/** The injected bridge, not the storage shim or theme script that precede it. */
const bridgeScript = (doc: string) => Array.from(doc.matchAll(/<script>([\s\S]*?)<\/script>/g))
  .map(match => match[1])
  .find(script => script.includes('const channel='));

const originalUserActivation = Object.getOwnPropertyDescriptor(navigator, 'userActivation');

// Several specs fake the reader's activation and some do not put it back: the
// next one would then read an inactive reader it never set up.
afterEach(() => {
  if (originalUserActivation) Object.defineProperty(navigator, 'userActivation', originalUserActivation);
  else Reflect.deleteProperty(navigator, 'userActivation');
});

describe('Live Page sandbox', () => {
  it('injects a network-denying CSP before authored head content', () => {
    const output = buildSandboxDocument('<html><head><script>window.authored=true</script></head></html>', 'channel-1');
    expect(output.indexOf('Content-Security-Policy')).toBeLessThan(output.indexOf('window.authored'));
    expect(output).toContain("connect-src 'none'");
    expect(output).toContain("object-src 'none'");
    expect(LIVE_PAGE_CSP).not.toContain('same-origin');
  });

  it('shows images only from data: or blob: URIs, never from a remote origin', () => {
    const directives = LIVE_PAGE_CSP.split('; ');
    expect(directives).toContain('img-src data: blob:');
    expect(directives).toContain("default-src 'none'");
    expect(LIVE_PAGE_CSP).not.toMatch(/https?:|\*|'self'/);
    const thumbnail = 'data:image/png;base64,iVBORw0KGgo=';
    const data = runtimeData({
      ...detail,
      datasets: [{ ...detail.datasets[0], name: 'ticket_images', kind: 'snapshot', current: { '10001': thumbnail }, points: [] }],
    });
    expect(data.datasets['ticket_images'].current).toEqual({ '10001': thumbnail });
  });

  it('lets a page play what is in its frame only when asked, and nothing else', () => {
    const [closed, open] = [false, true].map(media => buildSandboxDocument('<p>', 'c', null, null, media)
      .match(/http-equiv="Content-Security-Policy" content="([^"]+)"/)![1]!.split('; '));
    expect(closed).toContain("media-src 'none'");
    expect(open!.filter(directive => !closed!.includes(directive))).toEqual(['media-src data: blob:']);
    expect(open).toHaveLength(closed!.length);
  });

  it('adds view parameters to the runtime data only when the surface has some', () => {
    expect(runtimeData(detail).page).not.toHaveProperty('params');
    const params = { tv: '1' };
    const data = runtimeData(detail, params);
    expect(data.page.params).toEqual({ tv: '1' });
    expect(data.page.params).not.toBe(params);
  });

  it('exposes a rendered-DOM export bridge and rasterizes canvas charts', () => {
    const output = buildSandboxDocument('<main>Report</main>', 'channel-1');
    expect(output).toContain("message.type!=='kronn:page-export-request'");
    expect(output).toContain("type:'kronn:page-export'");
    expect(output).toContain("source.toDataURL('image/png')");
    expect(output).toContain('viewport_width:width');
    expect(output).toContain('content_height:totalHeight');
    expect(output).toContain("root.querySelectorAll('script').forEach(script=>script.remove())");
    expect(output).toContain("type:'kronn:page-open-link'");
    expect(output).toContain("message.type==='kronn:page-link-port'");
    expect(output).toContain('stopImmediate.call(event)');
    expect(output).toContain('portPost.call(linkPort');
    expect(output).toContain("element.closest('a[href]')");
    expect(output).toContain("closest.call(element,'[data-kronn-action]')");
    expect(output).toContain("type:'kronn:page-action'");
    // La card s'ouvre sous la LIGNE : l'ancrage remonte au tr/li du bouton,
    // et se réémet au défilement puisque le host ne défile pas avec la page.
    expect(output).toContain("closest.call(element,'tr,li')");
    expect(output).toContain("type:'kronn:page-action-anchor'");
    expect(output).toContain("addEventListener('scroll',queueAnchor");
    // La card se loge dans une VRAIE ligne du DOM de la page, qui pousse les
    // suivantes — elle ne flotte plus au-dessus.
    expect(output).toContain("kronn:page-action-slot");
    expect(output).toContain("data-kronn-action-slot");
    expect(output).toContain("row.parentNode.insertBefore(slotEl,row.nextSibling)");
    // L'iframe est une origine opaque : elle n'herite pas du theme de l'hote,
    // et `prefers-color-scheme` repond pour l'OS. On le lui dit donc.
    expect(output).toContain("kronn:page-theme");
    expect(output).toContain("document.documentElement.setAttribute('data-theme',t)");
    expect(output).toContain("anchor.target.toLowerCase()!=='_blank'");
    expect(output).toContain('!userActivation||!userActivation.isActive');
    expect(output).toContain("Object.defineProperty(window,'open'");
    const script = bridgeScript(output);
    expect(script).toBeDefined();
    expect(() => new Function(script!)).not.toThrow();
  });

  it('opens only an HTTP(S) link received through the private port', async () => {
    const postMessage = vi.fn();
    const target = { postMessage } as unknown as Window;
    const openExternal = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal });
    relay.connect(target);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    port.postMessage({
      type: 'kronn:page-open-link',
      version: 1,
      channel_id: 'channel-1',
      url: 'https://example.com/report?period=7d',
    });

    await vi.waitFor(() => expect(openExternal).toHaveBeenCalledWith(
      'https://example.com/report?period=7d',
      '_blank',
      'noopener,noreferrer',
    ));
    relay.dispose();
  });

  it('resolves an internal link to its address and navigates there, in the current tab', async () => {
    const postMessage = vi.fn();
    const openExternal = vi.fn();
    const navigateInternal = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal, navigateInternal });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const appUrl = `${window.location.origin}${window.location.pathname}`;

    port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url: `${appUrl}#discussion-disc-42` });
    port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url: `${appUrl}#page/page-7` });
    port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url: `${appUrl}#pages/mosaic?page=a&page=b&layout=auto` });
    port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url: `${window.location.origin}/standalone/pages/page-9` });
    port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url: `${window.location.origin}/workflows?tab=qp#anchor` });

    await vi.waitFor(() => expect(navigateInternal.mock.calls.map(call => call[0])).toEqual([
      '/discussions/disc-42',
      '/standalone/pages/page-7',
      '/standalone/pages/mosaic?page=a&page=b&layout=auto',
      '/standalone/pages/page-9',
      // Any address of the app is in the app: it stays in this tab.
      '/workflows?tab=qp#anchor',
    ]));
    expect(openExternal).not.toHaveBeenCalled();
    relay.dispose();
  });

  it('by default drives the browser history so the router follows', async () => {
    const postMessage = vi.fn();
    const openExternal = vi.fn();
    const popstate = vi.fn();
    window.addEventListener('popstate', popstate);
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    try {
      port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url: `${window.location.origin}/#page/page-7` });

      await vi.waitFor(() => expect(window.location.pathname).toBe('/standalone/pages/page-7'));
      expect(popstate).toHaveBeenCalledOnce();
      expect(openExternal).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener('popstate', popstate);
      window.history.replaceState(null, '', '/');
      relay.dispose();
    }
  });

  it('keeps a stored internal link internal whatever page the reader is on', async () => {
    // A Page keeps the link it was authored with. Its path is where the author
    // stood (the app root before pages had addresses, any page since), which
    // is rarely where the reader opens it.
    window.history.replaceState(null, '', '/pages');
    try {
      const postMessage = vi.fn();
      const openExternal = vi.fn();
      const navigateInternal = vi.fn();
      const relay = createLivePageOpenLinkRelay('channel-1', { openExternal, navigateInternal });
      relay.connect({ postMessage } as unknown as Window);
      const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
      const internal = [
        `${window.location.origin}/#discussion-disc-42`,
        `${window.location.origin}/#page/page-7`,
        `${window.location.origin}/discussions#discussion-disc-42`,
        `${window.location.origin}/workflows/wf-1#page/page-7`,
      ];
      for (const url of internal) {
        port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url });
      }

      await vi.waitFor(() => expect(navigateInternal.mock.calls.map(call => call[0])).toEqual([
        '/discussions/disc-42',
        '/standalone/pages/page-7',
        '/discussions/disc-42',
        '/standalone/pages/page-7',
      ]));
      expect(openExternal).not.toHaveBeenCalled();
      relay.dispose();
    } finally {
      window.history.replaceState(null, '', '/');
    }
  });

  it('opens a same-origin address that is not a page of the app in a new tab', async () => {
    const postMessage = vi.fn();
    const openExternal = vi.fn();
    const navigateInternal = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal, navigateInternal });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const external = [
      `${window.location.origin}/api/health#discussion-disc-42`,
      `${window.location.origin}/projectsfoo#page/page-7`,
      `${window.location.origin}/`,
      `${window.location.origin}/#settings-api-audit`,
      `${window.location.origin}/assets/index-abc.js`,
    ];
    for (const url of external) {
      port.postMessage({ type: 'kronn:page-open-link', version: 1, channel_id: 'channel-1', url });
    }

    await vi.waitFor(() => expect(openExternal).toHaveBeenCalledTimes(external.length));
    expect(navigateInternal).not.toHaveBeenCalled();
    relay.dispose();
  });

  it('rejects forged, active-scheme, credentialed and oversized link requests', async () => {
    const postMessage = vi.fn();
    const target = { postMessage } as unknown as Window;
    const openExternal = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal });
    relay.connect(target);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const valid = {
      type: 'kronn:page-open-link',
      version: 1,
      channel_id: 'channel-1',
      url: 'https://example.com/report',
    };

    window.dispatchEvent(new MessageEvent('message', { source: window, data: valid }));
    port.postMessage({ ...valid, channel_id: 'forged' });
    port.postMessage({ ...valid, type: 'kronn:page-export' });
    port.postMessage({ ...valid, version: 2 });
    port.postMessage({ ...valid, url: 'javascript:alert(1)' });
    port.postMessage({ ...valid, url: 'data:text/html,boom' });
    port.postMessage({ ...valid, url: 'https://user:secret@example.com/' });
    port.postMessage({ ...valid, url: `https://example.com/${'x'.repeat(9 * 1024)}` });
    port.postMessage({ ...valid, url: '/relative' });

    await new Promise(resolve => setTimeout(resolve, 0));
    expect(openExternal).not.toHaveBeenCalled();
    relay.dispose();
    port.postMessage(valid);
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(openExternal).not.toHaveBeenCalled();
  });

  it('forwards a typed action intention through the private port without executing it', async () => {
    // A live gesture is now required positively (KT-1029).
    const activationDescriptor = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: true } });
    const postMessage = vi.fn();
    const onAction = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    port.postMessage({
      type: 'kronn:page-action',
      version: 1,
      channel_id: 'channel-1',
      action_ref: 'frame-ticket',
      bindings: { ticket: 'KT-538', ignored: { forged: true } },
      anchor: { left: 12, top: 40, width: 100, height: 32 },
    });

    await vi.waitFor(() => expect(onAction).toHaveBeenCalledWith({
      actionRef: 'frame-ticket',
      bindings: { ticket: 'KT-538' },
      anchor: { left: 12, top: 40, width: 100, height: 32 },
    }));
    relay.dispose();
    if (activationDescriptor) Object.defineProperty(navigator, 'userActivation', activationDescriptor);
    else Reflect.deleteProperty(navigator, 'userActivation');
  });

  it('forwards the Page\'s labels only for the bindings the click carries', async () => {
    const activationDescriptor = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: true } });
    const postMessage = vi.fn();
    const onAction = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const anchor = { left: 0, top: 0, width: 10, height: 10 };
    port.postMessage({
      type: 'kronn:page-action', version: 1, channel_id: 'channel-1', action_ref: 'todo-move',
      bindings: { column: '__col_in_progress__', task: 't-1' },
      binding_labels: { column: 'En cours', task: '   ', stray: 'Nope', before: 'x'.repeat(201) },
      anchor,
    });
    port.postMessage({
      type: 'kronn:page-action', version: 1, channel_id: 'channel-1', action_ref: 'todo-move',
      bindings: { task: 't-2' }, binding_labels: ['forged'], anchor,
    });
    await vi.waitFor(() => expect(onAction).toHaveBeenCalledTimes(2));
    expect(onAction.mock.calls[0][0]).toEqual({
      actionRef: 'todo-move',
      bindings: { column: '__col_in_progress__', task: 't-1' },
      bindingLabels: { column: 'En cours' },
      anchor,
    });
    expect(onAction.mock.calls[1][0]).not.toHaveProperty('bindingLabels');
    relay.dispose();
    if (activationDescriptor) Object.defineProperty(navigator, 'userActivation', activationDescriptor);
    else Reflect.deleteProperty(navigator, 'userActivation');
  });

  it('sends the clicked element\'s binding labels with its bindings', async () => {
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: true } });
    const script = bridgeScript(buildSandboxDocument('<main></main>', 'chan-labels'));
    const channel = new MessageChannel();
    // The bridge captures `MessagePort.prototype.postMessage` at load: give it
    // the class of the port it will receive, not happy-dom's.
    const domPort = globalThis.MessagePort;
    globalThis.MessagePort = channel.port2.constructor as typeof MessagePort;
    try { new Function('window', script!)({}); } finally { globalThis.MessagePort = domPort; }
    window.dispatchEvent(new MessageEvent('message', { source: window,
      data: { type: 'kronn:page-link-port', version: 1, channel_id: 'chan-labels' },
      ports: [channel.port2],
    }));
    const received: unknown[] = [];
    channel.port1.onmessage = event => { received.push(event.data); };
    document.body.innerHTML = `<button data-kronn-action="todo-move"
      data-kronn-bindings='{"task":"t-1","column":"__col_done__"}'
      data-kronn-binding-labels='{"task":"Ship it","column":"Done","extra":"dropped"}'>go</button>`;
    document.querySelector('button')!.dispatchEvent(realClick());
    await vi.waitFor(() => expect(received.some(message => (message as { type?: string }).type === 'kronn:page-action')).toBe(true));
    const message = received.find(entry => (entry as { type?: string }).type === 'kronn:page-action') as Record<string, unknown>;
    expect(message['bindings']).toEqual({ task: 't-1', column: '__col_done__' });
    expect(message['binding_labels']).toEqual({ task: 'Ship it', column: 'Done' });
    channel.port1.close();
  });

  it('sends a Gate decision through the port and resolves it with the host\'s answer', async () => {
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: true } });
    const script = bridgeScript(buildSandboxDocument('<main></main>', 'chan-gate'));
    const channel = new MessageChannel();
    const domPort = globalThis.MessagePort;
    globalThis.MessagePort = channel.port2.constructor as typeof MessagePort;
    const page: { KronnDecideGate?: (runId: unknown, decision: unknown, comment?: unknown) => Promise<unknown> } = {};
    try { new Function('window', script!)(page); } finally { globalThis.MessagePort = domPort; }
    // No port yet: nothing can leave the frame.
    await expect(page.KronnDecideGate!('run-1', 'approve')).resolves.toMatchObject({ ok: false });
    window.dispatchEvent(new MessageEvent('message', { source: window,
      data: { type: 'kronn:page-link-port', version: 1, channel_id: 'chan-gate' },
      ports: [channel.port2],
    }));
    const received: Array<Record<string, unknown>> = [];
    channel.port1.onmessage = event => { received.push(event.data); };
    await expect(page.KronnDecideGate!('run-1', 'merge')).resolves.toMatchObject({ ok: false });
    document.body.dispatchEvent(realClick());
    const pending = page.KronnDecideGate!('run-1', 'request_changes', 'Fix the title');
    await vi.waitFor(() => expect(received.some(message => message['type'] === 'kronn:page-gate')).toBe(true));
    const request = received.find(message => message['type'] === 'kronn:page-gate')!;
    expect(request).toMatchObject({ run_id: 'run-1', decision: 'request_changes', comment: 'Fix the title' });
    window.dispatchEvent(new MessageEvent('message', { source: window, data: {
      type: 'kronn:page-gate-result', version: 1, channel_id: 'chan-gate',
      request_id: request['request_id'], run_id: 'run-1', ok: true, status: 'Running',
    } }));
    await expect(pending).resolves.toEqual({ ok: true, run_id: 'run-1', status: 'Running', error: null });
    channel.port1.close();
  });

  it('forwards a Gate decision only after a live click, and only a known decision', async () => {
    const activationDescriptor = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    const postMessage = vi.fn();
    const onGate = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onGate });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const base = { type: 'kronn:page-gate', version: 1, channel_id: 'channel-1', request_id: 'gate-1', run_id: 'run-1' };
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: false } });
    port.postMessage({ ...base, decision: 'approve' });
    await new Promise(resolve => setTimeout(resolve, 20));
    expect(onGate).not.toHaveBeenCalled();
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: true } });
    port.postMessage({ ...base, decision: 'merge' });
    port.postMessage({ ...base, decision: 'approve', comment: 42 });
    await vi.waitFor(() => expect(onGate).toHaveBeenCalledTimes(1));
    expect(onGate).toHaveBeenCalledWith({ requestId: 'gate-1', runId: 'run-1', decision: 'approve', comment: null });
    relay.dispose();
    if (activationDescriptor) Object.defineProperty(navigator, 'userActivation', activationDescriptor);
    else Reflect.deleteProperty(navigator, 'userActivation');
  });

  it('carries the host theme into the document before the Page paints', () => {
    const out = buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1', 'light');
    // Avant le markup de la Page : sinon elle peint une frame dans le mauvais theme.
    expect(out.indexOf("setAttribute('data-theme',\"light\")")).toBeLessThan(out.indexOf('<body'));
    expect(out).toContain("kronn:page-theme");
  });

  it('refuses a theme value that is not a plain identifier', () => {
    const out = buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1',
      '"></script><script>alert(1)</script>');
    expect(out).not.toContain('alert(1)');
    expect(out).not.toContain(`setAttribute('data-theme',"`);
  });

  it('omits the theme entirely when the host has none yet', () => {
    const out = buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1', null);
    expect(out).not.toContain(`setAttribute('data-theme',"`);
  });

  it('moves an open card without user activation, and cannot launch anything', async () => {
    const postMessage = vi.fn();
    const onAction = vi.fn();
    const onAnchor = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction, onAnchor });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    // A scroll carries no activation. The card must still follow its row.
    Object.defineProperty(navigator, 'userActivation', {
      configurable: true,
      value: { isActive: false, hasBeenActive: true },
    });
    port.postMessage({
      type: 'kronn:page-action-anchor',
      version: 1,
      channel_id: 'channel-1',
      anchor: { left: 12, top: 400, width: 880, height: 28 },
      action_ref: 'frame-ticket',
    });

    await vi.waitFor(() => expect(onAnchor).toHaveBeenCalledWith({
      left: 12, top: 400, width: 880, height: 28, slot: false,
    }));
    expect(onAction).not.toHaveBeenCalled();
    relay.dispose();
  });

  it('paints the Page in the host palette before its own markup parses', () => {
    const out = buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1', 'dark',
      { 'bg-surface': '#1f1140', 'border-medium': 'rgba(255, 255, 255, 0.1)' });
    expect(out.indexOf('--kr-bg-surface:#1f1140')).toBeGreaterThan(-1);
    expect(out.indexOf('--kr-bg-surface:#1f1140')).toBeLessThan(out.indexOf('<body'));
    expect(out).toContain('--kr-border-medium:rgba(255, 255, 255, 0.1)');
  });

  it('drops anything that is not a plain colour value, and any unknown token', () => {
    const out = buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1', 'dark', {
      'bg-surface': 'red;}</style><script>alert(1)</script>',
      'bg-base': 'url(https://evil.example/x.png)',
      'text-primary': '#e8eaed',
      'not-a-token': '#000',
    });
    expect(out).not.toContain('alert(1)');
    expect(out).not.toContain('evil.example');
    expect(out).not.toContain('--kr-not-a-token');
    expect(out).toContain('--kr-text-primary:#e8eaed');
  });

  it('applies the palette the host sends with a theme change, and only safe values', async () => {
    const { Window } = await import('happy-dom');
    const frame = new Window();
    frame.document.write(buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1'));
    for (const script of Array.from(frame.document.querySelectorAll('script:not([type])'))) {
      (frame as unknown as { eval: (code: string) => void }).eval(script.textContent ?? '');
    }
    frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame), data: {
      type: 'kronn:page-theme', version: 1, channel_id: 'channel-1', theme: 'dark',
      tokens: { 'bg-surface': '#1f1140', 'bg-base': 'url(x)', 'not-a-token': '#000' },
    } }));
    const root = frame.document.documentElement;
    expect(root.getAttribute('data-theme')).toBe('dark');
    expect(root.style.getPropertyValue('--kr-bg-surface')).toBe('#1f1140');
    expect(root.style.getPropertyValue('--kr-bg-base')).toBe('');
    expect(root.style.getPropertyValue('--kr-not-a-token')).toBe('');
    await frame.happyDOM.close();
  });

  it('hands the Page the runs the host posts, through KronnRuns and an event', async () => {
    const { Window } = await import('happy-dom');
    const frame = new Window();
    frame.document.write(buildSandboxDocument('<html><head></head><body>x</body></html>', 'channel-1'));
    for (const script of Array.from(frame.document.querySelectorAll('script:not([type])'))) {
      (frame as unknown as { eval: (code: string) => void }).eval(script.textContent ?? '');
    }
    const seen: unknown[] = [];
    frame.addEventListener('kronn:page-runs', event => seen.push((event as unknown as CustomEvent).detail));
    const run = { run_id: 'r1', status: 'WaitingApproval', awaits_decision: true };
    const post = (data: unknown) => frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame), data }));
    post({ type: 'kronn:page-runs', version: 1, channel_id: 'other', runs: [run], changed: null });
    post({ type: 'kronn:page-runs', version: 1, channel_id: 'channel-1', runs: 'nope' });
    post({ type: 'kronn:page-runs', version: 1, channel_id: 'channel-1', runs: [run], changed: run });
    expect(seen).toEqual([{ runs: [run], changed: run }]);
    const exposed = (frame as unknown as { KronnRuns: unknown[] }).KronnRuns;
    expect(exposed).toEqual([run]);
    exposed.length = 0;
    expect((frame as unknown as { KronnRuns: unknown[] }).KronnRuns).toEqual([run]);
    await frame.happyDOM.close();
  });

  it('opens the collapse over exactly the row\'s columns', async () => {
    // A colspan larger than the row adds phantom columns: a table-layout:fixed table then
    // shares its free width with them and its auto column collapses to a few pixels.
    const { Window } = await import('happy-dom');
    const frame = new Window();
    const page = '<html><head></head><body><table style="table-layout:fixed"><tbody>'
      + '<tr><td>a</td><td>b</td><td colspan="2">c</td><td>d</td><td>e</td>'
      + '<td><button data-kronn-action="autocode-ticket" data-kronn-bindings=\'{"ticketKey":"EW-1"}\'>x</button></td></tr>'
      + '<tr><td colspan="7">next</td></tr></tbody></table></body></html>';
    frame.document.write(buildSandboxDocument(page, 'channel-1'));
    // `document.write` builds the DOM without running it; run the injected scripts ourselves.
    for (const script of Array.from(frame.document.querySelectorAll('script:not([type])'))) {
      (frame as unknown as { eval: (code: string) => void }).eval(script.textContent ?? '');
    }
    frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame), data: {
      type: 'kronn:page-action-slot', version: 1, channel_id: 'channel-1',
      slot: { action_ref: 'autocode-ticket', binding_key: liveActionBindingKey({ ticketKey: 'EW-1' }), height: 120 },
    } }));
    const cell = frame.document.querySelector('[data-kronn-action-slot] > td') as unknown as HTMLTableCellElement | null;
    expect(cell).not.toBeNull();
    expect(cell!.colSpan).toBe(7);
    expect(cell!.style.height).toBe('120px');
    await frame.happyDOM.close();
  });

  it('reopens the collapse under the new row when the Page redraws its rows', async () => {
    const { Window } = await import('happy-dom');
    const frame = new Window();
    const rows = (ticket: string) => `<tr><td>${ticket}</td><td><button data-kronn-action="frame" `
      + `data-kronn-bindings='{"ticketKey":"${ticket}"}'>go</button></td></tr>`;
    const page = `<html><head></head><body><table><tbody id="rows">${rows('EW-1')}${rows('EW-2')}</tbody></table></body></html>`;
    frame.document.write(buildSandboxDocument(page, 'channel-1'));
    for (const script of Array.from(frame.document.querySelectorAll('script:not([type])'))) {
      (frame as unknown as { eval: (code: string) => void }).eval(script.textContent ?? '');
    }
    frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame), data: {
      type: 'kronn:page-action-slot', version: 1, channel_id: 'channel-1',
      slot: { action_ref: 'frame', binding_key: liveActionBindingKey({ ticketKey: 'EW-2' }), height: 80 },
    } }));
    // New data: the Page rebuilds its rows, and the slot went with the old ones.
    frame.document.querySelector('#rows')!.innerHTML = rows('EW-0') + rows('EW-1') + rows('EW-2');
    await new Promise(resolve => frame.setTimeout(resolve, 0));
    const slots = frame.document.querySelectorAll('[data-kronn-action-slot]');
    expect(slots.length).toBe(1);
    expect(slots[0].previousElementSibling?.textContent).toContain('EW-2');
    expect((slots[0].firstElementChild as unknown as HTMLElement).style.height).toBe('80px');

    // Once the host closes the card, a redraw no longer brings it back.
    frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame), data: {
      type: 'kronn:page-action-slot', version: 1, channel_id: 'channel-1', slot: null,
    } }));
    frame.document.querySelector('#rows')!.innerHTML = rows('EW-2');
    await new Promise(resolve => frame.setTimeout(resolve, 0));
    expect(frame.document.querySelectorAll('[data-kronn-action-slot]').length).toBe(0);
    await frame.happyDOM.close();
  });

  it('opens the collapse inside the block the Page names, right under its CTA', async () => {
    const { Window } = await import('happy-dom');
    const frame = new Window();
    const page = '<html><head></head><body><table><tbody><tr><td>'
      + '<div class="step" data-kronn-action-slot-host><p>x</p>'
      + '<button data-kronn-action="autocode-implem" data-kronn-bindings=\'{"ticketKey":"EW-1"}\'>go</button></div>'
      + '<p class="after">description</p></td></tr></tbody></table></body></html>';
    frame.document.write(buildSandboxDocument(page, 'channel-1'));
    for (const script of Array.from(frame.document.querySelectorAll('script:not([type])'))) {
      (frame as unknown as { eval: (code: string) => void }).eval(script.textContent ?? '');
    }
    frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame), data: {
      type: 'kronn:page-action-slot', version: 1, channel_id: 'channel-1',
      slot: { action_ref: 'autocode-implem', binding_key: liveActionBindingKey({ ticketKey: 'EW-1' }), height: 90 },
    } }));
    const slot = frame.document.querySelector('[data-kronn-action-slot]') as unknown as HTMLElement | null;
    expect(slot?.tagName).toBe('DIV');
    expect(slot?.parentElement?.classList.contains('step')).toBe(true);
    expect(slot?.style.height).toBe('90px');
    // Not after the table row: the description stays below the card.
    expect(frame.document.querySelectorAll('tr').length).toBe(1);
    await frame.happyDOM.close();
  });

  async function framePosting(page: string, height: number) {
    const { Window } = await import('happy-dom');
    const frame = new Window();
    frame.document.write(buildSandboxDocument(page, 'channel-1'));
    // The bridge captures the native at start: patch before running it.
    const received: unknown[] = [];
    const natives = frame as unknown as {
      Element: { prototype: { getBoundingClientRect: () => unknown } };
      MessagePort: { prototype: { postMessage: (m: unknown) => void; start: () => void } };
    };
    natives.Element.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, width: 800, height, right: 800, bottom: height });
    natives.MessagePort.prototype.postMessage = (m: unknown) => { received.push(m); };
    natives.MessagePort.prototype.start = () => {};
    for (const script of Array.from(frame.document.querySelectorAll('script:not([type])'))) {
      (frame as unknown as { eval: (code: string) => void }).eval(script.textContent ?? '');
    }
    frame.dispatchEvent(new frame.MessageEvent('message', { source: hostOf(frame),
      data: { type: 'kronn:page-link-port', version: 1, channel_id: 'channel-1' },
      ports: [{} as never],
    }));
    await new Promise(resolve => setTimeout(resolve, 60));
    await frame.happyDOM.close();
    return received.filter(m => (m as { type?: string }).type === 'kronn:page-height');
  }

  it('reports its content height when the Page opts in', async () => {
    const posted = await framePosting(
      '<html><head><meta name="kronn-page-height" content="auto"></head><body>x</body></html>', 2480.4);
    expect(posted).toEqual([{ type: 'kronn:page-height', version: 1, channel_id: 'channel-1', height: 2481 }]);
  });

  it('never reports a height for a Page that did not opt in', async () => {
    expect(await framePosting('<html><head></head><body>x</body></html>', 2480)).toEqual([]);
  });

  it('relays a valid Page height without user activation, and drops the rest', async () => {
    const postMessage = vi.fn();
    const onHeight = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction: vi.fn(), onAnchor: vi.fn(), onHeight });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: { isActive: false, hasBeenActive: true } });
    for (const height of [Number.NaN, -1, 0, 300_000, '900']) {
      port.postMessage({ type: 'kronn:page-height', version: 1, channel_id: 'channel-1', height });
    }
    port.postMessage({ type: 'kronn:page-height', version: 1, channel_id: 'other', height: 700 });
    port.postMessage({ type: 'kronn:page-height', version: 1, channel_id: 'channel-1', height: 1234.2 });
    await vi.waitFor(() => expect(onHeight).toHaveBeenCalledWith(1235));
    expect(onHeight).toHaveBeenCalledTimes(1);
    relay.dispose();
  });

  it('reports an anchor that is the collapse the Page opened, not its row', async () => {
    const postMessage = vi.fn();
    const onAnchor = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction: vi.fn(), onAnchor });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    port.postMessage({
      type: 'kronn:page-action-anchor',
      version: 1,
      channel_id: 'channel-1',
      anchor: { left: 12, top: 400, width: 880, height: 186, slot: true },
    });
    await vi.waitFor(() => expect(onAnchor).toHaveBeenCalledWith({
      left: 12, top: 400, width: 880, height: 186, slot: true,
    }));
    relay.dispose();
  });

  it('ignores an anchor whose rectangle is not finite', async () => {
    const postMessage = vi.fn();
    const onAnchor = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction: vi.fn(), onAnchor });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    port.postMessage({
      type: 'kronn:page-action-anchor',
      version: 1,
      channel_id: 'channel-1',
      anchor: { left: 12, top: Number.NaN, width: 880, height: 28 },
    });
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(onAnchor).not.toHaveBeenCalled();
    relay.dispose();
  });

  it('rejects action references that cannot form a stable URL-safe server id', async () => {
    const postMessage = vi.fn();
    const onAction = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction });
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const request = {
      type: 'kronn:page-action',
      version: 1,
      channel_id: 'channel-1',
      bindings: {},
      anchor: { left: 12, top: 40, width: 100, height: 32 },
    };
    port.postMessage({ ...request, action_ref: '../route' });
    port.postMessage({ ...request, action_ref: 'contains space' });
    port.postMessage({ ...request, action_ref: 'x'.repeat(257) });

    await new Promise(resolve => setTimeout(resolve, 0));
    expect(onAction).not.toHaveBeenCalled();
    relay.dispose();
  });

  it('rejects a valid private-port request without active user activation', async () => {
    const activationDescriptor = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    Object.defineProperty(navigator, 'userActivation', {
      configurable: true,
      value: { isActive: false },
    });
    const postMessage = vi.fn();
    const openExternal = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal });
    try {
      relay.connect({ postMessage } as unknown as Window);
      const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
      port.postMessage({
        type: 'kronn:page-open-link',
        version: 1,
        channel_id: 'channel-1',
        url: 'https://example.com/background',
      });

      await new Promise(resolve => setTimeout(resolve, 0));
      expect(openExternal).not.toHaveBeenCalled();
    } finally {
      relay.dispose();
      if (activationDescriptor) {
        Object.defineProperty(navigator, 'userActivation', activationDescriptor);
      } else {
        Reflect.deleteProperty(navigator, 'userActivation');
      }
    }
  });

  // KT-1029: a trusted action launches from this intent, so the host gate is the gesture.
  it('relays a page action only under a live user activation', async () => {
    const activationDescriptor = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
    const activation = { isActive: false };
    Object.defineProperty(navigator, 'userActivation', { configurable: true, value: activation });
    const postMessage = vi.fn();
    const onAction = vi.fn();
    const relay = createLivePageOpenLinkRelay('channel-1', { openExternal: vi.fn(), onAction });
    try {
      relay.connect({ postMessage } as unknown as Window);
      const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
      const request = {
        type: 'kronn:page-action', version: 1, channel_id: 'channel-1', action_ref: 'todo-move',
        bindings: { ticket: 'T-1' }, anchor: { left: 0, top: 0, width: 10, height: 10 },
      };
      port.postMessage(request);
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(onAction).not.toHaveBeenCalled();
      activation.isActive = true;
      port.postMessage(request);
      await vi.waitFor(() => expect(onAction).toHaveBeenCalledOnce());
    } finally {
      relay.dispose();
      if (activationDescriptor) Object.defineProperty(navigator, 'userActivation', activationDescriptor);
      else Reflect.deleteProperty(navigator, 'userActivation');
    }
  });

  it('accepts only the matching rendered document from the opaque frame', async () => {
    const frame = document.createElement('iframe');
    document.body.append(frame);
    // happy-dom 21 no longer loads iframe pages: the frame's window is a stand-in
    // with the one method the relay calls.
    const target = { postMessage: (_message: unknown, _origin: string) => undefined } as unknown as Window;
    Object.defineProperty(frame, 'contentWindow', { configurable: true, value: target });
    const postMessage = vi.spyOn(target, 'postMessage').mockImplementation(() => undefined);

    const capture = vi.fn().mockResolvedValue(['data:image/png;base64,cGFnZQ==']);
    const result = requestRenderedPageHtml(frame, 'channel-1', 500, capture);
    const request = postMessage.mock.calls[0][0] as Record<string, unknown>;
    window.dispatchEvent(new MessageEvent('message', {
      source: target,
      data: { ...request, type: 'kronn:page-export', channel_id: 'forged', html: '<p>wrong</p>' },
    }));
    window.dispatchEvent(new MessageEvent('message', {
      source: target,
      data: {
        ...request,
        type: 'kronn:page-export',
        html: '<html><body><p>Rendered 1240</p></body></html>',
        viewport_width: 1000,
        content_height: 760,
      },
    }));

    await expect(result).resolves.toEqual({
      html: '<html><body><p>Rendered 1240</p></body></html>',
      pageImages: ['data:image/png;base64,cGFnZQ=='], missing: [],
    });
    expect(capture).toHaveBeenCalledWith(
      '<html><body><p>Rendered 1240</p></body></html>',
      1000,
      760,
    );
    frame.remove();
  });

  it('spells a row exactly as the backend stores a launch binding', () => {
    // Sorted `name=selector` pairs joined by U+001F, whatever the key order.
    expect(liveActionBindingKey({ b: '2', a: '1' })).toBe(['a=1', 'b=2'].join(String.fromCharCode(0x1f)));
    expect(liveActionBindingKey({})).toBe('');
  });

  it('marks each button with its own row state, including rows rendered later', async () => {
    // Runs the real bridge against this document. It pins `KronnPageData` and
    // `window.open` for good, as it must in a Page; `window` is its only use of
    // that name, so a throwaway one keeps the pins off the test environment.
    const script = bridgeScript(buildSandboxDocument('<main></main>', 'chan-states'));
    new Function('window', script!)({});
    document.body.innerHTML = `
      <button data-kronn-action="frame" data-kronn-bindings='{"ticket":"EW-1"}'>EW-1</button>
      <button data-kronn-action="frame" data-kronn-bindings='{"ticket":"EW-2"}'>EW-2</button>
      <button data-kronn-action="frame" data-kronn-bindings='{"ticket":"EW-3"}'>EW-3</button>`;
    const post = (channel: string, states: unknown[]) => window.dispatchEvent(new MessageEvent('message', { source: window,
      data: { type: 'kronn:page-action-states', version: 1, channel_id: channel, states },
    }));
    const button = (ticket: string) => document.querySelector(`[data-kronn-bindings*="${ticket}"]`)!;

    post('chan-states', [
      { action_ref: 'frame', binding_key: 'ticket=EW-1', state: 'running' },
      { action_ref: 'frame', binding_key: 'ticket=EW-2', state: 'succeeded' },
    ]);
    expect(button('EW-1').getAttribute('data-kronn-action-state')).toBe('running');
    expect(button('EW-1').getAttribute('aria-busy')).toBe('true');
    expect(button('EW-2').getAttribute('data-kronn-action-state')).toBe('succeeded');
    expect(button('EW-2').hasAttribute('aria-busy')).toBe(false);
    expect(button('EW-3').hasAttribute('data-kronn-action-state')).toBe(false);

    // Pages draw their rows from data, often after the states arrived: a row
    // that appears later is marked without any new message.
    post('chan-states', [{ action_ref: 'frame', binding_key: 'ticket=EW-9', state: 'failed' }]);
    expect(button('EW-1').hasAttribute('data-kronn-action-state')).toBe(false);
    document.body.insertAdjacentHTML('beforeend',
      `<button data-kronn-action="frame" data-kronn-bindings='{"ticket":"EW-9"}'>EW-9</button>`);
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(button('EW-9').getAttribute('data-kronn-action-state')).toBe('failed');

    // Another channel cannot mark this Page's buttons.
    post('someone-else', [{ action_ref: 'frame', binding_key: 'ticket=EW-3', state: 'succeeded' }]);
    expect(button('EW-3').hasAttribute('data-kronn-action-state')).toBe(false);

    // Two attempts of one row that both succeeded are still told apart.
    post('chan-states', [{ action_ref: 'frame', binding_key: 'ticket=EW-9', state: 'succeeded', launch_id: 'try-1' }]);
    expect(button('EW-9').getAttribute('data-kronn-action-launch')).toBe('try-1');
    post('chan-states', [{ action_ref: 'frame', binding_key: 'ticket=EW-9', state: 'succeeded', launch_id: 'try-2' }]);
    expect(button('EW-9').getAttribute('data-kronn-action-launch')).toBe('try-2');
    post('chan-states', []);
    expect(button('EW-9').hasAttribute('data-kronn-action-launch')).toBe(false);
  });

  it('posts the launch states the iframe expects', () => {
    const target = { postMessage: vi.fn() } as unknown as Window;
    postLivePageActionStates(target, 'chan-1', [
      { id: 'launch-1', action_ref: 'frame', binding_key: 'ticket=EW-1', state: 'running' },
      { id: 'launch-2', action_ref: 'refresh', binding_key: null, state: 'succeeded' },
    ]);
    expect(target.postMessage).toHaveBeenCalledWith({
      type: 'kronn:page-action-states', version: 1, channel_id: 'chan-1',
      states: [
        { action_ref: 'frame', binding_key: 'ticket=EW-1', state: 'running', launch_id: 'launch-1' },
        { action_ref: 'refresh', binding_key: '', state: 'succeeded', launch_id: 'launch-2' },
      ],
    }, '*');
  });

  it('exposes time-series points without JSON stringification', () => {
    const data = runtimeData(detail);
    expect(data.datasets['latency'].points[0].value).toEqual({ ms: 87 });
    expect(data.page.data_revision).toBe(4);
  });
});

// Codex r1 P2-c: absence of the activation API cannot establish a gesture.
it('does not relay an action when user activation cannot be checked', async () => {
  const descriptor = Object.getOwnPropertyDescriptor(navigator, 'userActivation');
  Object.defineProperty(navigator, 'userActivation', { configurable: true, value: undefined });
  const postMessage = vi.fn();
  const onAction = vi.fn();
  const onAnchor = vi.fn();
  const relay = createLivePageOpenLinkRelay('review-channel', { openExternal: vi.fn(), onAction, onAnchor });
  try {
    relay.connect({ postMessage } as unknown as Window);
    const port = (postMessage.mock.calls[0][2] as MessagePort[])[0];
    const anchor = { left: 0, top: 0, width: 10, height: 10 };
    port.postMessage({ type: 'kronn:page-action', version: 1, channel_id: 'review-channel', action_ref: 'todo-move', bindings: {}, anchor });
    // FIFO sentinel: anchor messages are allowed before the activation gate.
    port.postMessage({ type: 'kronn:page-action-anchor', version: 1, channel_id: 'review-channel', anchor });
    await vi.waitFor(() => expect(onAnchor).toHaveBeenCalledOnce());
    expect(onAction).not.toHaveBeenCalled();
  } finally {
    relay.dispose();
    if (descriptor) Object.defineProperty(navigator, 'userActivation', descriptor);
    else Reflect.deleteProperty(navigator, 'userActivation');
  }
});

// KT-2198 — the frame is an opaque origin: the browser throws on its storage.
describe('Live Page storage in the sandbox', () => {
  // A vm context (happy-dom's `Window.eval`) swallows a throwing global getter,
  // so the documents run against a window object read through `with`, which
  // throws from the getter as a browser does.
  type PageWindow = Record<string, unknown>;

  /** A window whose storage the browser refuses, as in an `allow-scripts` frame without `allow-same-origin`. */
  function refusingWindow(document: Document): PageWindow {
    const win: PageWindow = { document };
    for (const name of ['localStorage', 'sessionStorage', 'indexedDB']) {
      Object.defineProperty(win, name, {
        configurable: true,
        enumerable: true,
        get() { throw new DOMException('The document is sandboxed and lacks the allow-same-origin flag.', 'SecurityError'); },
      });
    }
    return win;
  }

  /** Builds the document and runs its inline scripts in order, as the browser does while parsing. */
  async function load(page: string, makeWindow: (document: Document) => PageWindow = refusingWindow) {
    const { Window } = await import('happy-dom');
    const frame = new Window();
    frame.document.write(buildSandboxDocument(page, 'channel-1'));
    const document = frame.document as unknown as Document;
    const win = makeWindow(document);
    const run = (code: string) => new Function('window', `with(window){return eval(${JSON.stringify(code)})}`)(win);
    for (const script of Array.from(document.querySelectorAll('script:not([type])'))) run(script.textContent ?? '');
    return { win, run, document, close: () => frame.happyDOM.close() };
  }

  it('keeps the sandbox policy exactly as it was', () => {
    expect(LIVE_PAGE_CSP).toBe("default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; "
      + "connect-src 'none'; font-src data:; media-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'");
  });

  it('installs the shim after the policy and before the Page\'s first script', () => {
    const output = buildSandboxDocument('<html><head><script>window.authored=true</script></head></html>', 'channel-1');
    const shim = output.indexOf(LIVE_PAGE_STORAGE_SHIM);
    expect(shim).toBeGreaterThan(output.indexOf('Content-Security-Policy'));
    expect(shim).toBeLessThan(output.indexOf('window.authored'));
    expect(LIVE_PAGE_STORAGE_SHIM).not.toMatch(/postMessage|indexedDB/);
  });

  it('gives a Page working in-memory storage when the browser refuses its own', async () => {
    const page = await load('<html><head></head><body></body></html>');
    for (const name of ['localStorage', 'sessionStorage'] as const) {
      const storage = page.run(name) as Storage;
      expect(storage.length).toBe(0);
      storage.setItem('best', 3 as unknown as string);
      storage.setItem(7 as unknown as string, 'x');
      expect(storage.getItem('best')).toBe('3');
      expect(storage.getItem('7')).toBe('x');
      expect(storage.getItem('missing')).toBeNull();
      expect(storage.length).toBe(2);
      expect(storage.key(0)).toBe('best');
      expect(storage.key(5)).toBeNull();
      expect(String(storage)).toBe('[object Storage]');
      // Named access reads and writes the same items, as on a real Storage.
      (storage as unknown as Record<string, unknown>)['level'] = 4;
      expect(storage.getItem('level')).toBe('4');
      expect(Object.keys(storage)).toEqual(['best', '7', 'level']);
      expect(JSON.stringify(storage)).toBe('{"best":"3","7":"x","level":"4"}');
      storage.removeItem('best');
      expect(storage.getItem('best')).toBeNull();
      storage.clear();
      expect(storage.length).toBe(0);
    }
    // The two are separate stores.
    page.run("localStorage.setItem('only','local')");
    expect(page.run("sessionStorage.getItem('only')")).toBeNull();
    // A Page that probes IndexedDB still meets the browser's refusal, and the shim stood.
    expect(() => page.run('indexedDB')).toThrow(/sandboxed/);
    await page.close();
  });

  it('runs a Page that keeps its best score in localStorage', async () => {
    const page = await load('<!doctype html><html><head><title>Game</title></head><body><script>'
      + "localStorage.setItem('best','3'); document.body.dataset.ok = localStorage.getItem('best')"
      + '</script></body></html>');
    expect(page.document.body.dataset['ok']).toBe('3');
    await page.close();
  });

  it('leaves a storage the browser grants alone', async () => {
    const native = { getItem: () => 'native' };
    const page = await load('<p>x</p>', document => ({ document, localStorage: native }));
    expect(page.run('localStorage')).toBe(native);
    await page.close();
  });
});
