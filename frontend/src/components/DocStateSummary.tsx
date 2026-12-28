import { AlertTriangle, FileCheck2, FileQuestion, Loader2 } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { docStateNeedsAttention, type DocStateCounts, type DocStateGap, type DocStateKey } from './docState';
import { StatusBadge } from './ui/StatusBadge';
import './DocStateSummary.css';

interface DocStateAction {
  label: string;
  run: () => void;
  disabled?: boolean;
}

interface DocStateSummaryProps {
  counts: DocStateCounts | null;
  /** Read when `counts` is null. */
  gap?: DocStateGap;
  onOpen?: () => void;
  variant?: 'summary' | 'block';
  actions?: Partial<Record<DocStateKey, DocStateAction>>;
}

const COUNT_KEYS: DocStateKey[] = ['broken', 'reanchor', 'stale', 'reconfirm'];

export function DocStateSummary({ counts, gap = 'computing', onOpen, variant = 'summary', actions }: DocStateSummaryProps) {
  const { t } = useT();
  const needsAttention = docStateNeedsAttention(counts);
  const total = counts
    ? COUNT_KEYS.reduce((sum, key) => sum + counts[key], 0)
    : 0;

  const tone = counts !== null ? (needsAttention ? 'warning' : 'success') : gap === 'failed' ? 'warning' : 'neutral';
  const icon = counts !== null
    ? needsAttention ? <AlertTriangle /> : <FileCheck2 />
    : gap === 'computing' ? <Loader2 className="spin" /> : gap === 'failed' ? <AlertTriangle /> : <FileQuestion />;

  if (variant === 'summary') {
    return (
      <button
        type="button"
        className="doc-state-summary"
        data-tone={counts === null ? gap : tone}
        data-testid="project-doc-state-summary"
        onClick={(event) => {
          event.stopPropagation();
          onOpen?.();
        }}
      >
        <StatusBadge
          tone={tone}
          icon={icon}
        >
          {counts === null
            ? t(`docState.gap.${gap}`)
            : needsAttention
              ? t('docState.summaryAttention', total)
              : t('docState.summaryClean')}
        </StatusBadge>
      </button>
    );
  }

  return (
    <section className="doc-state-block" data-testid="doc-state-block" data-tone={counts === null ? gap : tone}>
      <div className="doc-state-block-heading">
        <div>
          <h3>{t('docState.title')}</h3>
          <p>{counts === null ? t(`docState.gap.${gap}.hint`) : t('docState.explanation')}</p>
        </div>
        <span className="doc-state-block-icon" aria-hidden="true">{icon}</span>
      </div>
      <div className="doc-state-counts">
        {COUNT_KEYS.map(key => {
          const action = counts !== null && counts[key] > 0 ? actions?.[key] : undefined;
          const content = (
            <>
              <strong>{counts === null ? '—' : counts[key]}</strong>
              <span>{t(`docState.count.${key}`)}</span>
              {action && <span className="doc-state-count-action">{action.label}</span>}
            </>
          );
          return action ? (
            <button
              key={key}
              type="button"
              className="doc-state-count"
              data-testid={`doc-state-${key}`}
              disabled={action.disabled}
              onClick={action.run}
            >
              {content}
            </button>
          ) : (
            <div key={key} className="doc-state-count" data-testid={`doc-state-${key}`}>
              {content}
            </div>
          );
        })}
      </div>
    </section>
  );
}
