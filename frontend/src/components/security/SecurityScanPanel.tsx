import { ShieldAlert, ShieldQuestion, Search } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import type { PinnedTool, ScanFinding, ScanIncompleteReason, ScanReport, ScanState, ToolsPin } from '../../types/generated';
import { StatusBadge } from '../ui/StatusBadge';
import { escapeInvisible } from './escapeInvisible';
import { SCAN_REASON_KEY, scanReasonLimit } from './scanReasons';
import { SCAN_TONE } from './scanTones';
import './SecurityScanPanel.css';

const STATE_ICON: Record<ScanState, typeof Search> = {
  blocked: ShieldAlert,
  flagged: ShieldAlert,
  no_signal: Search,
  unscanned: ShieldQuestion,
};

type Translate = (key: string, ...args: (string | number)[]) => string;

/** The rule in words when the locale has them, else its stable id. */
function ruleLabel(t: Translate, rule: string): string {
  const key = `scan.rule.${rule}`;
  const label = t(key);
  return label === key ? rule : label;
}

/** A reason Kronn sends as a stable code, in words; any other is shown escaped. */
function incompleteReasonLabel(t: Translate, reason: string): string {
  const key = `scan.reason.${reason}`;
  const label = t(key);
  return label === key ? escapeInvisible(reason) : label;
}

/** A coded reason: the place it names (the subject's own text) and the
 *  developer detail stay outside the translation template. */
function CodedReason({ reason, t }: { reason: ScanIncompleteReason; t: Translate }) {
  const { locale } = useT();
  const params = reason.params ?? {};
  const key = SCAN_REASON_KEY[reason.code];
  const sentence = key ? t(key, scanReasonLimit(reason.code, params['max'], locale)) : escapeInvisible(reason.code);
  return (
    <li data-testid="scan-incomplete-reason" data-code={reason.code}>
      {params['location'] !== undefined && (
        <><code className="scan-location">{escapeInvisible(params['location'])}</code>{' — '}</>
      )}
      {sentence}
      {params['detail'] !== undefined && (
        <details>
          <summary>{t('scan.technicalDetails')}</summary>
          <code className="scan-reason-detail">{escapeInvisible(params['detail'])}</code>
        </details>
      )}
    </li>
  );
}

function Finding({ finding, t }: { finding: ScanFinding; t: Translate }) {
  const { tp } = useT();
  return (
    <li className="scan-finding" data-severity={finding.severity} data-testid="scan-finding">
      <div className="scan-finding-head">
        <StatusBadge tone={SCAN_TONE[finding.severity]}>{t(`scan.severity.${finding.severity}`)}</StatusBadge>
        <strong>{ruleLabel(t, finding.rule)}</strong>
        <code className="scan-rule-id">{finding.rule}</code>
      </div>
      <p className="scan-finding-where">
        {/* Attacker text stays out of the translation template: a literal `{1}` would be filled. */}
        {t('scan.finding.in')} <code className="scan-location" data-testid="scan-location">{escapeInvisible(finding.location)}</code>
        {' · '}{t('scan.finding.offset', finding.offset)}
        {finding.depth > 0 && <> · {tp('scan.finding.depth', finding.depth)}</>}
      </p>
      {finding.payload && (
        <>
          <span className="scan-finding-label">{t(finding.depth > 0 ? 'scan.finding.decoded' : 'scan.finding.content')}</span>
          {/* Plain text on purpose: what an attacker wrote is shown, never rendered. */}
          <pre className="scan-payload" data-testid="scan-payload">{escapeInvisible(finding.payload)}</pre>
        </>
      )}
    </li>
  );
}

function ToolList({ title, tools }: { title: string; tools: readonly PinnedTool[] }) {
  if (tools.length === 0) return null;
  return (
    <div className="scan-drift-group">
      <span className="scan-finding-label">{title}</span>
      <ul>
        {tools.map((tool, index) => (
          <li key={`${tool.name}:${index}`}>
            <code>{escapeInvisible(tool.name)}</code>
            {tool.description && <pre className="scan-payload">{escapeInvisible(tool.description)}</pre>}
          </li>
        ))}
      </ul>
    </div>
  );
}

function ToolsPinView({ tools, t }: { tools: ToolsPin; t: Translate }) {
  const { tp } = useT();
  const drift = tools.drift;
  return (
    <div className="scan-tools" data-drifted={tools.drifted} data-testid="scan-tools">
      <p className="scan-muted">
        {tp('scan.tools.pinned', tools.tool_count, tools.pinned_at.slice(0, 10), tools.pinned_hash.slice(0, 12))}
      </p>
      {tools.drifted && (
        <div className="scan-drift" role="status" data-testid="scan-drift">
          <strong>{t('scan.tools.drifted', (tools.drifted_at ?? tools.last_seen_at).slice(0, 10))}</strong>
          <p className="scan-muted">{t('scan.tools.driftedHint', tools.last_hash.slice(0, 12))}</p>
          {drift && (
            <>
              <ToolList title={t('scan.tools.added')} tools={drift.added} />
              <ToolList title={t('scan.tools.removed')} tools={drift.removed} />
              {drift.description_changed.length > 0 && (
                <div className="scan-drift-group">
                  <span className="scan-finding-label">{t('scan.tools.descriptionChanged')}</span>
                  <ul>
                    {drift.description_changed.map((change, index) => (
                      <li key={`${change.name}:${index}`}>
                        <code>{escapeInvisible(change.name)}</code>
                        <span className="scan-finding-label">{t('scan.tools.before')}</span>
                        <pre className="scan-payload">{escapeInvisible(change.before)}</pre>
                        <span className="scan-finding-label">{t('scan.tools.after')}</span>
                        <pre className="scan-payload">{escapeInvisible(change.after)}</pre>
                      </li>
                    ))}
                  </ul>
                </div>
              )}
              {drift.definition_changed.length > 0 && (
                <div className="scan-drift-group">
                  <span className="scan-finding-label">{t('scan.tools.definitionChanged')}</span>
                  <ul>
                    {drift.definition_changed.map((name, index) => <li key={`${name}:${index}`}><code>{escapeInvisible(name)}</code></li>)}
                  </ul>
                </div>
              )}
              {drift.omitted > 0 && (
                <p className="scan-muted" data-testid="scan-drift-omitted">{tp('scan.tools.omitted', drift.omitted)}</p>
              )}
            </>
          )}
        </div>
      )}
    </div>
  );
}

export interface SecurityScanPanelProps {
  report: ScanReport;
  /** The pinned `tools/list` answer of an MCP connection, once Kronn read one. */
  tools?: ToolsPin;
  /** What was hashed, shown shortened: a skill version's sha256. */
  hash?: string;
  /** Sentence shown under the title: what this scan read. */
  scope: string;
}

/** KT-2257 — the deterministic scan of an MCP connection or a skill, read-only:
 *  its state, every finding with what it decodes to, and what was not scanned. */
export function SecurityScanPanel({ report, tools, hash, scope }: SecurityScanPanelProps) {
  const { t } = useT();
  const Icon = STATE_ICON[report.state];
  return (
    <section className="scan-panel" data-state={report.state} data-testid="scan-panel" aria-label={t('scan.title')}>
      <div className="scan-panel-head">
        <h3>{t('scan.title')}</h3>
        <StatusBadge tone={SCAN_TONE[report.state]} icon={<Icon size={12} />}>
          <span data-testid="scan-state">{t(`scan.state.${report.state}`)}</span>
        </StatusBadge>
        {tools?.drifted && <StatusBadge tone="warning">{t('scan.tools.driftedShort')}</StatusBadge>}
      </div>
      <p className="scan-muted">{scope} {t('scan.readOnly')}</p>
      {hash && <p className="scan-muted">{t('scan.hash')} <code>{hash.slice(0, 16)}</code></p>}
      {report.incomplete_reasons.length > 0 && (
        <div className="scan-incomplete" data-testid="scan-incomplete">
          <span className="scan-finding-label">{t('scan.incomplete')}</span>
          <ul>
            {/* A report stored before the codes (KT-2340) has only the English reasons. */}
            {report.incomplete_codes?.length
              ? report.incomplete_codes.map((reason, index) => <CodedReason key={`${reason.code}:${index}`} reason={reason} t={t} />)
              : report.incomplete_reasons.map((reason, index) => <li key={`${reason}:${index}`}>{incompleteReasonLabel(t, reason)}</li>)}
          </ul>
        </div>
      )}
      {report.findings.length > 0 && (
        <ul className="scan-findings">
          {report.findings.map((finding, index) => (
            <Finding key={`${finding.rule}:${finding.location}:${finding.offset}:${index}`} finding={finding} t={t} />
          ))}
        </ul>
      )}
      {tools && <ToolsPinView tools={tools} t={t} />}
    </section>
  );
}

/** The scan could not be read, or is still loading: never a previous report in its place. */
export function ScanUnavailablePanel({ loading = false }: { loading?: boolean }) {
  const { t } = useT();
  return (
    <section className="scan-panel" data-state="unscanned" data-testid="scan-panel" aria-label={t('scan.title')}>
      <div className="scan-panel-head"><h3>{t('scan.title')}</h3></div>
      <p className="scan-muted" role="status">{t(loading ? 'scan.loading' : 'scan.unavailable')}</p>
    </section>
  );
}
