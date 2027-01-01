import { describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent, within } from '@testing-library/react';
import { RepositoryBundleTable } from '../RepositoryBundleTable';
import type { RepositoryBundle } from '../../types/generated';

const nightly: RepositoryBundle = {
  path: 'automations/nightly/nightly.kronn-workflow.json',
  slug: 'nightly',
  kind: 'workflow',
  name: 'Nightly',
  status: 'conflict',
  repository_fingerprint: 'sha:1',
  uncommitted: false,
  target_id: 'wf-1',
};

const table = (bundle: RepositoryBundle, onUpdate = vi.fn()) => (
  <RepositoryBundleTable bundles={[bundle]} busyPath={null} onImport={vi.fn()} onOpenCopy={vi.fn()} onUpdate={onUpdate} />
);
const overwrite = () => within(screen.getByTestId('repository-bundles')).queryByRole('button', { name: /bundles\.overwrite$/ });

describe('RepositoryBundleTable — the overwrite confirmation', () => {
  it('belongs to the conflict it was asked for, not to the row that replaces it', () => {
    const onUpdate = vi.fn();
    const { rerender } = render(table(nightly, onUpdate));
    fireEvent.click(screen.getByRole('button', { name: /bundles\.updateNamed/ }));
    expect(overwrite()).toBeInTheDocument();

    // The copy was updated elsewhere; the repository moved again.
    rerender(table({ ...nightly, status: 'repository_newer' }, onUpdate));
    expect(overwrite()).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /bundles\.updateNamed/ }));
    expect(onUpdate).toHaveBeenLastCalledWith(expect.objectContaining({ status: 'repository_newer' }), 'if_unchanged');

    // The same copy in conflict again: still the question that was asked.
    rerender(table(nightly, onUpdate));
    expect(overwrite()).toBeInTheDocument();
    // The repository moved again while the question was open: ask again.
    rerender(table({ ...nightly, repository_fingerprint: 'sha:2' }, onUpdate));
    expect(overwrite()).not.toBeInTheDocument();
    rerender(table(nightly, onUpdate));
    // Another project's copy at the same path.
    rerender(table({ ...nightly, target_id: 'wf-2' }, onUpdate));
    expect(overwrite()).not.toBeInTheDocument();
    expect(onUpdate).not.toHaveBeenCalledWith(expect.anything(), 'overwrite');
  });

  it('updates an Artifact as it does a workflow (#953)', () => {
    const onUpdate = vi.fn();
    render(table({ ...nightly, kind: 'artifact', status: 'repository_newer' }, onUpdate));
    fireEvent.click(screen.getByRole('button', { name: /bundles\.updateNamed/ }));
    expect(onUpdate).toHaveBeenCalledWith(expect.objectContaining({ kind: 'artifact' }), 'if_unchanged');
  });
});
