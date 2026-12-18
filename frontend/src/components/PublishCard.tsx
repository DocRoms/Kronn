import { useCallback, useEffect, useState } from 'react';
import { GitPullRequest, Loader2 } from 'lucide-react';
import { discussions } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import { isStrongDeclined } from '../lib/strongConfirm';
import type { PublicationRepository, PublishResult, RoomPublication } from '../types/generated';
import { ThreadCard } from './ui/ThreadCard';
import './PublishCard.css';

interface Props {
  discussionId: string;
  /** The integrated state this card was posted for (its message id's end). */
  cardFingerprint: string;
}

const keyOf = (repository: { project_id: string; branch: string }) =>
  `${repository.project_id}\u0000${repository.branch}`;

const PROBLEMS = new Set([
  'unplaced', 'project_missing', 'branch_missing', 'no_default_branch',
  'default_branch', 'nothing_ahead', 'branch_moved', 'no_origin', 'worker_live', 'not_listed',
  'unsupported_forge', 'push_refused', 'push_failed', 'forge_cli_missing', 'forge_refused',
  'forge_failed', 'stopped', 'tip_changed',
]);

/** KT-2353 — « Publier N PR »: the branches the room's workers integrated, one
 *  per repository. The human keeps some, then Kronn pushes each, at the commit
 *  read here, and opens its request; the call asks for the strong confirmation
 *  like any protected one. A card posted for an older state only says so. */
export function PublishCard({ discussionId, cardFingerprint }: Props) {
  const { t, tp } = useT();
  const [publication, setPublication] = useState<RoomPublication | null>(null);
  const [error, setError] = useState('');
  const [kept, setKept] = useState<Set<string>>(new Set());
  const [draft, setDraft] = useState(false);
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<PublishResult[] | null>(null);

  const load = useCallback((isCancelled: () => boolean = () => false) => {
    discussions.publication(discussionId)
      .then(next => {
        if (isCancelled()) return;
        setPublication(next);
        setError('');
        // A repository already published at its tip starts unticked.
        setKept(new Set(next.repositories
          .filter(repository => !repository.problem && !repository.published)
          .map(keyOf)));
      })
      .catch(cause => { if (!isCancelled()) setError(userError(cause)); });
  }, [discussionId]);

  useEffect(() => {
    let cancelled = false;
    load(() => cancelled);
    return () => { cancelled = true; };
  }, [load]);

  const superseded = publication !== null && publication.fingerprint !== cardFingerprint;
  const repositories = superseded ? [] : publication?.repositories ?? [];
  // After a reload, what was published reads from the room's publication alone.
  const allPublished = !results && repositories.length > 0
    && repositories.every(repository => !repository.problem && repository.published);
  const chosen = repositories.filter(repository => !repository.problem && repository.tip && kept.has(keyOf(repository)));
  const toggle = (repository: PublicationRepository) => setKept(current => {
    const next = new Set(current);
    const key = keyOf(repository);
    if (next.has(key)) next.delete(key); else next.add(key);
    return next;
  });

  const publish = () => {
    if (chosen.length === 0 || busy) return;
    setBusy(true);
    setError('');
    discussions.publish(discussionId, {
      repositories: chosen.map(({ project_id, branch, tip }) => ({ project_id, branch, tip: tip ?? '' })),
      draft,
    })
      .then(setResults)
      // KT-2332: a closed code dialog publishes nothing and reports nothing.
      .catch(cause => { if (!isStrongDeclined(cause)) setError(userError(cause)); })
      .finally(() => setBusy(false));
  };
  const retry = () => {
    setResults(null);
    load();
  };

  // A code only: a tool's own text never reaches the card.
  const problem = (code: string) => PROBLEMS.has(code) ? t(`publish.problem.${code}`) : null;
  const unpublished = results?.filter(result => result.outcome === 'refused' || result.outcome === 'failed').length ?? 0;
  // Publishable repositories the human left out of this round.
  const leftOut = results
    ? repositories.filter(repository => !repository.problem && !repository.published
      && !results.some(result => keyOf(result) === keyOf(repository))).length
    : 0;
  // Pushed where Kronn cannot open the request: the human still has to.
  const pushedOnly = results?.filter(result => result.outcome === 'pushed_only').length
    ?? (allPublished ? repositories.filter(repository => !repository.request_url).length : 0);
  const opened = results?.filter(result => result.request_url?.startsWith('https://')).length
    ?? (allPublished ? repositories.filter(repository => repository.request_url).length : 0);
  const resultState = !results ? (allPublished ? (pushedOnly > 0 ? 'pushed' : 'done') : undefined)
    : unpublished === 0 ? (pushedOnly > 0 ? 'pushed' : 'done')
      : unpublished === results.length ? 'failed' : 'partial';
  return (
    <ThreadCard
      kind="publish"
      className="publish-card"
      icon={<GitPullRequest />}
      title={superseded ? t('publish.supersededTitle') : results || chosen.length ? tp('publish.title', results?.length ?? chosen.length) : t('publish.heading')}
      state={superseded ? 'resolved'
        // Something left to publish keeps the card open, its retry in reach.
        : resultState ? (resultState === 'done' && leftOut === 0 ? 'resolved' : 'pending')
          : repositories.length ? 'pending' : undefined}
      stateLabel={superseded ? t('publish.state.superseded') : resultState ? t(`publish.state.${resultState}`) : undefined}
      summary={superseded ? t('publish.superseded')
        : resultState ? [
          opened > 0 || pushedOnly === 0 ? tp('publish.summary', opened) : null,
          pushedOnly > 0 ? tp('publish.summaryPushed', pushedOnly) : null,
        ].filter(Boolean).join(' · ') : undefined}
      footerNote={error ? <small className="publish-card__error" role="alert">{error}</small> : undefined}
      primary={superseded ? undefined
        : results ? (unpublished > 0 ? { label: t('publish.retry'), onClick: retry, testId: 'publish-card-retry' }
          : leftOut > 0 ? { label: t('publish.more'), onClick: retry, testId: 'publish-card-more' } : undefined)
          : repositories.length && (!allPublished || chosen.length > 0) ? {
            label: t('publish.action'),
            onClick: publish,
            disabled: chosen.length === 0,
            busy,
            testId: 'publish-card-submit',
          } : undefined}
      testId="publish-card"
    >
      {!publication && !error ? (
        <span className="publish-card__loading"><Loader2 size={12} className="spin" /> {t('common.loading')}</span>
      ) : superseded ? (
        <p className="publish-card__empty">{t('publish.superseded')}</p>
      ) : results ? (
        <ul className="publish-card__list">
          {results.map(result => (
            <li key={keyOf(result)} className="publish-card__result" data-outcome={result.outcome}>
              <span className="publish-card__name">{result.project_name || t('publish.noRepository')}</span>
              <code className="publish-card__branch">{result.branch}</code>
              <span className="publish-card__outcome">{t(`publish.outcome.${result.outcome}`)}</span>
              {result.request_url?.startsWith('https://') ? (
                <a className="publish-card__link" href={result.request_url} target="_blank" rel="noreferrer">
                  {result.request_url}
                </a>
              ) : result.outcome === 'opened' || result.outcome === 'already_open' ? null : (
                <small className="publish-card__detail">{problem(result.detail)}</small>
              )}
            </li>
          ))}
        </ul>
      ) : repositories.length === 0 ? (
        <p className="publish-card__empty">{t('publish.none')}</p>
      ) : (
        <>
          <p className="publish-card__intro">{t('publish.intro')}</p>
          <ul className="publish-card__list">
            {repositories.map(repository => {
              const key = keyOf(repository);
              const blocked = Boolean(repository.problem);
              return (
                <li key={key} className="publish-card__repository" data-blocked={blocked || undefined}>
                  <label className="publish-card__choice">
                    <input
                      type="checkbox"
                      checked={!blocked && kept.has(key)}
                      disabled={blocked || busy}
                      onChange={() => toggle(repository)}
                    />
                    <span className="publish-card__name">{repository.project_name || t('publish.noRepository')}</span>
                    <code className="publish-card__branch">
                      {repository.base ? t('publish.branchInto', repository.branch, repository.base) : repository.branch}
                    </code>
                  </label>
                  <span className="publish-card__facts">
                    {tp('publish.commits', repository.commits_ahead)}
                    {' · '}
                    {tp('publish.files', repository.files_changed)}
                    <span className="publish-card__plus"> +{repository.insertions}</span>
                    <span className="publish-card__minus"> −{repository.deletions}</span>
                    {repository.request_url?.startsWith('https://') ? (
                      <>
                        {' · '}{t('publish.existing')}{' '}
                        <a className="publish-card__link" href={repository.request_url} target="_blank" rel="noreferrer">
                          {repository.request_number
                            ? `${repository.provider === 'gitlab' ? '!' : '#'}${repository.request_number}`
                            : repository.request_url}
                        </a>
                      </>
                    ) : null}
                    {repository.provider === 'other' && !repository.problem
                      ? <> · {t(repository.published ? 'publish.otherForgePushed' : 'publish.otherForge')}</> : null}
                  </span>
                  {repository.tasks.length ? (
                    <small className="publish-card__tasks">
                      {repository.tasks.map(task => `${task.reference} ${task.title}`).join(' · ')}
                    </small>
                  ) : null}
                  {repository.problem ? <small className="publish-card__problem">{problem(repository.problem)}</small> : null}
                </li>
              );
            })}
          </ul>
          <label className="publish-card__draft">
            <input type="checkbox" checked={draft} disabled={busy} onChange={() => setDraft(value => !value)} />
            {t('publish.draft')}
          </label>
        </>
      )}
    </ThreadCard>
  );
}
