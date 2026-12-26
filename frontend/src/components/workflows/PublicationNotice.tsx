import { AlertTriangle } from 'lucide-react';
import { useT } from '../../lib/I18nContext';
import type { WorkflowRun } from '../../types/generated';

interface Publication {
  step: string;
  published: string[];
  missing: string[];
  refused: string[];
}

function names(value: unknown): value is string[] {
  return Array.isArray(value) && value.every(item => typeof item === 'string');
}

function publication(value: unknown): value is Publication {
  return typeof value === 'object' && value !== null
    && 'step' in value && typeof value.step === 'string'
    && 'published' in value && names(value.published)
    && 'missing' in value && names(value.missing)
    && 'refused' in value && names(value.refused);
}

function reports(raw?: string): Publication[] {
  if (!raw) return [];
  try {
    const data: unknown = JSON.parse(raw);
    return Array.isArray(data) && data.every(publication) ? data : [];
  } catch {
    return [];
  }
}

export function PublicationNotice({ run }: { run: WorkflowRun }) {
  const { t } = useT();
  const entries = reports(run.state?.['__kronn.artifact_publication']);
  if (!entries.length) return null;
  return (
    <div className="wf-publication" role="note" data-testid="wf-publication">
      <strong><AlertTriangle size={13} /> {t('wf.publishAfterFailure.title')}</strong>
      {entries.map(entry => (
        <div key={entry.step}>
          <p className="text-faint">{t('wf.publishAfterFailure.step', entry.step)}</p>
          {entry.published.length > 0 && <p>{t('wf.publishAfterFailure.published', entry.published.join(', '))}</p>}
          {entry.missing.length > 0 && <p>{t('wf.publishAfterFailure.missing', entry.missing.join(', '))}</p>}
          {entry.refused.length > 0 && <p>{t('wf.publishAfterFailure.refused', entry.refused.join(', '))}</p>}
        </div>
      ))}
    </div>
  );
}
