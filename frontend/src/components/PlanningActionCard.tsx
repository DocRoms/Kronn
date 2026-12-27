import { useEffect, useState } from 'react';
import { ListPlus, Loader2, Target } from 'lucide-react';
import { planning } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { userError } from '../lib/userError';
import type { PlanningProposal as ParsedPlanningProposal } from '../lib/planningProposal';
import type { PlanningProposal } from '../types/generated';
import { PlanningProposalReview } from './PlanningProposalReview';
import { ThreadCard } from './ui/ThreadCard';

interface Props {
  proposal: ParsedPlanningProposal;
  discussionId: string;
  sourceMessageId?: string | undefined;
  fenceIndex?: number | undefined;
}

export function PlanningActionCard({
  proposal,
  discussionId,
  sourceMessageId,
  fenceIndex,
}: Props) {
  const { t, tp } = useT();
  const proposalId = proposal.action !== 'open' && sourceMessageId && fenceIndex !== undefined
    ? `proposal:${sourceMessageId}:${fenceIndex}`
    : null;
  const [result, setResult] = useState<{
    proposalId: string | null;
    durable: PlanningProposal | null;
    error: string;
  }>({ proposalId: null, durable: null, error: '' });
  const durable = result.proposalId === proposalId ? result.durable : null;
  const error = result.proposalId === proposalId ? result.error : '';
  const loading = Boolean(proposalId && result.proposalId !== proposalId);

  // What the proposal does; the task it names is the item below, said once.
  const title = proposal.action === 'create' || proposal.action === 'create_many'
    ? tp('planning.proposalCreate', proposal.action === 'create' ? 1 : proposal.tasks.length)
      : proposal.action === 'open'
        ? t('planning.proposalOpen')
        : t('planning.proposalUpdate', proposal.task_id);

  useEffect(() => {
    if (!proposalId) return;
    let cancelled = false;
    const load = () => {
      planning.proposal(proposalId)
        .then(next => {
          if (!cancelled) {
            setResult({ proposalId, durable: next, error: '' });
          }
        })
        .catch(cause => {
          if (!cancelled) {
            setResult({ proposalId, durable: null, error: userError(cause) });
          }
        });
    };
    const refresh = (event: Event) => {
      const changedDiscussionId = (
        event as CustomEvent<{ discussionId?: string }>
      ).detail?.discussionId;
      if (changedDiscussionId === discussionId) load();
    };
    load();
    window.addEventListener('kronn:plan-proposals-changed', refresh);
    return () => {
      cancelled = true;
      window.removeEventListener('kronn:plan-proposals-changed', refresh);
    };
  }, [discussionId, proposalId]);

  const open = () => {
    window.dispatchEvent(new CustomEvent('kronn:open-discussion-plan', {
      detail: { discussionId },
    }));
  };

  const aggregate = durable?.aggregate_state;
  return (
    <ThreadCard
      kind="plan-proposal"
      className="planning-proposal"
      detail={aggregate ?? (error ? 'error' : proposal.action === 'open' ? 'open' : 'loading')}
      icon={proposal.action === 'open' ? <Target /> : <ListPlus />}
      title={title}
      state={aggregate === 'applied' ? 'resolved'
        : aggregate === 'dismissed' ? 'refused'
        : aggregate ? 'pending'
        : undefined}
      stateLabel={aggregate && t(`planning.proposalState.${aggregate}`)}
      meta={durable?.project_name && (
        <span className="planning-proposal-project">{t('planning.proposalProject', durable.project_name)}</span>
      )}
      summary={durable && (aggregate === 'applied' || aggregate === 'dismissed')
        ? t('planning.proposalDecided', tp('planning.proposalDecided.n0', durable.items.filter(item => item.state === 'accepted').length), tp('planning.proposalDecided.n1', durable.items.filter(item => item.state === 'rejected').length))
        : undefined}
      primary={proposal.action === 'open' ? { label: t('planning.proposalOpen'), onClick: open } : undefined}
    >
      {proposal.action === 'open' ? null : loading ? (
        <span className="planning-proposal-loading">
          <Loader2 size={12} className="spin" /> {t('common.loading')}
        </span>
      ) : durable ? (
        <PlanningProposalReview
          proposal={durable}
          discussionId={discussionId}
          compact
          onChanged={next => setResult({ proposalId: next.id, durable: next, error: '' })}
        />
      ) : (
        <small className="planning-proposal-error">{error || t('planning.proposalUnavailable')}</small>
      )}
    </ThreadCard>
  );
}
