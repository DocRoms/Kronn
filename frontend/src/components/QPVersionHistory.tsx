/**
 * KT-1900 — a Quick Prompt's version history and per-version launch metrics
 * (0.8.5): the Versions panel of its detail, and the resource history of an
 * Artifact. Deltas only show when both versions have ≥ 3 launches.
 */
import { useEffect, useMemo, useRef, useState } from 'react';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useConfirm } from './ui/useConfirm';
import { useT } from '../lib/I18nContext';
import { localizedRefusal } from '../lib/userError';
import { quickPrompts as quickPromptsApi } from '../lib/api';
import type { QuickPromptVersion, QuickPromptVersionMetrics } from '../types/generated';
import { diffLines } from '../lib/qp-history-diff';
import { ChevronRight, ChevronDown, Trash2 } from 'lucide-react';
import { SidePanelHeaderSlot } from './SidePanelHeaderSlot';
import './VersionHistory.css';

interface Props {
  qpId: string;
  /** Bumped by the parent when the QP is updated; triggers a refetch. */
  refreshTrigger?: number;
  /** The number of versions, once read and after a deletion. */
  onCountChange?: (count: number) => void;
}

const EMPTY_QP_HISTORY: QuickPromptVersion[] = [];
const EMPTY_QP_METRICS: QuickPromptVersionMetrics[] = [];

interface HistoryLoadResult {
  key: string;
  history: QuickPromptVersion[];
  metrics: QuickPromptVersionMetrics[];
  error: unknown;
}

/** Pertinence-Δ noise floor. Below this many launches per side, the
 *  Δ% chip is hidden (renders "—" instead). */
const DELTA_MIN_LAUNCHES = 3;

function fmtDuration(ms: number | null | undefined): string {
  if (ms == null) return '—';
  if (ms < 1000) return `${ms}ms`;
  const s = ms / 1000;
  if (s < 60) return `${s.toFixed(1)}s`;
  const m = Math.floor(s / 60);
  const rs = Math.round(s - m * 60);
  return `${m}m${String(rs).padStart(2, '0')}`;
}

function fmtTokens(n: number | null | undefined): string {
  if (n == null) return '—';
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(1)}k`;
  return `${(n / 1_000_000).toFixed(2)}M`;
}

function fmtCost(usd: number | null | undefined): string {
  if (usd == null) return '—';
  if (usd < 0.01) return `<$0.01`;
  if (usd < 1) return `$${usd.toFixed(3)}`;
  return `$${usd.toFixed(2)}`;
}

function fmtDate(iso: string, locale: string): string {
  try {
    return new Date(iso).toLocaleString(locale, {
      day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit',
    });
  } catch {
    return iso;
  }
}

/** Compute % delta between current and previous. Returns `null` when
 *  either side has < DELTA_MIN_LAUNCHES OR previous is zero (division). */
function computeDelta(
  cur: number | null | undefined,
  prev: number | null | undefined,
  curLaunches: number,
  prevLaunches: number,
): number | null {
  if (cur == null || prev == null) return null;
  if (curLaunches < DELTA_MIN_LAUNCHES || prevLaunches < DELTA_MIN_LAUNCHES) return null;
  if (prev === 0) return null;
  return Math.round(((cur - prev) / prev) * 100);
}

export function QPVersionHistory({ qpId, refreshTrigger, onCountChange }: Props) {
  const { t, locale } = useT();
  const [historyLoad, setHistoryLoad] = useState<HistoryLoadResult | null>(null);
  const [actionError, setActionError] = useState<unknown>(null);
  const [expandedVersion, setExpandedVersion] = useState<number | null>(null);
  const [diffOpen, setDiffOpen] = useState<number | null>(null);
  const [deletingVersion, setDeletingVersion] = useState<number | null>(null);
  const { confirm, dialog: confirmDialog } = useConfirm();
  const requestKey = `${qpId}:${refreshTrigger ?? 0}`;
  const loadIsCurrent = historyLoad?.key === requestKey;
  const history = loadIsCurrent ? historyLoad.history : EMPTY_QP_HISTORY;
  const metrics = loadIsCurrent ? historyLoad.metrics : EMPTY_QP_METRICS;
  const loading = !loadIsCurrent;
  const error = actionError ?? (loadIsCurrent ? historyLoad.error : null);
  const countRef = useRef(onCountChange);
  useEffect(() => { countRef.current = onCountChange; });

  // The backend refuses the current version; after a deletion both lists are
  // read again so the Δ chips recompute against the new previous sibling.
  const handleDeleteVersion = useAsyncGuard(async (version_index: number) => {
    const ok = await confirm({
      title: t('qp.history.deleteConfirmTitle', version_index),
      message: t('qp.history.deleteConfirm', version_index),
      confirmLabel: t('qp.history.deleteAria', version_index),
    });
    if (!ok) return;
    setDeletingVersion(version_index);
    try {
      await quickPromptsApi.deleteVersion(qpId, version_index);
      const [hist, met] = await Promise.all([
        quickPromptsApi.history(qpId),
        quickPromptsApi.metrics(qpId),
      ]);
      setHistoryLoad({ key: requestKey, history: hist ?? [], metrics: met ?? [], error: null });
      countRef.current?.((hist ?? []).length);
      if (expandedVersion === version_index) setExpandedVersion(null);
      if (diffOpen === version_index) setDiffOpen(null);
    } catch (e) {
      setActionError(e);
    } finally {
      setDeletingVersion(null);
    }
  });

  useEffect(() => {
    let cancelled = false;
    const key = requestKey;
    (async () => {
      try {
        const [hist, met] = await Promise.all([
          quickPromptsApi.history(qpId),
          quickPromptsApi.metrics(qpId),
        ]);
        if (cancelled) return;
        setHistoryLoad({ key, history: hist ?? [], metrics: met ?? [], error: null });
        countRef.current?.((hist ?? []).length);
      } catch (e) {
        if (!cancelled) {
          setHistoryLoad({ key, history: [], metrics: [], error: e });
        }
      }
    })();
    return () => { cancelled = true; };
  }, [qpId, requestKey]);

  const metricsByVersion = useMemo(() => {
    const m = new Map<number, QuickPromptVersionMetrics>();
    for (const row of metrics) m.set(row.version_index, row);
    return m;
  }, [metrics]);

  return (
    <div className="qph-panel" data-testid="qp-history-panel">
      {/* In the side panel the count joins its one header; in a drawer the title holds it. */}
      <SidePanelHeaderSlot
        meta={loadIsCurrent ? <span data-testid="qp-history-count">{history.length}</span> : undefined}
        standalone={null}
      />
      {loading && <p>{t('common.loading')}</p>}
      {error != null && <p className="qph-error">{localizedRefusal(error, t)}</p>}

      {!loading && error == null && history.length === 0 && (
        <p className="qph-empty">{t('qp.history.empty')}</p>
      )}

      {history.length > 0 && (
        <div className="qph-versions">
          {history.map((v, idx) => {
            const expanded = expandedVersion === v.version_index;
            const isCurrent = idx === 0;
            const m = metricsByVersion.get(v.version_index);
            // Previous-version metrics for the Δ chip. Newest-
            // first ordering: idx+1 is the older sibling.
            const prev = history[idx + 1];
            const prevMetrics = prev ? metricsByVersion.get(prev.version_index) : undefined;
            const dTokens = m && prevMetrics
              ? computeDelta(m.avg_tokens, prevMetrics.avg_tokens, m.launches, prevMetrics.launches)
              : null;
            const dDur = m && prevMetrics
              ? computeDelta(m.avg_duration_ms, prevMetrics.avg_duration_ms, m.launches, prevMetrics.launches)
              : null;
            return (
              <div
                key={v.id}
                className="qph-version-card"
                data-active={expanded ? 'true' : 'false'}
                data-current={isCurrent ? 'true' : 'false'}
                data-testid={`qp-history-version-${v.version_index}`}
              >
                <div className="qph-version-card-header-row">
                  <button
                    type="button"
                    className="qph-version-card-header"
                    onClick={() => setExpandedVersion(expanded ? null : v.version_index)}
                    aria-expanded={expanded}
                  >
                    {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                    <span className="qph-version-tag">v{v.version_index}</span>
                    {isCurrent && (
                      <span className="qph-version-current-pill">{t('qp.history.current')}</span>
                    )}
                    <span className="qph-version-date">{fmtDate(v.created_at, locale)}</span>
                  </button>
                  {/* 0.8.5 — delete affordance, only on archived versions.
                      The current version is the anchor for the live QP
                      body so the backend refuses its deletion; we hide
                      the button entirely to avoid the failure path. */}
                  {!isCurrent && (
                    <button
                      type="button"
                      className="qph-version-delete"
                      data-testid={`qp-history-delete-${v.version_index}`}
                      onClick={(e) => { e.stopPropagation(); void handleDeleteVersion(v.version_index); }}
                      disabled={deletingVersion != null}
                      aria-label={t('qp.history.deleteAria', v.version_index)}
                      title={t('qp.history.deleteAria', v.version_index)}
                    >
                      <Trash2 size={11} />
                    </button>
                  )}
                </div>

                <div className="qph-version-meta">
                  <span className="qph-meta-chip" title={t('qp.history.launchesTooltip')}>
                    🚀 {m ? m.launches : 0}
                  </span>
                  <span className="qph-meta-chip" title={t('qp.history.avgTokensTooltip')}>
                    💬 {m ? fmtTokens(m.avg_tokens) : '—'}
                    {dTokens != null && (
                      <span className={`qph-delta ${dTokens < 0 ? 'qph-delta-good' : dTokens > 0 ? 'qph-delta-bad' : ''}`}>
                        ({dTokens > 0 ? '+' : ''}{dTokens}%)
                      </span>
                    )}
                  </span>
                  <span className="qph-meta-chip" title={t('qp.history.avgDurationTooltip')}>
                    ⏱ {m ? fmtDuration(m.avg_duration_ms) : '—'}
                    {dDur != null && (
                      <span className={`qph-delta ${dDur < 0 ? 'qph-delta-good' : dDur > 0 ? 'qph-delta-bad' : ''}`}>
                        ({dDur > 0 ? '+' : ''}{dDur}%)
                      </span>
                    )}
                  </span>
                  <span className="qph-meta-chip" title={t('qp.history.avgCostTooltip')}>
                    💰 {m ? fmtCost(m.avg_cost_usd) : '—'}
                  </span>
                </div>

                {expanded && (
                  <div className="qph-version-body">
                    {v.description && (
                      <p className="qph-version-description">{v.description}</p>
                    )}
                    <div className="qph-bindings-row">
                      {v.skill_ids && v.skill_ids.length > 0 && (
                        <span className="qph-binding-chip">⚡ {v.skill_ids.join(', ')}</span>
                      )}
                      {v.profile_ids && v.profile_ids.length > 0 && (
                        <span className="qph-binding-chip">👤 {v.profile_ids.join(', ')}</span>
                      )}
                      {v.directive_ids && v.directive_ids.length > 0 && (
                        <span className="qph-binding-chip">📝 {v.directive_ids.join(', ')}</span>
                      )}
                    </div>
                    <div className="qph-version-template-actions">
                      {prev && (
                        <button
                          type="button"
                          className="qph-diff-toggle"
                          data-testid={`qp-history-diff-toggle-${v.version_index}`}
                          onClick={() => setDiffOpen(diffOpen === v.version_index ? null : v.version_index)}
                        >
                          {diffOpen === v.version_index
                            ? t('qp.history.hideDiff')
                            : t('qp.history.showDiff', v.version_index - 1, v.version_index)}
                        </button>
                      )}
                    </div>
                    {diffOpen === v.version_index && prev ? (
                      <div className="qph-diff" data-testid={`qp-history-diff-${v.version_index}`}>
                        <div className="qph-diff-col qph-diff-col-prev">
                          <header>{t('qp.history.diffPrev', prev.version_index)}</header>
                          {diffLines(prev.prompt_template, v.prompt_template).map((row, i) => (
                            <div key={i} className={`qph-diff-line qph-diff-line-${row.kind}`}>
                              {row.prev || ' '}
                            </div>
                          ))}
                        </div>
                        <div className="qph-diff-col qph-diff-col-next">
                          <header>{t('qp.history.diffNext', v.version_index)}</header>
                          {diffLines(prev.prompt_template, v.prompt_template).map((row, i) => (
                            <div key={i} className={`qph-diff-line qph-diff-line-${row.kind}`}>
                              {row.next || ' '}
                            </div>
                          ))}
                        </div>
                      </div>
                    ) : (
                      <pre className="qph-template-preview">{v.prompt_template}</pre>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
      {confirmDialog}
    </div>
  );
}
