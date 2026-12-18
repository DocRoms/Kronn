import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

const mocks = vi.hoisted(() => ({
  publication: vi.fn(),
  publish: vi.fn(),
}));

vi.mock('../../lib/api', () => ({
  discussions: mocks,
}));

vi.mock('../../lib/I18nContext', () => ({
  useT: () => (<O extends { t: unknown }>(o: O) => ({ ...o, tp: (key: string, count: number, ...args: (string | number)[]) => (o.t as (key: string, ...args: unknown[]) => string)(key, count, ...args) }))({
    t: (key: string, ...args: (string | number)[]) =>
      args.length > 0 ? `${key}:${args.join('/')}` : key,
  }),
}));

import { PublishCard } from '../PublishCard';
import { dictionaries } from '../../lib/i18n/testing';
import { StrongConfirmDeclined } from '../../lib/strongConfirm';
import { ApiRequestError } from '../../lib/apiRequestError';

const repository = (project_id: string, branch: string, problem: string | null = null) => ({
  project_id,
  project_name: project_id,
  branch,
  base: 'main',
  commits_ahead: 2,
  files_changed: 1,
  insertions: 3,
  deletions: 1,
  provider: 'github',
  pushed: false,
  tip: `tip-${project_id}`,
  request_url: null,
  request_number: null,
  published: false,
  tasks: [{ reference: 'KT-1', title: 'Document the endpoint' }],
  problem,
});

describe('PublishCard', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('publishes the kept repositories only, never one with a problem', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [
        repository('docs-api', 'docs/doc-42'),
        repository('docs-sdk', 'docs/doc-42'),
        repository('docs-site', 'docs/doc-42', 'nothing_ahead'),
      ],
    });
    mocks.publish.mockResolvedValue([
      { project_id: 'docs-api', project_name: 'docs-api', branch: 'docs/doc-42', outcome: 'opened', request_url: 'https://github.com/o/docs-api/pull/7', detail: 'into main' },
    ]);
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    await screen.findByText('publish.problem.nothing_ahead');
    const boxes = screen.getAllByRole('checkbox');
    expect(boxes[2]).toBeDisabled();
    fireEvent.click(boxes[1]);
    fireEvent.click(screen.getByTestId('publish-card-submit'));
    await waitFor(() => expect(mocks.publish).toHaveBeenCalledWith('room', {
      repositories: [{ project_id: 'docs-api', branch: 'docs/doc-42', tip: 'tip-docs-api' }],
      draft: false,
    }));
    expect(await screen.findByText('https://github.com/o/docs-api/pull/7')).toBeInTheDocument();
  });

  it('sends one draft request for all three approved tips when the human selects draft', async () => {
    const projects = ['portal', 'sdk', 'site'];
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: projects.map(id => repository(id, 'docs/doc42')),
    });
    mocks.publish.mockResolvedValue(projects.map(id => ({
      project_id: id, project_name: id, branch: 'docs/doc42', outcome: 'opened',
      request_url: `https://github.com/o/${id}/pull/1`, detail: 'main',
    })));
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    const draft = await screen.findByRole('checkbox', { name: 'publish.draft' });
    fireEvent.click(draft);
    expect(draft).toBeChecked();
    fireEvent.click(screen.getByTestId('publish-card-submit'));
    await waitFor(() => expect(mocks.publish).toHaveBeenCalledWith('room', {
      draft: true,
      repositories: projects.map(id => ({ project_id: id, branch: 'docs/doc42', tip: `tip-${id}` })),
    }));
    expect(mocks.publish).toHaveBeenCalledTimes(1);
    for (const id of projects) {
      expect(await screen.findByText(`https://github.com/o/${id}/pull/1`)).toBeInTheDocument();
    }
  });

  it('explains a missing origin and leaves only the other project selected', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [
        { ...repository('sdk', 'docs/doc-42', 'no_origin'), provider: 'other' },
        repository('site', 'docs/doc-42'),
      ],
    });
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    expect(await screen.findByText('publish.problem.no_origin')).toBeInTheDocument();
    expect(screen.queryByText(/publish.otherForge/)).not.toBeInTheDocument();
    const [sdk, site] = screen.getAllByRole('checkbox');
    expect(sdk).toBeDisabled();
    expect(sdk).not.toBeChecked();
    expect(site).toBeChecked();
    expect(screen.getByTestId('publish-card-submit')).toBeEnabled();
  });

  it('says there is nothing to publish', async () => {
    mocks.publication.mockResolvedValue({ discussion_id: 'room', fingerprint: 'fp', repositories: [] });
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    expect(await screen.findByText('publish.none')).toBeInTheDocument();
    expect(screen.queryByTestId('publish-card-submit')).toBeNull();
  });

  it('only says so when a newer state replaced the card', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'newer',
      repositories: [repository('docs-api', 'docs/doc-42')],
    });
    render(<PublishCard discussionId="room" cardFingerprint="older" />);
    expect(await screen.findAllByText('publish.superseded')).not.toHaveLength(0);
    expect(screen.queryByRole('checkbox')).toBeNull();
    expect(screen.queryByTestId('publish-card-submit')).toBeNull();
  });

  it('closing the code dialog publishes nothing and shows no error (KT-2332)', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [repository('docs-api', 'docs/doc-42')],
    });
    mocks.publish.mockRejectedValue(new StrongConfirmDeclined(
      new ApiRequestError('code required', 'strong_confirmation_required'),
    ));
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    fireEvent.click(await screen.findByTestId('publish-card-submit'));
    await waitFor(() => expect(mocks.publish).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByTestId('publish-card-submit')).not.toBeDisabled());
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getAllByRole('checkbox')[0]).toBeChecked();
  });

  it('offers a retry after a refusal and never links a non-https address', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [repository('docs-api', 'docs/doc-42')],
    });
    mocks.publish.mockResolvedValue([
      { project_id: 'docs-api', project_name: 'docs-api', branch: 'docs/doc-42', outcome: 'refused', request_url: 'javascript:alert(1)', detail: 'branch_moved' },
    ]);
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    fireEvent.click(await screen.findByTestId('publish-card-submit'));
    expect(await screen.findByText('publish.problem.branch_moved')).toBeInTheDocument();
    expect(screen.queryByRole('link')).toBeNull();
    fireEvent.click(screen.getByTestId('publish-card-retry'));
    await waitFor(() => expect(mocks.publication).toHaveBeenCalledTimes(2));
  });

  it('leaves a published repository unticked and keeps the others in reach', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [
        { ...repository('docs-api', 'docs/doc-42'), request_url: 'https://github.com/o/docs-api/pull/7', published: true },
        repository('docs-sdk', 'docs/doc-42'),
        repository('docs-site', 'docs/doc-42'),
      ],
    });
    mocks.publish.mockResolvedValue([
      { project_id: 'docs-sdk', project_name: 'docs-sdk', branch: 'docs/doc-42', outcome: 'opened', request_url: 'https://github.com/o/docs-sdk/pull/8', detail: 'into main' },
    ]);
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    const boxes = await screen.findAllByRole('checkbox');
    expect(boxes[0]).not.toBeChecked();
    fireEvent.click(boxes[2]);
    fireEvent.click(screen.getByTestId('publish-card-submit'));
    await waitFor(() => expect(mocks.publish).toHaveBeenCalledWith('room', {
      repositories: [{ project_id: 'docs-sdk', branch: 'docs/doc-42', tip: 'tip-docs-sdk' }],
      draft: false,
    }));
    fireEvent.click(await screen.findByTestId('publish-card-more'));
    await waitFor(() => expect(mocks.publication).toHaveBeenCalledTimes(2));
  });

  it('is done once the rest is published, a repository published earlier included', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [
        { ...repository('docs-api', 'docs/doc-42'), request_url: 'https://github.com/o/docs-api/pull/7', published: true },
        repository('docs-sdk', 'docs/doc-42'),
      ],
    });
    mocks.publish.mockResolvedValue([
      { project_id: 'docs-sdk', project_name: 'docs-sdk', branch: 'docs/doc-42', outcome: 'opened', request_url: 'https://github.com/o/docs-sdk/pull/8', detail: 'into main' },
    ]);
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    fireEvent.click(await screen.findByTestId('publish-card-submit'));
    expect(await screen.findByText('publish.state.done')).toBeInTheDocument();
    expect(screen.queryByTestId('publish-card-more')).toBeNull();
  });

  it('says why a repository failed in words, never in the forge tool\'s own text', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [repository('docs-api', 'docs/doc-42'), repository('docs-sdk', 'docs/doc-42')],
    });
    mocks.publish.mockResolvedValue([
      { project_id: 'docs-api', project_name: 'docs-api', branch: 'docs/doc-42', outcome: 'failed', request_url: null, detail: 'forge_cli_missing' },
      { project_id: 'docs-sdk', project_name: 'docs-sdk', branch: 'docs/doc-42', outcome: 'failed', request_url: null, detail: 'Failed to run gh: No such file or directory (os error 2)' },
    ]);
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    fireEvent.click(await screen.findByTestId('publish-card-submit'));
    expect(await screen.findByText('publish.problem.forge_cli_missing')).toBeInTheDocument();
    expect(screen.queryByText(/Failed to run/)).toBeNull();
  });

  it('shows what was already published from the publication alone, as after a reload', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [
        {
          ...repository('docs-api', 'docs/doc-42'), pushed: true, published: true,
          request_url: 'https://github.com/o/docs-api/pull/7', request_number: 7,
        },
        { ...repository('docs-sdk', 'docs/doc-42'), provider: 'other', pushed: true, published: true },
      ],
    });
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    expect(await screen.findByRole('link', { name: '#7' })).toHaveAttribute('href', 'https://github.com/o/docs-api/pull/7');
    for (const box of screen.getAllByRole('checkbox', { name: /docs-/ })) expect(box).not.toBeChecked();
    expect(screen.getByText(/publish\.otherForgePushed/)).toBeInTheDocument();
    expect(screen.getByText('publish.state.pushed')).toBeInTheDocument();
    expect(screen.queryByTestId('publish-card-submit')).toBeNull();
    expect(mocks.publish).not.toHaveBeenCalled();
  });

  it('offers a repository again once its branch moved since its publication', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [{
        ...repository('docs-api', 'docs/doc-42'),
        request_url: 'https://github.com/o/docs-api/pull/7', request_number: 7,
      }],
    });
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    expect(await screen.findByRole('link', { name: '#7' })).toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: /docs-api/ })).toBeChecked();
    expect(screen.getByTestId('publish-card-submit')).toBeEnabled();
  });

  it('words every reason a repository was left unpublished, in each language, never its code or id', async () => {
    const codes = [
      'unplaced', 'project_missing', 'worker_live', 'branch_missing', 'no_default_branch', 'default_branch',
      'nothing_ahead', 'branch_moved', 'no_origin', 'not_listed', 'tip_changed', 'unsupported_forge',
      'push_refused', 'push_failed', 'forge_cli_missing', 'forge_refused', 'forge_failed', 'stopped',
    ];
    for (const [lang, dictionary] of Object.entries(dictionaries)) {
      for (const code of codes) expect(dictionary[`publish.problem.${code}`], `${lang} ${code}`).toBeTruthy();
    }
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [repository('docs-api', 'docs/doc-42')],
    });
    mocks.publish.mockResolvedValue(codes.map((code, index) => ({
      project_id: index === 0 ? '7c9e6679-7425-40de-944b-e07fc1f90ae7' : `repo-${index}`,
      project_name: index === 0 ? '' : `repo-${index}`,
      branch: 'docs/doc-42',
      outcome: code === 'unsupported_forge' ? 'pushed_only' : index > 11 ? 'failed' : 'refused',
      request_url: null,
      detail: code,
    })));
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    fireEvent.click(await screen.findByTestId('publish-card-submit'));
    for (const code of codes) expect(await screen.findByText(`publish.problem.${code}`)).toBeInTheDocument();
    expect(screen.getByText('publish.noRepository')).toBeInTheDocument();
    expect(screen.queryByText(/7c9e6679/)).toBeNull();
  });

  it('says the branches are pushed and their requests still to open where Kronn cannot open them', async () => {
    mocks.publication.mockResolvedValue({
      discussion_id: 'room',
      fingerprint: 'fp',
      repositories: [repository('docs-api', 'docs/doc-42')],
    });
    mocks.publish.mockResolvedValue([
      { project_id: 'docs-api', project_name: 'docs-api', branch: 'docs/doc-42', outcome: 'pushed_only', request_url: null, detail: 'unsupported_forge' },
    ]);
    render(<PublishCard discussionId="room" cardFingerprint="fp" />);
    fireEvent.click(await screen.findByTestId('publish-card-submit'));
    expect(await screen.findByText('publish.state.pushed')).toBeInTheDocument();
    expect(screen.getByText('publish.problem.unsupported_forge')).toBeInTheDocument();
    expect(screen.queryByText('publish.state.done')).toBeNull();
  });
});
