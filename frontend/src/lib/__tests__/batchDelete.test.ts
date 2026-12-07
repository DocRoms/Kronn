import { describe, expect, it, vi } from 'vitest';
import {
  BATCH_CHILD_RUNNING, batchDeleteRefusal, batchDeleteToast, batchStopToast, pruneLiveRuns, stopBatch,
  withRun, withoutRun,
} from '../batchDelete';
import { ApiRequestError } from '../apiRequestError';
import { refusalMessage, userError } from '../userError';
import { pluralForm } from '../i18n/plural';
import en from '../i18n/locales/en';
import fr from '../i18n/locales/fr';

type Dict = Record<string, string>;

const translator = (dict: Dict, locale: 'en' | 'fr') => {
  const t = (key: string, ...args: (string | number)[]) =>
    args.reduce<string>(
      (text, arg, index) => text.split(`{${index}}`).join(String(arg)),
      dict[key] ?? key,
    );
  const tp = (key: string, count: number, ...args: (string | number)[]) =>
    t(`${key}.${pluralForm(locale, count)}`, count, ...args);
  return { t, tp };
};

describe('batchDeleteToast (KT-2209)', () => {
  const { t, tp } = translator(en as Dict, 'en');

  it('is a plain success when every worktree went with its discussion', () => {
    expect(batchDeleteToast({ discussions_deleted: 2 }, t, tp)).toEqual({
      message: 'Batch deleted (2 discussions removed)',
      kind: 'success',
      persistent: false,
    });
    expect(
      batchDeleteToast({ discussions_deleted: 2, kept_worktrees: [], kept_branches: [] }, t, tp).kind,
    ).toBe('success');
  });

  it('says how many worktrees stayed on disk, each with its reason, one per line', () => {
    const kept = [
      'worktree kept at /repo/.kronn/worktrees/a: it is also the worktree of discussion(s) d-9',
      'worktree kept at /repo/.kronn/worktrees/b: uncommitted work',
    ];
    const toast = batchDeleteToast({ discussions_deleted: 3, kept_worktrees: kept }, t, tp);
    expect(toast.kind).toBe('warning');
    expect(toast.persistent).toBe(true);
    expect(toast.message).toContain('3 discussions removed');
    expect(toast.message).toContain('2 worktrees kept on disk');
    expect(toast.message).toContain(`${kept[0]}\n${kept[1]}`);
    expect(toast.message).not.toContain('worktree(s)');
  });

  it('counts a kept branch as a branch, not as a worktree', () => {
    const branches = ['branch kept: kronn/fix-1a2b3c4d (commit abc is reachable from no other ref)'];
    const toast = batchDeleteToast({ discussions_deleted: 1, kept_branches: branches }, t, tp);
    expect(toast.message).toContain('1 branch kept');
    expect(toast.message).not.toContain('worktree');
    expect(toast.message).toContain(branches[0]);
    expect(toast.kind).toBe('success');
    expect(toast.persistent).toBe(true);
  });

  it('uses the locale plural, never a "(s)" form', () => {
    const french = translator(fr as Dict, 'fr');
    const one = batchDeleteToast({ discussions_deleted: 2, kept_worktrees: ['a'] }, french.t, french.tp);
    expect(one.message).toContain('1 worktree gardé sur le disque');
    const two = batchDeleteToast({ discussions_deleted: 2, kept_worktrees: ['a', 'b'] }, french.t, french.tp);
    expect(two.message).toContain('2 worktrees gardés sur le disque');
    for (const message of [one.message, two.message]) expect(message).not.toMatch(/\(s\)/);
  });
});

describe('batchDeleteRefusal (KT-2209)', () => {
  const refusal = '«Fix the parser» cannot be deleted: its agent or one of its commands is still running.';

  it('names « Stop the batch » in the person language for the batch_child_running code', () => {
    const french = translator(fr as Dict, 'fr');
    const shown = batchDeleteRefusal(refusal, BATCH_CHILD_RUNNING, french.t);
    expect(shown).toContain(refusal);
    expect(shown).toContain('« Arrêter le lot »');
    const english = batchDeleteRefusal(refusal, BATCH_CHILD_RUNNING, translator(en as Dict, 'en').t);
    // Said once: the backend text no longer names the action itself.
    expect(english.match(/Stop the batch/g)).toHaveLength(1);
  });

  it('adds no hint to another code, whatever the text says', () => {
    const { t } = translator(en as Dict, 'en');
    expect(batchDeleteRefusal(refusal, 'conflict', t)).toBe(`Delete failed: ${refusal}`);
    const other = '«Fix» cannot be deleted: its worktree holds unsaved work';
    expect(batchDeleteRefusal(other, undefined, t)).toBe(`Delete failed: ${other}`);
  });

  it('shows what releasing a task checkout said, and keeps the toast open', () => {
    const { t, tp } = translator(en as Dict, 'en');
    const toast = batchDeleteToast(
      { discussions_deleted: 1, notes: ['orphaned worker checkout /w released'] },
      t,
      tp,
    );
    expect(toast.message).toContain('orphaned worker checkout /w released');
    expect(toast.persistent).toBe(true);
  });
});

describe('the batches offering « Stop the batch » after a refused delete (KT-2209)', () => {
  it('adds a batch once and forgets it once deleted', () => {
    const none: ReadonlySet<string> = new Set();
    const one = withRun(none, 'run-1');
    expect([...one]).toEqual(['run-1']);
    expect(withRun(one, 'run-1')).toBe(one);
    expect(withoutRun(one, 'run-1').size).toBe(0);
    expect(withoutRun(none, 'run-1')).toBe(none);
  });

  it('drops, at a refresh, a batch that ended with no live work or that is gone', () => {
    const runs: ReadonlySet<string> = new Set(['ended', 'gone', 'live', 'running']);
    const pruned = pruneLiveRuns(runs, [
      { run_id: 'ended', status: 'Success', live_work: false },
      { run_id: 'live', status: 'Success', live_work: true },
      { run_id: 'running', status: 'Running', live_work: false },
    ]);
    expect([...pruned].sort()).toEqual(['live', 'running']);
  });

  it('forgets the batch after a Stop that answers, and keeps it when Stop fails', async () => {
    const { t } = translator(en as Dict, 'en');
    const forget = vi.fn();
    const refresh = vi.fn();
    const toasts: [string, string][] = [];
    const deps = {
      toast: (message: string, kind: string) => { toasts.push([message, kind]); },
      forget,
      refresh,
      t,
    };

    await stopBatch('run-1', {
      ...deps,
      stop: async () => ({ run_cancelled: false, child_discs_cancelled: 0 }),
    });
    expect(forget).toHaveBeenCalledWith('run-1');
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(toasts.at(-1)).toEqual([en['disc.batchStopNothing'], 'info']);

    forget.mockClear();
    await stopBatch('run-2', {
      ...deps,
      stop: async () => { throw new Error('the server is gone'); },
    });
    expect(forget).not.toHaveBeenCalled();
    expect(toasts.at(-1)?.[1]).toBe('error');
    expect(toasts.at(-1)?.[0]).toContain('the server is gone');
  });

  it('keeps the same set when the refresh changes nothing', () => {
    const runs: ReadonlySet<string> = new Set(['live']);
    expect(pruneLiveRuns(runs, [{ run_id: 'live', status: 'Cancelled', live_work: true }])).toBe(runs);
    const none: ReadonlySet<string> = new Set();
    expect(pruneLiveRuns(none, [])).toBe(none);
  });
});

describe('batchStopToast (KT-2209)', () => {
  it('says the batch stopped when something was stopped', () => {
    const { t } = translator(en as Dict, 'en');
    expect(batchStopToast({ run_cancelled: true, child_discs_cancelled: 0 }, t))
      .toEqual({ message: 'Batch stopped', kind: 'success' });
    expect(batchStopToast({ run_cancelled: false, child_discs_cancelled: 2 }, t).kind).toBe('success');
  });

  it('says there was nothing to stop when nothing ran', () => {
    const french = translator(fr as Dict, 'fr');
    expect(batchStopToast({ run_cancelled: false, child_discs_cancelled: 0 }, french.t))
      .toEqual({ message: 'Rien à arrêter — le lot a déjà terminé', kind: 'info' });
  });
});

describe('refusalMessage (KT-2209)', () => {
  // The create and retry toasts of the discussions page use it too: a
  // refused Isolated creation names a path ("at …"), which `userError` hid.
  it('shows a refusal with "at " in it whole, as create and retry do', () => {
    const refusal = 'A worktree already exists at /repo/.kronn/worktrees/p--fix-1a2b3c4d for this '
      + 'discussion: it was not made from `develop`. Remove it, then retry.';
    const error = new ApiRequestError(refusal, 'conflict', { success: false, error: refusal });
    expect(userError(error)).not.toBe(refusal);
    expect(refusalMessage(error)).toBe(refusal);
  });

  it('shows a long refusal the backend worded whole, path and all', () => {
    const refusal =
      '«Fix the parser» cannot be deleted: the worktree /Users/me/repo/.kronn/worktrees/proj--fix-the-parser-1a2b3c4d '
      + 'holds uncommitted work at src/parser.rs: commit or remove it, then retry. '
      + 'Nothing was deleted, and the other children of this batch are untouched.';
    expect(refusal.length).toBeGreaterThan(200);
    const error = new ApiRequestError(refusal, 'conflict', { success: false, error: refusal });
    expect(refusalMessage(error)).toBe(refusal);
  });

  it('keeps the generic message for what is no refusal', () => {
    const crash = new Error(`TypeError: x is undefined\n    at foo (bar.js:1:2)`);
    expect(refusalMessage(crash)).toBe('Une erreur est survenue. Réessayez.');
  });
});
