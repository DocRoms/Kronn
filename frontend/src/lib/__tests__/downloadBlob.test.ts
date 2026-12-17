import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import { dispositionFilename, triggerDownload } from '../downloadBlob';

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
});
