// KT-2504 — a thread at its bottom stays at the exact bottom when its last
// message grows; a user who scrolled up is never pulled back down.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { keepBottomOnGrowth } from '../useKeepBottomOnGrowth';

const CLIENT = 800;
const unobserve = vi.fn();
let resize: (sizes: [Element, number][]) => void;
let container: HTMLElement;
let last: HTMLElement;
let height: number;
let detach: () => void;

/** jsdom has no layout: drive the scroll metrics, clamped as a browser does. */
function scrollable(): HTMLElement {
  const el = document.createElement('div');
  let top = 0;
  Object.defineProperty(el, 'scrollHeight', { configurable: true, get: () => height });
  Object.defineProperty(el, 'clientHeight', { configurable: true, get: () => CLIENT });
  Object.defineProperty(el, 'scrollTop', {
    configurable: true,
    get: () => top,
    set: (value: number) => { top = Math.max(0, Math.min(value, height - CLIENT)); },
  });
  return el;
}

const userScrollTo = (top: number) => {
  container.scrollTop = top;
  container.dispatchEvent(new Event('scroll'));
};
const gap = () => height - container.scrollTop - CLIENT;
/** The last message grows by `by` px, then the observer reports it. */
function grow(by: number, from: number) {
  height += by;
  resize([[last, from + by]]);
}

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class {
    constructor(cb: ResizeObserverCallback) {
      resize = sizes => cb(
        sizes.map(([target, blockSize]) => ({ target, borderBoxSize: [{ blockSize }] }) as unknown as ResizeObserverEntry),
        this as unknown as ResizeObserver,
      );
    }
    observe() {}
    unobserve = unobserve;
    disconnect() {}
  });
  height = 3000;
  container = scrollable();
  last = document.createElement('div');
  container.append(document.createElement('div'), last);
  document.body.append(container);
  userScrollTo(height - CLIENT);
  detach = keepBottomOnGrowth(container, 80);
  // The first report of each element is its size, not growth.
  resize([[container, CLIENT], [last, 200]]);
  expect(gap()).toBe(0);
});

afterEach(() => {
  detach();
  container.remove();
  vi.unstubAllGlobals();
});

describe('keepBottomOnGrowth', () => {
  it('releases rows removed when changing transcript pages', async () => {
    last.remove();
    await vi.waitFor(() => expect(unobserve).toHaveBeenCalledWith(last));
  });

  it('keeps a thread at its bottom at the exact bottom when the last message grows', () => {
    grow(61, 200);
    expect(gap()).toBe(0);
    grow(300, 261);
    expect(gap()).toBe(0);
  });

  it.each([40, 300])('leaves a user who scrolled %i px up where they are', offset => {
    userScrollTo(height - CLIENT - offset);
    const top = container.scrollTop;
    grow(61, 200);
    expect(container.scrollTop).toBe(top);
  });

  it('does not pull back a user who scrolls up while the message keeps growing', () => {
    grow(61, 200);
    // The wheel turns before the pin's own scroll event is delivered.
    userScrollTo(container.scrollTop - 20);
    const top = container.scrollTop;
    grow(61, 261);
    expect(container.scrollTop).toBe(top);
  });
});
