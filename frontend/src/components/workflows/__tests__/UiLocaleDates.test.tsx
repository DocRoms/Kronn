// KT-2248 — with the UI in French and an English browser, dates and numbers
// read in French: nothing falls back to the browser's default locale.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { render } from '@testing-library/react';
import { I18nProvider } from '../../../lib/I18nContext';
import { WatchStatusLine } from '../WatchStatusLine';
import { StepTokensBadge } from '../StepTokens';
import type { StepResult, WatchStatus } from '../../../types/generated';

/** An English browser: a call with no locale (or `[]`) formats in en-US. */
function useEnglishBrowser() {
  const spies: Array<{ mockRestore: () => void }> = [];
  const wrap = (proto: object, name: 'toLocaleString' | 'toLocaleDateString' | 'toLocaleTimeString') => {
    const target = proto as unknown as Record<string, (...a: unknown[]) => string>;
    const original = target[name];
    spies.push(vi.spyOn(target, name).mockImplementation(function (this: unknown, ...args: unknown[]) {
      const [locale, ...rest] = args;
      const none = locale === undefined || (Array.isArray(locale) && locale.length === 0);
      return original.call(this, none ? 'en-US' : locale, ...rest);
    }));
  };
  wrap(Date.prototype, 'toLocaleString');
  wrap(Date.prototype, 'toLocaleDateString');
  wrap(Date.prototype, 'toLocaleTimeString');
  wrap(Number.prototype, 'toLocaleString');
  return () => spies.forEach(spy => spy.mockRestore());
}

const AT = '2026-12-05T12:35:51Z';
let restore: () => void;
beforeEach(() => { restore = useEnglishBrowser(); });
afterEach(() => restore());

describe('the UI locale rules dates and numbers, not the browser', () => {
  it('writes a poll date in the French format', () => {
    const status = { last_poll_at: AT, failing: false, unchanged_count: 0, changed_count: 0, error_count: 0, consecutive_failures: 0 } as unknown as WatchStatus;
    const { getByTestId } = render(<I18nProvider><WatchStatusLine status={status} /></I18nProvider>);
    const text = getByTestId('watch-status').textContent ?? '';
    expect(text).toContain(new Date(AT).toLocaleString('fr'));
    expect(text).not.toMatch(/AM|PM/);
  });

  it('groups a token count the French way', () => {
    const sr = { tokens_used: 12345 } as unknown as StepResult;
    const { container } = render(<I18nProvider><StepTokensBadge sr={sr} t={k => k} className="x" /></I18nProvider>);
    expect(container.textContent).toContain((12345).toLocaleString('fr'));
    expect(container.textContent).not.toContain('12,345');
  });
});
