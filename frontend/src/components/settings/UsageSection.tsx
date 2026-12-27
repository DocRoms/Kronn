import { settingsRefusal } from '../../lib/userError';
import { useState, useEffect, useRef } from 'react';
import { ExternalLink, ChevronLeft, ChevronRight, RefreshCw } from 'lucide-react';
import { rtk as rtkApi, usage as usageApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import type { CliReleaseInfo, HttpUsageDay, UsageReport } from '../../types/generated';
import { ContextHelp } from '../ContextHelp';
import { TelemetryCoveragePanel } from '../TelemetryCoveragePanel';
import { Button } from '../ui/Button';
import { Field } from '../ui/Field';
import { Select } from '../ui/Select';
import { StatTile } from '../ui/StatTile';
import { Tabs } from '../ui/Tabs';
import { IconButton } from '../ui/IconButton';
import { formatPeriod, rowsPerPage } from './usageFormat';
import { UpdateCommandModal, UpdatePill, type UpdateRelease } from './UpdateCommand';
import {
  ALL_USAGE_FILTER,
  CCUSAGE_GITHUB_URL,
  analyzeUsageReport,
  agentForUsageModel,
  filterUsageReport,
  usageAgents,
  usageForPeriod,
  httpPeriod,
  httpSpending,
  sumKnownCosts,
  usageModels,
} from './usageFilters';
import '../../pages/SettingsPage.css';

const periods = ['daily', 'weekly', 'monthly', 'yearly', 'all'] as const;
type Period = typeof periods[number];

// ccusage supplies monthly rows for both longer views. Reuse an in-flight
// request across those tabs and keep the months visible in the details.
function reportKind(period: Period) {
  return period === 'yearly' || period === 'all' ? 'monthly' : period;
}

/* ── Formatters ── */
function fmtCost(usd: number): string {
  if (usd === 0) return '$0.00';
  if (usd < 0.01) return '< $0.01';
  return `$${usd.toFixed(2)}`;
}
function fmtTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(0)}k`;
  return String(n);
}

/* ── Model name → agent rollup ── */
const AGENT_COLORS: Record<string, string> & { other: string } = {
  claude: '#d4a574',
  codex: '#74b9a5',
  gemini: '#8fa9d4',
  other: 'var(--kr-text-muted)',
};
const AGENT_LABEL: Record<string, string> = {
  claude: 'Claude', codex: 'Codex', gemini: 'Gemini', other: 'Other',
};

interface AgentTotal { agent: string; cost: number; tokens: number; }

function usageErrorKey(error: string): string {
  const normalized = error.toLowerCase();
  if (normalized.includes('not available') || normalized.includes('not found') || normalized.includes('enoent')) {
    return 'usage.errorToolMissing';
  }
  if (normalized.includes('permission') || normalized.includes('access denied') || normalized.includes('read-only')) {
    return 'usage.errorLogsUnreadable';
  }
  return 'usage.errorRead';
}

function rollupByAgent(report: UsageReport): AgentTotal[] {
  const acc = new Map<string, AgentTotal>();
  for (const row of report.rows) {
    for (const mb of row.model_breakdowns) {
      const a = agentForUsageModel(mb.model_name);
      const cur = acc.get(a) ?? { agent: a, cost: 0, tokens: 0 };
      cur.cost += mb.cost;
      cur.tokens += mb.total_tokens;
      acc.set(a, cur);
    }
  }
  return [...acc.values()].sort((x, y) => y.cost - x.cost);
}

interface UsageSectionProps {
  // Kept for call-site compatibility; unused (ccusage is global, not per-disc).
  onNavigateDiscussion?: (discussionId: string) => void;
}

export function UsageSection(_props: UsageSectionProps) {
  const { t, tp, locale } = useT();
  const [period, setPeriod] = useState<Period>('daily');
  const kind = reportKind(period);
  const [report, setReport] = useState<UsageReport | null>(null);
  const reportRef = useRef<HTMLDivElement>(null);
  const [reservedHeight, setReservedHeight] = useState<number>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [openPanel, setOpenPanel] = useState<'analysis' | 'details' | null>(null);
  const [page, setPage] = useState(0);
  const [agentFilter, setAgentFilter] = useState(ALL_USAGE_FILTER);
  const [modelFilter, setModelFilter] = useState(ALL_USAGE_FILTER);
  // KT-1956 — ccusage's own version and update live in its card.
  const [ccusage, setCcusage] = useState<CliReleaseInfo | null>(null);
  const [showUpdate, setShowUpdate] = useState(false);

  const [revision, setRevision] = useState(0);
  useEffect(() => {
    let active = true;
    rtkApi.version()
      .then(info => { if (active) setCcusage(info.ccusage); })
      .catch(() => { /* the release line stays hidden */ });
    return () => { active = false; };
  }, [revision]);

  const ccusageRelease: UpdateRelease | null = ccusage?.update_available && ccusage.installed
    ? {
        tool: 'ccusage',
        installed: ccusage.installed,
        latest: ccusage.latest,
        checkError: ccusage.check_error,
        command: ccusage.update_command,
      }
    : null;

  const [httpDays, setHttpDays] = useState<HttpUsageDay[] | null>(null);
  const [httpError, setHttpError] = useState(false);
  useEffect(() => {
    let active = true;
    usageApi.http()
      .then(rows => { if (active) setHttpDays(rows); })
      .catch(() => {
        if (!active) return;
        setHttpDays([]);
        setHttpError(true);
      });
    return () => { active = false; };
  }, [revision]);

  const [bucket, setBucket] = useState<string | null>(null);

  function resetFilters() {
    setAgentFilter(ALL_USAGE_FILTER);
    setModelFilter(ALL_USAGE_FILTER);
    setPage(0);
  }

  const pending = loading || !httpDays;

  function beginLoad() {
    // Keep the last rendered height through rapid tab changes and refreshes.
    if (!pending) setReservedHeight(reportRef.current?.getBoundingClientRect().height);
    setLoading(true);
    setError(null);
  }

  function reload() {
    beginLoad();
    setHttpDays(null);
    setHttpError(false);
    setRevision(n => n + 1);
  }

  // Refreshes and tab changes share a single request lifetime. A slow
  // response for an earlier selection must never replace a newer report.
  useEffect(() => {
    let active = true;
    usageApi.get(kind)
      .then(nextReport => {
        if (!active) return;
        setReport(nextReport);
        setError(null);
      })
      .catch(error => {
        if (!active) return;
        setError(settingsRefusal(error, undefined, String(error)));
        setReport(null);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => { active = false; };
  }, [kind, revision]);

  const dates = [...new Set([
    ...(report?.rows.map(row => period === 'yearly' ? row.period.slice(0, 4) : row.period) ?? []),
    ...(httpDays?.map(row => httpPeriod(row.day, period)) ?? []),
  ])].sort().reverse();
  const selected = period === 'all' ? ALL_USAGE_FILTER
    : bucket && (bucket === ALL_USAGE_FILTER || dates.includes(bucket)) ? bucket
    : dates[0] ?? ALL_USAGE_FILTER;
  const scoped = report ? usageForPeriod(report, selected, period) : null;
  const http = httpSpending(httpDays ?? [], period, selected);
  const cliCost = scoped?.rows.length ? scoped.totals.total_cost : null;
  const combined = sumKnownCosts([cliCost, http.cost]);
  const amount = (cost: number | null) => cost === null ? t('usage.unknown') : fmtCost(cost);
  const agentOptions = scoped ? usageAgents(scoped) : [];
  const agent = agentOptions.includes(agentFilter) ? agentFilter : ALL_USAGE_FILTER;
  const modelOptions = scoped ? usageModels(scoped, agent) : [];
  const model = modelOptions.includes(modelFilter) ? modelFilter : ALL_USAGE_FILTER;
  const filteredReport = scoped ? filterUsageReport(scoped, agent, model) : null;
  const byAgent = filteredReport ? rollupByAgent(filteredReport) : [];
  const analysis = filteredReport ? analyzeUsageReport(filteredReport) : null;
  const totalAgentCost = byAgent.reduce((s, a) => s + a.cost, 0);

  return (
    // KT-1923 — the anchor `settings-usage` is the listed section around it.
    <>
    <div
      ref={reportRef}
      className="usage-report"
      data-testid="usage-section"
      aria-busy={pending}
      style={{ minHeight: pending ? reservedHeight : undefined }}
    >
      <div className="usage-toolbar">
        <Tabs
          label={t('usage.period')}
          tabs={periods.map(id => ({
            id, label: <span data-testid={`usage-period-${id}`}>{t(`usage.period.${id}`)}</span>,
          }))}
          value={period}
          onChange={id => {
            resetFilters();
            setBucket(null);
            const next = id as Period;
            if (reportKind(next) !== kind) {
              setReport(null);
              beginLoad();
            }
            setPeriod(next);
          }}
          actions={
            <IconButton
              size="sm"
              variant="neutral"
              onClick={reload}
              disabled={pending}
              label={t('usage.refresh')}
              icon={<RefreshCw size={15} className={loading ? 'set-spin' : ''} />}
              data-testid="usage-refresh"
            />
          }
        />
        <div className="usage-context">
          <span>{t('usage.intro')}</span>
          <ContextHelp title={t('usage.infoTitle')} align="end">
            <p>{t('usage.infoLocal')}</p>
            <p>{t('usage.infoScope')}</p>
            <p>{t('usage.httpScope')}</p>
          </ContextHelp>
        </div>
      </div>
      {pending ? (
        <div role="status" data-testid="usage-loading">{t('usage.loading')}</div>
      ) : (
        <>
          {httpError && <div role="alert">{t('usage.httpFailed')}</div>}
          {period !== 'all' && dates.length > 0 && (
            <div className="usage-period">
              <Field label={t('usage.period')} help={period === 'weekly' ? t('usage.weekHelp') : undefined}>
                <Select
                  data-testid="usage-bucket"
                  value={selected}
                  onChange={value => { setBucket(value); resetFilters(); }}
                  options={[
                    ...(period === 'daily' || period === 'weekly'
                      ? [{ value: ALL_USAGE_FILTER, label: t(`usage.history.${period}`) }] : []),
                    ...dates.map(value => ({ value, label: formatPeriod(period, value, locale) })),
                  ]}
                />
              </Field>
            </div>
          )}
          {http.sources.length > 0 && (
            <section className="usage-spend" aria-label={t('usage.combined')} aria-live="polite">
              <div className="usage-figures">
                <StatTile
                  label={t('usage.combined')}
                  value={<span data-testid="usage-combined">{amount(combined)}</span>}
                  hint={http.unpriced > 0
                    ? <span data-testid="usage-unpriced">{t('usage.unpriced', http.unpriced)}</span>
                    : undefined}
                />
                <StatTile label={t('usage.cli')} value={amount(cliCost)} />
                <StatTile label={t('usage.http')} value={amount(http.cost)} />
              </div>
              <dl className="usage-providers">
                {http.sources.map(source => (
                  <div key={source.provider} data-testid={`usage-http-${source.provider}`}>
                    <dt>{source.provider === 'other' ? t('usage.otherHttp') : source.provider}</dt>
                    <dd>
                      {amount(source.cost)}
                      <span>
                        {tp('usage.httpCalls', source.calls, source.calls - source.unpriced - source.failed)}
                        {' · '}
                        {source.tokens === null
                          ? t('usage.tokensUnknown')
                          : tp('usage.httpTokens', source.tokens, fmtTokens(source.tokens))}
                      </span>
                      {source.unpriced > 0 && <span>{t('usage.unpriced', source.unpriced)}</span>}
                      {source.failed > 0 && <span>{tp('usage.httpFailedCalls', source.failed)}</span>}
                    </dd>
                  </div>
                ))}
              </dl>
            </section>
          )}
          {error ? (
            <div role="alert" data-testid="usage-error" title={error}>{t(usageErrorKey(error))}</div>
          ) : !filteredReport?.rows.length ? (
            <div role="status" data-testid="usage-empty">{t('usage.empty')}</div>
          ) : (
            <>
            <strong>{t('usage.cliFilters')}</strong>
            <div className="usage-controls" role="group" aria-label={t('usage.filters')}>
              <Field label={t('usage.filter.agent')}>
                <Select
                  data-testid="usage-agent-filter"
                  value={agent}
                  onChange={value => {
                    setAgentFilter(value);
                    setModelFilter(ALL_USAGE_FILTER);
                    setPage(0);
                    if (value !== ALL_USAGE_FILTER) setOpenPanel('details');
                  }}
                  options={[
                    { value: ALL_USAGE_FILTER, label: t('usage.filter.allAgents') },
                    ...agentOptions.map(value => ({ value, label: AGENT_LABEL[value] ?? value })),
                  ]}
                />
              </Field>
              <Field label={t('usage.filter.model')}>
                <Select
                  data-testid="usage-model-filter"
                  value={model}
                  onChange={value => { setModelFilter(value); setPage(0); }}
                  options={[
                    { value: ALL_USAGE_FILTER, label: t('usage.filter.allModels') },
                    ...modelOptions.map(value => ({ value, label: value })),
                  ]}
                />
              </Field>
            </div>
            <div className="usage-figures" aria-live="polite">
              <StatTile
                label={t('usage.estimatedCost')}
                value={<span data-testid="usage-total-cost">{fmtCost(filteredReport.totals.total_cost)}</span>}
              />
              <StatTile
                label={t('usage.tokensTotal')}
                value={<span data-testid="usage-total-tokens">{filteredReport.totals.total_tokens.toLocaleString(locale)}</span>}
              />
            </div>
            <div className="usage-actions" role="group" aria-label={t('usage.viewToggle')}>
              {(['details', 'analysis'] as const).map(panel => (
                <Button
                  key={panel}
                  size="sm"
                  variant={panel === openPanel ? 'primary' : 'neutral'}
                  onClick={() => setOpenPanel(current => current === panel ? null : panel)}
                  aria-expanded={openPanel === panel}
                  aria-controls={openPanel === panel ? `usage-${panel}-panel` : undefined}
                  data-testid={`usage-${panel}-toggle`}
                >
                  {t(`usage.${panel}Toggle`)}
                </Button>
              ))}
            </div>

            {analysis && openPanel === 'analysis' && (
              <section
                id="usage-analysis-panel"
                className="set-usage-analysis"
                aria-labelledby="usage-analysis-title"
                data-testid="usage-analysis"
              >
                <div id="usage-analysis-title" className="set-usage-subtitle">
                  {t('usage.analysis.title')}
                </div>
                <p className="set-usage-analysis-scope">{t('usage.analysis.scope')}</p>
                <div className="set-usage-analysis-highlights">
                  {[
                    {
                      id: 'most-used',
                      label: t('usage.analysis.mostUsed'),
                      models: analysis.mostUsed,
                    },
                    {
                      id: 'most-expensive',
                      label: t('usage.analysis.mostExpensive'),
                      models: analysis.mostExpensive,
                    },
                    {
                      id: 'least-expensive',
                      label: t('usage.analysis.leastExpensive'),
                      models: analysis.leastExpensive,
                    },
                  ].map(item => (
                    <div
                      key={item.id}
                      className="set-usage-analysis-card"
                      data-testid={`usage-analysis-${item.id}`}
                    >
                      <span className="set-usage-analysis-card-label">{item.label}</span>
                      <ol>
                        {item.models.map((model, index) => (
                          <li key={model.modelName}>
                            <span className="set-usage-analysis-rank" aria-hidden="true">
                              {index + 1}
                            </span>
                            <strong title={model.modelName}>{model.modelName}</strong>
                            <span className="set-usage-analysis-metrics">
                              <span>{fmtTokens(model.totalTokens)} {t('usage.analysis.tokens')}</span>
                              <span>{fmtCost(model.totalCost)}</span>
                            </span>
                          </li>
                        ))}
                      </ol>
                    </div>
                  ))}
                </div>
                <div className="set-usage-efficiency">
                  <div className="set-usage-subtitle">{t('usage.analysis.efficiencyTop')}</div>
                  <p>{t('usage.analysis.efficiencyHelp')}</p>
                  <ol>
                    {analysis.efficiencyTop.map((model, index) => (
                      <li key={model.modelName}>
                        <span className="set-usage-efficiency-rank" aria-hidden="true">
                          {index + 1}
                        </span>
                        <strong title={model.modelName}>{model.modelName}</strong>
                        <span>{fmtTokens(model.totalTokens)} {t('usage.analysis.tokens')}</span>
                        <span>{fmtCost(model.totalCost)}</span>
                        <span className="set-usage-efficiency-score">
                          {model.tokensPerDollar === null
                            ? t('usage.analysis.localFree')
                            : t('usage.analysis.tokensPerDollar', fmtTokens(model.tokensPerDollar))}
                        </span>
                      </li>
                    ))}
                  </ol>
                </div>
                <aside className="set-usage-saving-tips">
                  <strong>{t('usage.analysis.reduceTitle')}</strong>
                  <ul>
                    <li>{t('usage.analysis.tipRtk')}</li>
                    <li>{t('usage.analysis.tipApi')}</li>
                    <li>{t('usage.analysis.tipLocal')}</li>
                  </ul>
                </aside>
              </section>
            )}

            {openPanel === 'details' && (
              <div id="usage-details-panel" className="usage-detail">
                {/* Per-agent breakdown bar + legend */}
                {byAgent.length > 0 && totalAgentCost > 0 && (
                  <div className="mb-8">
                    <div className="set-usage-subtitle">{t('usage.byAgent')}</div>
                    <div className="set-usage-bar-container">
                      {byAgent.filter(a => a.cost > 0).map(a => (
                        <div
                          key={a.agent}
                          className="set-usage-bar-segment"
                          style={{ width: `${Math.max(2, (a.cost / totalAgentCost) * 100)}%`, background: AGENT_COLORS[a.agent] ?? AGENT_COLORS.other }}
                          title={`${AGENT_LABEL[a.agent] ?? a.agent}: ${fmtCost(a.cost)} — ${fmtTokens(a.tokens)}`}
                        />
                      ))}
                    </div>
                    <div className="flex-wrap gap-6 mt-3">
                      {byAgent.filter(a => a.cost > 0).map(a => (
                        <div key={a.agent} className="set-usage-legend">
                          <span className="set-usage-dot" style={{ background: AGENT_COLORS[a.agent] ?? AGENT_COLORS.other }} />
                          <span className="text-sm text-primary">{AGENT_LABEL[a.agent] ?? a.agent}</span>
                          <span className="text-sm text-muted">{fmtCost(a.cost)}</span>
                        </div>
                      ))}
                    </div>
                  </div>
                )}

                {/* Recent rows (most-recent first, paginated) */}
                {filteredReport.rows.length === 0 ? (
                  <p className="text-muted text-sm" data-testid="usage-empty">{t('usage.empty')}</p>
                ) : (() => {
                  const ordered = [...filteredReport.rows].sort((a, b) => b.period.localeCompare(a.period));
                  const perPage = rowsPerPage(filteredReport.period_kind);
                  const pageCount = Math.max(1, Math.ceil(ordered.length / perPage));
                  const safePage = Math.min(page, pageCount - 1);
                  const pageRows = ordered.slice(safePage * perPage, safePage * perPage + perPage);
                  return (
                    <>
                      <table className="usage-table" data-testid="usage-table">
                        <thead>
                          <tr>
                            <th style={{ textAlign: 'left' }}>{t('usage.col.period')}</th>
                            <th style={{ textAlign: 'right' }}>{t('usage.col.input')}</th>
                            <th style={{ textAlign: 'right' }}>{t('usage.col.output')}</th>
                            <th style={{ textAlign: 'right' }}>{t('usage.col.cache')}</th>
                            <th style={{ textAlign: 'right' }}>{t('usage.col.total')}</th>
                            <th style={{ textAlign: 'right' }}>{t('usage.col.cost')}</th>
                          </tr>
                        </thead>
                        <tbody>
                          {pageRows.map((r, i) => (
                            <tr key={`${r.period}-${i}`}>
                              <td>{formatPeriod(filteredReport.period_kind, r.period, locale)}</td>
                              <td style={{ textAlign: 'right' }}>{fmtTokens(r.input_tokens)}</td>
                              <td style={{ textAlign: 'right' }}>{fmtTokens(r.output_tokens)}</td>
                              <td style={{ textAlign: 'right' }} title={t('usage.cacheTooltip')}>
                                {fmtTokens(r.cache_creation_tokens + r.cache_read_tokens)}
                              </td>
                              <td style={{ textAlign: 'right' }}>{fmtTokens(r.total_tokens)}</td>
                              <td style={{ textAlign: 'right', fontWeight: 600 }}>{fmtCost(r.total_cost)}</td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                      {pageCount > 1 && (
                        <div className="usage-pager" data-testid="usage-pager">
                          <IconButton
                            size="sm"
                            onClick={() => setPage(p => Math.max(0, p - 1))}
                            disabled={safePage === 0}
                            label={t('usage.prevPage')}
                            icon={<ChevronLeft size={12} />}
                            data-testid="usage-prev-page"
                          />
                          <span className="usage-pager-label" data-testid="usage-page-indicator">
                            {t('usage.pageOf', safePage + 1, pageCount)}
                          </span>
                          <IconButton
                            size="sm"
                            onClick={() => setPage(p => Math.min(pageCount - 1, p + 1))}
                            disabled={safePage >= pageCount - 1}
                            label={t('usage.nextPage')}
                            icon={<ChevronRight size={12} />}
                            data-testid="usage-next-page"
                          />
                        </div>
                      )}
                    </>
                  );
                })()}
              </div>
            )}
            </>
          )}
        </>
      )}

      <div className="usage-source">
        <span>
          {t('usage.poweredBy')}{' '}
          <a href={CCUSAGE_GITHUB_URL} target="_blank" rel="noreferrer" className="set-compression-link">
            ccusage <ExternalLink size={12} />
          </a>
        </span>
        {ccusage && (
          <details data-testid="ccusage-release">
            <summary>{t('usage.versions')}</summary>
            <div>{t('config.ccusageVersion', ccusage.installed ?? t('config.versionUnknown'), ccusage.latest ?? t('config.versionUnknown'))}</div>
            {ccusage.check_error && <div role="status">{t('config.releaseCheckFailed', ccusage.check_error)}</div>}
          </details>
        )}
        {ccusageRelease && (
          <UpdatePill release={ccusageRelease} onOpen={() => setShowUpdate(true)} testId="ccusage-update-pill" />
        )}
      </div>
      <details className="usage-coverage">
        <summary>{t('telemetryCoverage.title')}</summary>
        <TelemetryCoveragePanel />
      </details>
    </div>
    {showUpdate && ccusageRelease && (
      <UpdateCommandModal release={ccusageRelease} onClose={() => setShowUpdate(false)} />
    )}
    </>
  );
}
