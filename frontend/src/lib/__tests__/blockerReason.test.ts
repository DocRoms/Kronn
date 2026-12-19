import { describe, expect, it } from 'vitest';
import { blockerReasonKey } from '../blockerReason';
import { t } from '../i18n';

// KT-2451 — a native step agent below Full access, or given read-only repositories, blocks the workflow.
describe('blockerReasonKey — native step agents', () => {
  it.each(['native_full_level_required', 'native_read_only_unsupported'])('words %s in every locale', reason => {
    const key = blockerReasonKey(reason, 'misconfigured_step');
    expect(key).toBe(`wf.blockerReason.${reason}`);
    for (const locale of ['fr', 'en', 'es', 'zh'] as const) expect(t(locale, key), locale).not.toBe(key);
  });
});
