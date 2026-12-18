import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { dispositionFilename, plainFilename, triggerDownload } from '../downloadBlob';

// Tiny helper — the contract of `triggerDownload` is "render an invisible
// `<a download>` and click it, then revoke the blob URL on the next tick".
// The test stubs `URL.createObjectURL` / `URL.revokeObjectURL` and asserts
// the anchor lifecycle.

describe('triggerDownload', () => {
  let createObjectURL: ReturnType<typeof vi.fn>;
  let revokeObjectURL: ReturnType<typeof vi.fn>;
  let originalCreate: typeof URL.createObjectURL;
  let originalRevoke: typeof URL.revokeObjectURL;

  beforeEach(() => {
    originalCreate = URL.createObjectURL;
    originalRevoke = URL.revokeObjectURL;
    createObjectURL = vi.fn(() => 'blob:fake/url-123');
    revokeObjectURL = vi.fn();
    URL.createObjectURL = createObjectURL as unknown as typeof URL.createObjectURL;
    URL.revokeObjectURL = revokeObjectURL as unknown as typeof URL.revokeObjectURL;
    vi.useFakeTimers();
  });

  afterEach(() => {
    URL.createObjectURL = originalCreate;
    URL.revokeObjectURL = originalRevoke;
    vi.useRealTimers();
  });

  it('creates a blob URL, clicks an invisible anchor, and revokes the URL on next tick', () => {
    const blob = new Blob(['hello'], { type: 'text/plain' });
    const clickSpy = vi.fn();
    // Spy on createElement BEFORE calling triggerDownload — we want to
    // catch the `<a>` it creates and replace its click() with our spy.
    const origCreate = document.createElement.bind(document);
    let anchor: HTMLAnchorElement | null = null;
    vi.spyOn(document, 'createElement').mockImplementation((tag) => {
      const el = origCreate(tag);
      if (tag === 'a') {
        anchor = el as HTMLAnchorElement;
        anchor.click = clickSpy;
      }
      return el;
    });

    triggerDownload('export.json', blob);

    expect(createObjectURL).toHaveBeenCalledWith(blob);
    expect(anchor).not.toBeNull();
    expect(anchor!.href).toBe('blob:fake/url-123');
    expect(anchor!.download).toBe('export.json');
    expect(clickSpy).toHaveBeenCalledTimes(1);

    // Revoke happens on the next tick — fake timers let us advance.
    expect(revokeObjectURL).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(revokeObjectURL).toHaveBeenCalledWith('blob:fake/url-123');
  });

  it('removes the anchor from the document body after click', () => {
    const blob = new Blob(['x'], { type: 'application/octet-stream' });
    const before = document.body.children.length;
    triggerDownload('a.bin', blob);
    // Anchor must NOT remain in the DOM — pre-fix a leak left N anchors
    // accumulating on every export click, which Playwright caught as
    // "expected exactly one button" assertions failing on subsequent runs.
    expect(document.body.children.length).toBe(before);
  });
});

// KT-2329 — the name of an export, read from its Content-Disposition.
describe('dispositionFilename', () => {
  it('prefers the percent-encoded filename* and keeps its accents and CJK', () => {
    expect(dispositionFilename("attachment; filename=\"Pr-venir.json\"; filename*=UTF-8''Pr%C3%A9venir.json", 'x.json')).toBe('Prévenir.json');
    expect(dispositionFilename("attachment; filename*=utf-8''%E6%97%A5%E5%A0%B1.json", 'x.json')).toBe('日報.json');
  });

  it('falls back on the plain name, then on the given one', () => {
    expect(dispositionFilename('attachment; filename="custom.json"', 'x.json')).toBe('custom.json');
    expect(dispositionFilename("attachment; filename=\"plain.json\"; filename*=UTF-8''%E0%A4", 'x.json')).toBe('plain.json');
    expect(dispositionFilename(null, 'x.json')).toBe('x.json');
    expect(dispositionFilename('attachment', 'x.json')).toBe('x.json');
  });

  // KT-2329 — a name is one file of the download folder: no separator, no
  // `..`, no hidden file, however it is encoded.
  it('cannot climb out of the download folder nor hide the file', () => {
    expect(dispositionFilename("attachment; filename*=UTF-8''..%2F..%2F.bashrc", 'x.json')).toBe('-.-.bashrc');
    expect(dispositionFilename("attachment; filename*=UTF-8''..%5C..%5CStartup%5Crun.json", 'x.json')).toBe('-.-Startup-run.json');
    expect(dispositionFilename("attachment; filename*=UTF-8''%2E%2E%2Fx.json", 'x.json')).toBe('-x.json');
    expect(dispositionFilename("attachment; filename*=UTF-8''%2E%2E", 'x.json')).toBe('x.json');
    expect(dispositionFilename('attachment; filename="../../.hidden.json"', 'x.json')).toBe('-.-.hidden.json');
    expect(dispositionFilename('attachment; filename=".."', 'x.json')).toBe('x.json');
    expect(dispositionFilename("attachment; filename*=UTF-8''a%0D%0Ab%00.json", 'x.json')).toBe('ab.json');
  });
});

describe('plainFilename', () => {
  it('reads a name as the server writes it (api/attachment.rs)', () => {
    for (const [name, plain] of [
      ['../../.bashrc', '-.-.bashrc'],
      ['..\\..\\Startup\\run.json', '-.-Startup-run.json'],
      ['a/b\\c.json', 'a-b-c.json'],
      ['..json', 'json'],
      ['Notes...kronn-qp.json', 'Notes.kronn-qp.json'],
      [' .hidden.json. ', 'hidden.json'],
      ['Prévenir-Grace.kronn-workflow.json', 'Prévenir-Grace.kronn-workflow.json'],
    ]) {
      expect(plainFilename(name, 'export')).toBe(plain);
    }
    expect(plainFilename('...', 'export')).toBe('export');
  });

  it('drops the characters that disguise a name, and keeps joiners', () => {
    expect(plainFilename('invoice\u202Egnp.exe', 'export')).toBe('invoicegnp.exe');
    expect(dispositionFilename("inline; filename*=UTF-8''invoice%E2%80%AEgnp.exe", 'export')).toBe('invoicegnp.exe');
    for (const c of ['\u061C', '\u200B', '\u200E', '\u200F', '\u202A', '\u202B', '\u202C', '\u202D', '\u202E',
      '\u2060', '\u2066', '\u2067', '\u2068', '\u2069', '\uFEFF']) {
      expect(plainFilename(`a${c}.${c}.b${c}.json`, 'export'), `U+${c.codePointAt(0)!.toString(16)}`).toBe('a.b.json');
    }
    for (const joiner of ['\u200C', '\u200D']) {
      expect(plainFilename(`👩${joiner}💻.json`, 'export')).toBe(`👩${joiner}💻.json`);
    }
  });

  it('reads its fallback the same way', () => {
    expect(plainFilename('..', '../evil.json')).toBe('-evil.json');
    expect(dispositionFilename('attachment; filename=".."', '../.ssh/config')).toBe('-.ssh-config');
    expect(plainFilename('...', '..')).toBe('download');
  });

  it('names the downloaded file plainly whatever its caller gives', () => {
    const anchors: HTMLAnchorElement[] = [];
    const spy = vi.spyOn(document, 'createElement').mockImplementation(tag => {
      const el = Document.prototype.createElement.call(document, tag);
      if (tag === 'a') { (el as HTMLAnchorElement).click = vi.fn(); anchors.push(el as HTMLAnchorElement); }
      return el;
    });
    const create = URL.createObjectURL;
    URL.createObjectURL = (() => 'blob:fake') as typeof URL.createObjectURL;
    try {
      triggerDownload('../.ssh/config', new Blob(['x']));
      triggerDownload('..', new Blob(['x']));
    } finally {
      URL.createObjectURL = create;
      spy.mockRestore();
    }
    expect(anchors.map(anchor => anchor.download)).toEqual(['-.ssh-config', 'download']);
  });
});
