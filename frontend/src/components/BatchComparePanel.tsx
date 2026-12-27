import { ArrowLeft, ArrowRight, BarChart3, Clock3, ExternalLink, Hash, Loader2, RefreshCw, Scale, X } from 'lucide-react';
import { newTabClickProps } from '../lib/newTabNavigation';
import { discussionPath } from '../lib/routes';
import { useMemo, useState } from 'react';
import { MarkdownContent } from './MessageBubble';
import { AGENT_LABELS, agentTextColor } from '../lib/constants';
import type { AgentType, Discussion, ModelTiersConfig } from '../types/generated';
import { BatchCompareDetailsPanel } from './BatchCompareDetailsPanel';
import type { ExternalApiConnectionView } from '../lib/api';
import { externalConnectionForDiscussion } from '../lib/externalAgentIdentity';
import { useT } from '../lib/I18nContext';
import { AgentIdentity } from './ui/AgentIdentity';
import { agentIdentityText, type AgentIdentityModel } from './ui/agentIdentityKinds';
import './BatchComparePanel.css';
import { usePlural } from './settings/usePlural';

interface BatchComparePanelProps {
  runId: string;
  label: string;
  discussions: Discussion[];
  loading: boolean;
  error: string | null;
  modelTiers?: ModelTiersConfig | null;
  availableAgents: AgentType[];
  externalConnections?: ExternalApiConnectionView[];
  runningIds: ReadonlySet<string>;
  onRefresh: () => void;
  onOpenDiscussion: (discussionId: string) => void;
  onClose: () => void;
  t: (key: string, ...args: (string | number)[]) => string;
}

function lastAgentAnswer(discussion: Discussion) {
  for (let index = discussion.messages.length - 1; index >= 0; index -= 1) {
    const message = discussion.messages[index];
    if (message.role === 'Agent') return message;
  }
  return null;
}

function lastSystemCause(discussion: Discussion) {
  for (let index = discussion.messages.length - 1; index >= 0; index -= 1) {
    const message = discussion.messages[index];
    if (message.role === 'System' && message.content.trim()) return message.content.trim();
  }
  return null;
}

// Bounded to strictly before `before` (typically the compared answer) so a
// later System/recovered-partial record can never masquerade as a model that
// was already known when that answer was produced. Unbounded (`before` is
// null, e.g. no answer at all) scans every message, since there is then no
// answer to protect from future contamination.
function lastRecordedModel(discussion: Discussion, before?: Discussion['messages'][number] | null) {
  const messages = discussion.messages;
  const boundIndex = before ? messages.indexOf(before) : messages.length;
  const start = (boundIndex < 0 ? messages.length : boundIndex) - 1;
  for (let index = start; index >= 0; index -= 1) {
    const model = messages[index].model?.trim();
    if (model) return model;
  }
  return null;
}

function normalizeModelId(value: string | null | undefined) {
  const trimmed = value?.trim();
  return trimmed ? trimmed : null;
}

function compareAgentLabel(
  discussion: Discussion,
  externalConnections: ExternalApiConnectionView[],
) {
  const connection = externalConnectionForDiscussion(discussion, externalConnections);
  if (connection) return connection.display_name;
  if (discussion.agent !== 'Custom') return AGENT_LABELS[discussion.agent] ?? discussion.agent;
  // Rolling compatibility for comparison children created before connection
  // identity was persisted in message_targets.
  // Compare child titles are generated as "QP · connection · tier". Reading
  // from the right keeps QP names containing the same separator harmless.
  const segments = discussion.title.split(' · ');
  return segments.length >= 3 ? segments.at(-2) || discussion.agent : discussion.agent;
}

function formatDuration(durationMs?: number | null) {
  if (durationMs == null) return null;
  const seconds = Math.max(0, durationMs / 1000);
  if (seconds < 60) return `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)} s`;
  const minutes = Math.floor(seconds / 60);
  return `${minutes} min ${Math.round(seconds % 60)} s`;
}

function reconcileColumnOrder(previous: string[], discussions: Discussion[]) {
  const incomingIds = discussions.map(discussion => discussion.id);
  const incoming = new Set(incomingIds);
  return [
    ...previous.filter(id => incoming.has(id)),
    ...incomingIds.filter(id => !previous.includes(id)),
  ];
}

/** Dedicated comparison workspace: the batch remains the durable parent, while
 * every child discussion stays independently inspectable and resumable. */
export function BatchComparePanel({
  runId,
  label,
  discussions,
  loading,
  error,
  modelTiers,
  availableAgents,
  externalConnections = [],
  runningIds,
  onRefresh,
  onOpenDiscussion,
  onClose,
  t,
}: BatchComparePanelProps) {
  const tp = usePlural(t);
  // AgentIdentity's own words (the unknown model state) come from the locale.
  const { t: tUi, locale } = useT();
  const [columnOrder, setColumnOrder] = useState<string[]>([]);
  const [showDetails, setShowDetails] = useState(false);

  // A refresh replaces the Discussion objects. Reconcile during render instead
  // of mirroring props through an effect: the stored state contains only the
  // user's moves, while vanished/new children are a pure projection.
  const orderedIds = useMemo(
    () => reconcileColumnOrder(columnOrder, discussions),
    [columnOrder, discussions],
  );

  const orderedDiscussions = useMemo(() => {
    const byId = new Map(discussions.map(discussion => [discussion.id, discussion]));
    return orderedIds.map(id => byId.get(id)).filter((discussion): discussion is Discussion => discussion != null);
  }, [orderedIds, discussions]);

  const moveColumn = (discussionId: string, offset: -1 | 1) => {
    setColumnOrder(previous => {
      const base = reconcileColumnOrder(previous, discussions);
      const from = base.indexOf(discussionId);
      const to = from + offset;
      if (from < 0 || to < 0 || to >= base.length) return base;
      const next = [...base];
      [next[from], next[to]] = [next[to], next[from]];
      return next;
    });
  };

  return (
    <section className="disc-compare-workspace" aria-labelledby="disc-compare-title">
      <header className="disc-compare-header">
        <div className="disc-compare-heading">
          <span className="disc-compare-icon" aria-hidden="true"><Scale size={18} /></span>
          <div>
            <h2 id="disc-compare-title">{t('disc.compare.title')}</h2>
            <p>{label} · {tp('disc.compare.count', discussions.length)}</p>
          </div>
        </div>
        <div className="disc-compare-header-actions">
          <button
            type="button"
            className="btn btn-sm btn-ghost"
            onClick={() => setShowDetails(value => !value)}
            aria-expanded={showDetails}
          >
            <BarChart3 size={14} />
            {t('disc.compare.details')}
          </button>
          <button type="button" className="btn btn-sm btn-ghost" onClick={onRefresh} disabled={loading}>
            <RefreshCw size={14} className={loading ? 'spin' : undefined} />
            {t('disc.compare.refresh')}
          </button>
          <button type="button" className="btn btn-ghost btn-icon" onClick={onClose} aria-label={t('common.close')}>
            <X size={17} />
          </button>
        </div>
      </header>

      {error && <div className="disc-compare-state" data-kind="error">{t('disc.compare.error', error)}</div>}
      {loading && discussions.length === 0 && (
        <div className="disc-compare-state"><Loader2 size={17} className="spin" />{t('disc.compare.loading')}</div>
      )}

      {orderedDiscussions.length > 0 && (
        <div className="disc-compare-columns" data-layout={orderedDiscussions.length === 2 ? 'split' : 'scroll'}>
          {orderedDiscussions.map((discussion, index) => {
            const answer = lastAgentAnswer(discussion);
            const terminalCause = !answer ? lastSystemCause(discussion) : null;
            // A durable System failure wins over a stale optimistic spinner.
            // Batch children do not own an SSE stream, so the local sending map
            // can briefly lag behind the backend settlement event.
            const running = !terminalCause
              && (runningIds.has(discussion.id) || discussion.awaiting_agent);
            const failureCause = !answer && !running ? terminalCause : null;
            const tier = discussion.tier ?? 'default';
            // Three distinct provenances, never conflated: the answer's own
            // attested model, an earlier message's recorded model (kept for
            // reference, bounded to strictly before the answer, but not proof
            // of what produced THIS answer), and a genuine unknown.
            // `discussion.model` is a forward override for the NEXT run — it
            // can be edited at any time and must never be shown as if it were
            // the model that produced a past answer.
            const attestedModel = normalizeModelId(answer?.model);
            const recordedModel = attestedModel ?? lastRecordedModel(discussion, answer);
            // KT-1936 — no recorded model: the « default model » state of
            // AgentIdentity, with the « unknown » provenance note below it.
            const model: AgentIdentityModel = recordedModel ? { kind: 'id', id: recordedModel } : { kind: 'providerDefault' };
            const agentLabel = compareAgentLabel(discussion, externalConnections);
            const duration = formatDuration(answer?.duration_ms);
            const tokens = answer?.tokens_used != null && answer.tokens_used > 0
              ? answer.tokens_used.toLocaleString(locale)
              : null;
            return (
              <article key={discussion.id} className="disc-compare-column" data-running={running}>
                <header className="disc-compare-column-head">
                  {/* KT-1936 — the agent, its model and its mode, one component. */}
                  <div className="disc-compare-target-name" title={agentIdentityText({ name: agentLabel, model }, tUi)}>
                    <span className="disc-compare-index">{index + 1}</span>
                    <AgentIdentity
                      name={agentLabel}
                      color={agentTextColor(discussion.agent)}
                      model={model}
                      tier={tier}
                      tierLabel={t(`disc.tier.${tier}`)}
                    />
                  </div>
                  <div className="disc-compare-reorder">
                    <button
                      type="button"
                      className="btn btn-xs btn-ghost btn-icon"
                      onClick={() => moveColumn(discussion.id, -1)}
                      disabled={index === 0}
                      aria-label={t('disc.compare.moveLeft', agentLabel)}
                      title={t('disc.compare.moveLeft', agentLabel)}
                    >
                      <ArrowLeft size={13} />
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs btn-ghost btn-icon"
                      onClick={() => moveColumn(discussion.id, 1)}
                      disabled={index === orderedDiscussions.length - 1}
                      aria-label={t('disc.compare.moveRight', agentLabel)}
                      title={t('disc.compare.moveRight', agentLabel)}
                    >
                      <ArrowRight size={13} />
                    </button>
                  </div>
                  {(attestedModel == null) && (
                    <span className="disc-compare-card-model">
                      {recordedModel != null && <small>{t('disc.compare.modelRecorded')}</small>}
                      {recordedModel == null && <small>{t('disc.compare.modelUnknown')}</small>}
                    </span>
                  )}
                  <div className="disc-compare-metrics">
                    <span title={duration == null ? t('disc.compare.metricUnavailable') : undefined}>
                      <Clock3 size={12} />
                      <strong>{duration ?? '—'}</strong>
                      <small>{t('disc.compare.duration')}</small>
                    </span>
                    <span title={tokens == null ? t('disc.compare.metricUnavailable') : undefined}>
                      <Hash size={12} />
                      <strong>{tokens ?? '—'}</strong>
                      <small>{t('disc.compare.tokens')}</small>
                    </span>
                  </div>
                  <div className="disc-compare-run-meta">
                    <span data-status={running ? 'running' : answer ? 'done' : 'waiting'}>
                      {running ? t('disc.compare.running') : answer ? t('disc.compare.done') : t('disc.compare.waiting')}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="btn btn-xs btn-ghost disc-compare-open"
                    {...newTabClickProps(discussionPath(discussion.id))}
                    onClick={() => onOpenDiscussion(discussion.id)}
                  >
                    <ExternalLink size={13} /> {t('disc.compare.openDiscussion')}
                  </button>
                </header>
                <div className="disc-compare-answer">
                  {answer ? (
                    <MarkdownContent content={answer.content} discussionId={discussion.id} sourceMessageId={answer.id} />
                  ) : running ? (
                    <div className="disc-compare-wait"><Loader2 size={16} className="spin" />{t('disc.compare.generating')}</div>
                  ) : failureCause ? (
                    <div className="disc-compare-failure" role="alert">
                      <strong>{t('disc.compare.failureReason')}</strong>
                      <p>{failureCause}</p>
                    </div>
                  ) : (
                    <div className="disc-compare-wait">{t('disc.compare.noAnswer')}</div>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      )}
      {showDetails && (
        <BatchCompareDetailsPanel
          runId={runId}
          discussions={discussions}
          availableAgents={availableAgents}
          externalConnections={externalConnections}
          {...(modelTiers === undefined ? {} : { modelTiers })}
          onOpenDiscussion={onOpenDiscussion}
          onClose={() => setShowDetails(false)}
          t={t}
        />
      )}
    </section>
  );
}
