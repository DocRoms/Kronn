import type { ReactNode } from 'react';
import { useT } from '../lib/I18nContext';
import { localizedRefusal, refusalDetail } from '../lib/userError';

type Props = {
  message?: string;
  failure: { cause: unknown } | null;
  children?: ReactNode;
};

export function SaveError({ message, failure, children }: Props) {
  const { t, tp, locale } = useT();
  if (!message && !failure) return null;
  const summary = message ?? localizedRefusal(failure?.cause, t, tp, locale);
  const detail = message ? null : refusalDetail(failure?.cause);
  return (
    <div className="wf-apicall-error mb-2" role="alert">
      {summary}
      {detail && detail !== summary && (
        <details>
          <summary>{t('common.details')}</summary>
          {detail}
        </details>
      )}
      {children}
    </div>
  );
}
