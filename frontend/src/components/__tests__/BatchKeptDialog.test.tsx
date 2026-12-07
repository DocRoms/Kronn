import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { BatchKeptDialog } from '../BatchKeptDialog';
import type { BatchKeptDetails } from '../../lib/batchDelete';
import type { BatchDeleteKeptReason } from '../../types/generated';

vi.mock('../../lib/I18nContext', () => ({
  useT: () => ({
    t: (key: string, ...args: (string | number)[]) => [key, ...args].join(' '),
    tp: (key: string, count: number, ...args: (string | number)[]) => [`${key}.${count === 1 ? 'one' : 'other'}`, count, ...args].join(' '),
  }),
}));

const commit = '1dbc7f162f202cf902ccc38820835ad51969e941';
const details: BatchKeptDetails = {
  items: [
    {
      kind: 'worktree',
      path: '/repos/demo-shop/.kronn/worktrees/demo-shop--traduire-une-fiche-18ea9311',
      branch: null,
      reason: { code: 'shared_worktree', discussions: ['d-outside', 'd-gone'] },
      detail: 'worktree kept at /repos/…: it is also the worktree of discussion(s) d-outside, d-gone',
    },
    {
      kind: 'branch',
      path: null,
      branch: 'kronn/traduire-une-fiche-5bfcd349',
      reason: { code: 'unmerged_commit', commit },
      detail: `branch kept: kronn/traduire-une-fiche-5bfcd349 (commit ${commit} is reachable from no other ref)`,
    },
    {
      kind: 'worktree',
      path: '/repos/demo-shop/.kronn/worktrees/tote-bag-6',
      branch: null,
      reason: { code: 'other' },
      detail: 'worktree kept at /repos/demo-shop/.kronn/worktrees/tote-bag-6: fatal: lock held',
    },
  ],
  notes: ['task checkout released, branch kept'],
};

describe('BatchKeptDialog (KT-2270)', () => {
  it('lists every kept item whole: full path, branch, commit and sharers', () => {
    const onClose = vi.fn();
    render(<BatchKeptDialog details={details} titleOf={id => (id === 'd-outside' ? 'Fiche mug' : undefined)} onClose={onClose} />);

    const items = screen.getAllByTestId('batch-kept-item');
    expect(items).toHaveLength(3);
    expect(within(items[0]).getByText(details.items[0].path!)).toBeTruthy();
    expect(items[0].textContent).toContain('disc.batchKept.sharedWith Fiche mug, d-gone');
    expect(within(items[1]).getByText('kronn/traduire-une-fiche-5bfcd349')).toBeTruthy();
    expect(items[1].textContent).toContain(commit);
    // A reason Kronn does not code is quoted as received, under a localized lead.
    expect(items[2].textContent).toContain('disc.batchKept.asReceived');
    expect(items[2].querySelector('q')?.textContent).toBe(details.items[2].detail);
    expect(screen.getByText('disc.batchKept.notesTitle')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'common.close' }));
    expect(onClose).toHaveBeenCalled();
    expect(screen.getByText('disc.batchKept.intro')).toBeTruthy();
  });

  it('shows no intro about worktrees and branches when only notes were kept', () => {
    render(<BatchKeptDialog details={{ items: [], notes: ['task checkout released'] }} titleOf={() => undefined} onClose={() => {}} />);
    expect(screen.queryByText('disc.batchKept.intro')).toBeNull();
    expect(screen.queryAllByTestId('batch-kept-item')).toHaveLength(0);
    expect(screen.getByText('task checkout released')).toBeTruthy();
  });

  it('quotes the English detail of a reason code a newer server sent', () => {
    const newer = { code: 'kept_for_a_reason_from_later' } as unknown as BatchDeleteKeptReason;
    const detail = 'worktree kept at /repos/a: a reason from later';
    render(<BatchKeptDialog
      details={{ items: [{ kind: 'worktree', path: '/repos/a', branch: null, reason: newer, detail }], notes: [] }}
      titleOf={() => undefined}
      onClose={() => {}}
    />);
    const item = screen.getByTestId('batch-kept-item');
    expect(item.textContent).toContain('disc.batchKept.asReceived');
    expect(item.querySelector('q')?.textContent).toBe(detail);
  });

  it('shows a refusal exactly as the server sent it, with nothing kept', () => {
    const refusal = '«Fiche mug» cannot be deleted: the checkout of finished task execution e-1 (KT-3) cannot be released yet'
      + '\nBefore this refusal, these checkouts were released: the orphaned worker checkout /repos/w-1 («Fiche mug»).';
    render(<BatchKeptDialog details={{ items: [], notes: [], refusal }} titleOf={() => undefined} onClose={() => {}} />);
    expect(screen.getByRole('dialog', { name: 'disc.batchRefused.title' })).toBeTruthy();
    expect(screen.getByTestId('batch-refusal-text').textContent).toBe(refusal);
    expect(screen.getByRole('button', { name: /disc\.batchRefused\.copy/ })).toBeTruthy();
    expect(screen.queryByText('disc.batchKept.intro')).toBeNull();
    expect(screen.queryAllByTestId('batch-kept-item')).toHaveLength(0);
  });

  it('names the discussion\'s own branch when its worktree was on another one', () => {
    render(<BatchKeptDialog
      details={{
        items: [{
          kind: 'branch', path: null, branch: 'feature/by-hand',
          reason: { code: 'not_the_discussion_branch', expected: 'kronn/fix-1a2b3c4d' },
          detail: 'branch kept: feature/by-hand (not the discussion branch kronn/fix-1a2b3c4d)',
        }],
        notes: [],
      }}
      titleOf={() => undefined}
      onClose={() => {}}
    />);
    const item = screen.getByTestId('batch-kept-item');
    expect(item.textContent).toContain('disc.batchKept.reason.otherBranch');
    expect(item.textContent).toContain('disc.batchKept.expected');
    expect(within(item).getByText('kronn/fix-1a2b3c4d')).toBeTruthy();
    expect(item.querySelector('q')).toBeNull();
  });
});
