import { describe, expect, it, vi } from 'vitest';
import {
  BATCH_CHILD_RUNNING, MAX_KEPT_LINES, batchDeleteRefusal, batchDeleteToast, batchStopToast, keptCopyText,
  keptReasonWords, keptShortName, pruneLiveRuns, stopBatch, withRun, withoutRun,
} from '../batchDelete';
import type { BatchDeleteKept, BatchDeleteKeptReason } from '../../types/generated';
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

describe('batchDeleteToast (KT-2209, KT-2270)', () => {
  const { t, tp } = translator(en as Dict, 'en');
  const commitA = '1dbc7f162f202cf902ccc38820835ad51969e941';
  const commitB = '26baff0159881f851dfcc95e934bccc8b82087a1';
  // The four items of the KT-2209 capture: two worktrees, two branches.
  const captured: BatchDeleteKept[] = [
    {
      kind: 'worktree',
      path: '/private/tmp/claude-502/-Users-priol-Repositories-Kronn/3d2a9848/scratchpad/qa/repos/demo-shop/.kronn/worktrees/demo-shop--traduire-une-fiche-mug-bleu-18ea9311',
      branch: null,
      reason: { code: 'unregistered_worktree' },
      detail: 'worktree kept at /private/tmp/…/demo-shop--traduire-une-fiche-mug-bleu-18ea9311: git no longer lists it as a worktree',
    },
    {
      kind: 'worktree',
      path: '/Users/me/repos/legacy-checkouts/tote-bag-6',
      branch: null,
      reason: { code: 'unmanaged_worktree' },
      detail: 'worktree kept at /Users/me/repos/legacy-checkouts/tote-bag-6: Kronn does not manage this worktree',
    },
    {
      kind: 'branch',
      path: null,
      branch: 'kronn/traduire-une-fiche-poster-ville-5bfcd349',
      reason: { code: 'unmerged_commit', commit: commitA },
      detail: `branch kept: kronn/traduire-une-fiche-poster-ville-5bfcd349 (commit ${commitA} is reachable from no other ref)`,
    },
    {
      kind: 'branch',
      path: null,
      branch: 'kronn/traduire-une-fiche-carnet-a5-f8efe8c8',
      reason: { code: 'unmerged_commit', commit: commitB },
      detail: `branch kept: kronn/traduire-une-fiche-carnet-a5-f8efe8c8 (commit ${commitB} is reachable from no other ref)`,
    },
  ];
  const res = {
    discussions_deleted: 4,
    kept_worktrees: captured.slice(0, 2).map(item => item.detail),
    kept_branches: captured.slice(2).map(item => item.detail),
    kept: captured,
  };

  it('is a plain success when every worktree went with its discussion', () => {
    expect(batchDeleteToast({ discussions_deleted: 2 }, t, tp)).toEqual({
      message: 'Batch deleted (2 discussions removed)',
      kind: 'success',
      persistent: false,
      details: null,
    });
    expect(
      batchDeleteToast({ discussions_deleted: 2, kept_worktrees: [], kept_branches: [], kept: [] }, t, tp).kind,
    ).toBe('success');
  });

  it('names at most three kept items, short, and counts the rest', () => {
    const toast = batchDeleteToast(res, t, tp);
    expect(toast.kind).toBe('warning');
    expect(toast.persistent).toBe(true);
    expect(toast.message.split('\n')).toEqual([
      'Batch deleted (4 discussions removed)',
      '',
      'Kronn kept 2 worktrees and 2 branches:',
      '• demo-shop--traduire-une…18ea9311: git no longer lists it',
      '• tote-bag-6: not managed by Kronn',
      '• traduire-une-fiche…5bfcd349: commit 1dbc7f1 is on no other branch',
      'and 1 more, in « Details »',
    ]);
    expect(toast.message.split('\n').filter(line => line.startsWith('• '))).toHaveLength(MAX_KEPT_LINES);
    // No path (the home folder above all) and no full commit id in the toast.
    expect(toast.message).not.toMatch(/\/(Users|private|home)\//);
    expect(toast.message).not.toMatch(/(^|[\s(])\/[^\s]*\//m);
    expect(toast.message).not.toContain(commitA);
    expect(toast.message).not.toContain(commitB);
    // The whole of it is behind « Details ».
    expect(toast.details).toEqual({ items: captured, notes: [] });
    expect(keptCopyText(toast.details!).split('\n')).toEqual([
      captured[0].path, captured[1].path, captured[2].branch, captured[3].branch,
    ]);
  });

  it('says it in French end to end, with non-breaking spaces', () => {
    const french = translator(fr as Dict, 'fr');
    const toast = batchDeleteToast(res, french.t, french.tp);
    const nbsp = ' ';
    expect(toast.message).toContain(`Kronn a gardé 2 worktrees et 2 branches${nbsp}:`);
    expect(toast.message).toContain(`• tote-bag-6${nbsp}: Kronn ne le gère pas`);
    expect(toast.message).toContain('commit 1dbc7f1 sur aucune autre branche');
    expect(toast.message).toContain(`et 1 autre, dans «${nbsp}Détails${nbsp}»`);
    for (const english of ['kept at', 'reachable', 'no longer lists', 'does not manage', 'branch kept']) {
      expect(toast.message).not.toContain(english);
    }
  });

  it('says a worktree another discussion shares, and how many share it', () => {
    const shared: BatchDeleteKept = {
      kind: 'worktree', path: '/repo/.kronn/worktrees/p--fix-1a2b3c4d', branch: null,
      reason: { code: 'shared_worktree', discussions: ['d-9'] },
      detail: 'worktree kept at /repo/.kronn/worktrees/p--fix-1a2b3c4d: it is also the worktree of discussion(s) d-9',
    };
    const toast = batchDeleteToast({ discussions_deleted: 1, kept: [shared] }, t, tp);
    expect(toast.message).toContain('Kronn kept 1 worktree:');
    expect(toast.message).toContain('• p--fix-1a2b3c4d: another discussion uses it');
    const two = { ...shared, reason: { code: 'shared_worktree' as const, discussions: ['d-9', 'd-8'] } };
    expect(batchDeleteToast({ discussions_deleted: 1, kept: [two] }, t, tp).message)
      .toContain('2 other discussions use it');
  });

  it('counts a kept branch as a branch, not as a worktree', () => {
    const toast = batchDeleteToast({ discussions_deleted: 1, kept: [captured[2]] }, t, tp);
    expect(toast.message).toContain('Kronn kept 1 branch:');
    expect(toast.message).not.toContain('worktree');
    expect(toast.kind).toBe('success');
    expect(toast.persistent).toBe(true);
  });

  it('counts and copies the discussion branch a worktree on another branch also keeps (KT-2270)', () => {
    const other: BatchDeleteKept = {
      kind: 'branch', path: null, branch: 'feature/by-hand',
      reason: { code: 'not_the_discussion_branch', expected: 'kronn/fix-1a2b3c4d' },
      detail: 'branch kept: feature/by-hand (the worktree was on it, not on the discussion branch kronn/fix-1a2b3c4d: neither is deleted)',
    };
    const toast = batchDeleteToast({ discussions_deleted: 1, kept: [other] }, t, tp);
    expect(toast.message).toContain('Kronn kept 2 branches:');
    expect(keptCopyText(toast.details!).split('\n')).toEqual(['feature/by-hand', 'kronn/fix-1a2b3c4d']);
  });

  it('from an older server, names no path and sends the English reasons to « Details »', () => {
    const kept = ['worktree kept at /Users/me/repo/.kronn/worktrees/a: uncommitted work'];
    const toast = batchDeleteToast({ discussions_deleted: 1, kept_worktrees: kept }, t, tp);
    expect(toast.message).toContain('• Worktree: reason in « Details »');
    expect(toast.message).not.toContain('/Users/');
    expect(toast.details?.items.map(item => item.detail)).toEqual(kept);
  });

  it('uses the locale plural, never a "(s)" form', () => {
    const french = translator(fr as Dict, 'fr');
    const one = batchDeleteToast({ discussions_deleted: 2, kept: [captured[1]] }, french.t, french.tp);
    expect(one.message).toContain('Kronn a gardé 1 worktree :');
    const two = batchDeleteToast({ discussions_deleted: 2, kept: captured.slice(0, 2) }, french.t, french.tp);
    expect(two.message).toContain('Kronn a gardé 2 worktrees :');
    for (const message of [one.message, two.message]) expect(message).not.toMatch(/\(s\)/);
  });
});

describe('keptShortName (KT-2270)', () => {
  const { t } = translator(en as Dict, 'en');
  it('names a worktree by its folder and a branch without kronn/, cut in the middle when long', () => {
    expect(keptShortName({ kind: 'worktree', path: '/a/b/short-name/', branch: null, reason: { code: 'other' }, detail: '' }, t))
      .toBe('short-name');
    const long = keptShortName({ kind: 'branch', path: null, branch: 'kronn/a-very-long-branch-name-for-a-child-1a2b3c4d', reason: { code: 'other' }, detail: '' }, t);
    expect(long).toBe('a-very-long-branch-name…1a2b3c4d');
    expect(long.length).toBeLessThanOrEqual(32);
  });

  it('never cuts a character outside the BMP in half', () => {
    const name = keptShortName({ kind: 'branch', path: null, branch: `kronn/${'𠮷'.repeat(40)}`, reason: { code: 'other' }, detail: '' }, t);
    expect(name).toBe(`${'𠮷'.repeat(19)}…${'𠮷'.repeat(12)}`);
    expect(name).not.toMatch(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/);
  });
});

describe('keptReasonWords (KT-2270)', () => {
  const { t, tp } = translator(en as Dict, 'en');
  const french = translator(fr as Dict, 'fr');
  const worded: BatchDeleteKeptReason[] = [
    { code: 'shared_worktree', discussions: ['d-1'] },
    { code: 'unregistered_worktree' },
    { code: 'unmanaged_worktree' },
    { code: 'unsaved_work' },
    { code: 'unreadable_worktree' },
    { code: 'nested_repository' },
    { code: 'partly_removed' },
    { code: 'unmerged_commit', commit: '1dbc7f162f202cf902ccc38820835ad51969e941' },
    { code: 'branch_in_use' },
    { code: 'not_the_discussion_branch', expected: 'kronn/fix-1a2b3c4d' },
    { code: 'no_own_branch' },
  ];

  it.each(worded.map(reason => [reason.code, reason] as const))('words %s in every language', (_code, reason) => {
    for (const tr of [{ t, tp }, french]) {
      const words = keptReasonWords(reason, tr.t, tr.tp);
      expect(words).not.toBeNull();
      expect(words).not.toMatch(/^disc\.batchKept/);
    }
  });

  it('words neither `other` nor a code a newer server sent: their English detail is quoted', () => {
    expect(keptReasonWords({ code: 'other' }, t, tp)).toBeNull();
    const newer = { code: 'kept_for_a_reason_from_later' } as unknown as BatchDeleteKeptReason;
    expect(keptReasonWords(newer, t, tp)).toBeNull();
    const toast = batchDeleteToast({
      discussions_deleted: 1,
      kept: [{ kind: 'worktree', path: '/repo/.kronn/worktrees/p--a-1a2b3c4d', branch: null, reason: newer, detail: 'kept for a later reason' }],
    }, t, tp);
    expect(toast.message).toContain('• p--a-1a2b3c4d: reason in « Details »');
  });
});

describe('batchDeleteRefusal (KT-2209, KT-2270)', () => {
  const refusal = '«Fix the parser» cannot be deleted: its agent or one of its commands is still running.';
  const running = new ApiRequestError(refusal, BATCH_CHILD_RUNNING, { error_params: { child: 'Fix the parser' } });
  const french = translator(fr as Dict, 'fr');
  const refused = (code: string, error: string, error_params: Record<string, string>) =>
    new ApiRequestError(error, code, { success: false, data: null, error, error_code: code, error_params });

  it('names the running child and « Stop the batch » in the French toast', () => {
    expect(batchDeleteRefusal(running, french.t, french.tp).message).toBe(
      'Échec de la suppression\u00a0: la discussion «\u00a0Fix the parser\u00a0» du batch a encore son agent'
      + ' ou une de ses commandes en cours.\nUtilisez «\u00a0Arrêter le batch\u00a0» dans le menu du batch, puis supprimez-le.',
    );
    const english = batchDeleteRefusal(running, translator(en as Dict, 'en').t, translator(en as Dict, 'en').tp).message;
    // Said once: the backend text no longer names the action itself.
    expect(english.match(/Stop the batch/g)).toHaveLength(1);
  });

  it('adds no hint to another code, and names no path', () => {
    const { t, tp } = translator(en as Dict, 'en');
    const unsaved = new ApiRequestError(
      '«Fix» cannot be deleted: the worktree /Users/me/repo/.kronn/worktrees/p--fix-1a2b3c4d holds uncommitted work',
      'batch_child_unsaved_work',
      { error_params: { child: 'Fix' } },
    );
    const shown = batchDeleteRefusal(unsaved, t, tp).message;
    expect(shown).toBe(`Delete failed: ${t('refusal.batchChildUnsavedWork', 'Fix')}`);
    expect(shown).not.toContain('/');
  });

  // KT-2270 — what the person needs to act, the English text gave and the toast lost.
  it('says in French what to do about each refusal a person acts on, with no path', () => {
    // Today, whatever the hour the test runs: a time of another day also shows its date.
    const retryAt = new Date();
    retryAt.setHours(12, 34, 0, 0);
    const time = retryAt.toLocaleTimeString('fr', { hour: '2-digit', minute: '2-digit' });
    const cases: [ApiRequestError, string][] = [
      [refused('batch_child_orphan_checkout',
        '«Fix» cannot be deleted: an orphaned worker checkout still holds work: /w/1 has 1 uncommitted file',
        { child: 'Fix' }), 'enregistrez-le ou libérez-le, puis supprimez de nouveau'],
      [refused('batch_child_checkout_held',
        `«Fix» cannot be deleted: the checkout of finished task execution e-1 (KT-3) cannot be released yet: it finished less than 10 minutes ago; retry after ${retryAt.toISOString()}`,
        { child: 'Fix', retry_after: retryAt.toISOString() }), `ne peut pas être libéré avant ${time}`],
      [refused('batch_child_task_execution',
        '«Fix» cannot be deleted: this discussion is the room or sub-discussion of unfinished task execution(s) e-1 (KT-3, Running), e-2 (KT-4, Paused): cancel them first',
        { child: 'Fix', executions: '2' }), 'a 2 runs de tâche pas encore terminés\u00a0: annulez-les d’abord'],
      [refused('batch_child_worktree_in_use',
        '«Fix» cannot be deleted: workflow run r-9 is still working in its worktree. Retry once it has finished.',
        { child: 'Fix' }), 'supprimez de nouveau une fois qu’il est terminé'],
    ];
    for (const [error, action] of cases) {
      const shown = batchDeleteRefusal(error, french.t, french.tp, 'fr').message;
      expect(shown, error.code).toContain(action);
      expect(shown, error.code).toContain('«\u00a0Fix\u00a0»');
      expect(shown, error.code).not.toContain('/');
    }
  });

  it('puts the server text, exactly as received, behind « Details »', () => {
    const text = '«Fix» cannot be deleted: …\nBefore this refusal, these checkouts were released: '
      + 'the orphaned worker checkout /repo/.kronn/worktrees/w-1 («Fix»).\nNo discussion was deleted and no work was stopped.';
    const held = refused('batch_child_checkout_held', text, { child: 'Fix', released: '1' });
    const shown = batchDeleteRefusal(held, french.t, french.tp, 'fr');
    expect(shown.details).toEqual({ items: [], notes: [], refusal: text });
    expect(keptCopyText(shown.details!)).toBe(text);
    expect(shown.message).not.toContain('/repo/');
    expect(batchDeleteRefusal(new Error('the server is gone'), french.t, french.tp).details).toBeNull();
  });

  it('says how many task checkouts went before the refusal', () => {
    const held = new ApiRequestError(
      '«Fix» cannot be deleted: …\nBefore this refusal, these checkouts were released: /w/1; /w/2.',
      'batch_child_checkout_held',
      { error_params: { child: 'Fix', released: '2' } },
    );
    const shown = batchDeleteRefusal(held, french.t, french.tp).message;
    expect(shown.split('\n')).toEqual([
      `Échec de la suppression\u00a0: ${french.t('refusal.batchChildCheckoutHeld', 'Fix')}`,
      'Avant de refuser, Kronn a libéré 2 checkouts de tâche\u00a0; aucune discussion n’a été supprimée.',
    ]);
    expect(shown).not.toContain('/w/');
  });

  it('says a batch already deleted elsewhere is gone, in the person language', () => {
    const gone = refused('not_found', 'Run not found', {});
    const shown = batchDeleteRefusal(gone, french.t, french.tp);
    expect(shown.message).toBe(`Échec de la suppression\u00a0: ${fr['refusal.batchGone']}`);
    // « Run not found » would add nothing behind « Details ».
    expect(shown.details).toBeNull();
  });

  it('quotes the English text whole for a code this interface does not know', () => {
    const { t, tp } = translator(en as Dict, 'en');
    const text = '«Fix» cannot be deleted: something a newer server checks';
    const newer = new ApiRequestError(text, 'batch_child_from_later', { error: text, error_params: { child: 'Fix' } });
    expect(batchDeleteRefusal(newer, t, tp).message).toBe(`Delete failed: ${text}`);
    expect(batchDeleteRefusal(new Error('the server is gone'), t, tp).message).toBe('Delete failed: the server is gone');
  });

  it('counts what releasing a task checkout said, keeps it in « Details » and the toast open', () => {
    const { t, tp } = translator(en as Dict, 'en');
    const notes = ['orphaned worker checkout /w released'];
    const toast = batchDeleteToast({ discussions_deleted: 1, notes }, t, tp);
    expect(toast.message).toContain('1 note about released task checkouts, in « Details »');
    expect(toast.message).not.toContain('/w');
    expect(toast.details).toEqual({ items: [], notes });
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

  it('says a batch already deleted elsewhere is gone when Stop finds no run (KT-2270)', async () => {
    const french = translator(fr as Dict, 'fr');
    const toasts: [string, string][] = [];
    await stopBatch('run-gone', {
      stop: async () => { throw new ApiRequestError('Run not found', 'not_found', { error: 'Run not found' }); },
      toast: (message: string, kind: string) => { toasts.push([message, kind]); },
      forget: vi.fn(),
      refresh: vi.fn(),
      t: french.t,
    });
    expect(toasts).toEqual([[french.t('disc.batchStopError', fr['refusal.batchGone']), 'error']]);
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
      .toEqual({ message: 'Rien à arrêter — le batch a déjà terminé', kind: 'info' });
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

  it('never reads a refusal that names « the timeout field » as a network timeout (KT-2212)', () => {
    const refusal = '`nice` cannot invoke a shell or command wrapper. Name the program itself; for a time limit, use the timeout field.';
    const error = new ApiRequestError(refusal, undefined, { success: false, error: refusal });
    expect(userError(error)).not.toBe(refusal);
    expect(refusalMessage(error, 'fallback')).toBe(refusal);
    expect(refusalMessage(new Error('Failed to fetch'), 'fallback')).toBe('Impossible de contacter le serveur. Vérifiez votre connexion.');
  });
});
