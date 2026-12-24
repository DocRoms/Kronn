import type { ReactNode } from 'react';
import { useT } from '../../lib/I18nContext';
import { localizedRefusal, refusalDetail } from '../../lib/userError';

import { MAX_NAME } from './quickName';

type Props = {
  invalid: boolean;
  failure: { cause: unknown } | null;
  children?: ReactNode;
};

export function QuickSaveError({ invalid, failure, children }: Props) {
  const { t, tp, locale } = useT();
  if (!invalid && !failure) return null;
  const message = invalid ? t('refusal.quickNameInvalid', MAX_NAME)
    : localizedRefusal(failure?.cause, t, tp, locale);
  const detail = invalid ? null : refusalDetail(failure?.cause);
  return (
    <div className="wf-apicall-error mb-2" role="alert">
      {message}
      {detail && detail !== message && (
        <details>
          <summary>{t('common.details')}</summary>
          {detail}
        </details>
      )}
      {children}
    </div>
  );
}
