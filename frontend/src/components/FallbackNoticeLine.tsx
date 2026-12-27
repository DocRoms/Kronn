import { ArrowRight, Shuffle } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { hopStopText, noticeFromHop, type FallbackNotice } from '../lib/fallbackNotice';
import type { WorkflowAgentFallback } from '../types/generated';
import { TransportBadge } from './settings/FallbackRow';
import './settings/AgentFallbackControl.css';

/** « Codex · gpt-5.6-sol → Claude Code · sonnet [CLI] · quota exhausted · until 14:00 UTC »:
 *  the turn or the step moved on to a fallback — from which agent/model, why,
 *  until when, and to which agent/model over which transport. */
export function FallbackNoticeLine({ notice }: { notice: FallbackNotice }) {
  const { t } = useT();
  return (
    <div className="fb-notice" role="note" data-testid="fallback-notice">
      <Shuffle size={11} aria-hidden="true" />
      <span className="fb-notice-from">{notice.fromAgent} <small>· {notice.fromModel}</small></span>
      <ArrowRight size={11} aria-hidden="true" />
      <span className="fb-notice-to">{notice.toAgent} <small>· {notice.toModel}</small></span>
      {notice.toTransport && <TransportBadge transport={notice.toTransport} />}
      <span className="fb-notice-why">
        · {notice.reason}
        {notice.until ? ` · ${t('fallback.noticeUntil', notice.until)}` : ''}
      </span>
    </div>
  );
}

/**
 * KT-2124 — the hops a step result records: the configured agent, the one
 * that served the step, why, and until when. A hop nothing took over from
 * says so; a configured agent that never launched (its cooldown was running)
 * says that too.
 */
export function StepFallbackHops({ hops, served }: { hops: readonly WorkflowAgentFallback[]; served?: string | null | undefined }) {
  const { t } = useT();
  if (hops.length === 0) return null;
  return (
    <div className="fb-notices" data-testid="fallback-hops">
      {hops.map((hop, at) => {
        const notice = noticeFromHop(hop, t, served);
        return notice ? (
          <div key={at} className="fb-notice-hop">
            <FallbackNoticeLine notice={notice} />
            {hop.skipped && <small className="fb-notice-skipped">{t('fallback.noticeSkipped')}</small>}
          </div>
        ) : (
          <div key={at} className="fb-notice" role="note" data-testid="fallback-stopped">
            <Shuffle size={11} aria-hidden="true" />
            <span className="fb-notice-why">{hopStopText(hop, t)}</span>
          </div>
        );
      })}
    </div>
  );
}
