// KT-2758 — the source could not serve a generation: a person says whether another
// one is paid for it. Nothing is spent until they answer.
import { useState } from 'react';
import { CircleHelp } from 'lucide-react';
import { Button } from './ui/Button';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { media } from '../lib/api';
import { formatCost } from '../lib/shadowRuns';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import type { MediaOffer } from '../types/generated';
import './MediaPaidOffer.css';

export function MediaPaidOffer({ offer, onAnswered }: {
  offer: MediaOffer;
  onAnswered: () => void;
}) {
  const { t } = useT();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const answer = useAsyncGuard(async (connectionId?: string) => {
    setBusy(true);
    setError(null);
    try {
      await media.answerOffer(offer.id, connectionId);
      onAnswered();
    } catch (refused) {
      setError(isLocalizedRefusal(refused) ? localizedRefusal(refused, t) : t('common.error'));
    } finally {
      setBusy(false);
    }
  });
  return (
    <section className="media-paid-offer" aria-label={t('disc.media.offer.title')}>
      <p>
        <CircleHelp size={15} aria-hidden="true" />
        <strong>{t('disc.media.offer.title')}</strong>
      </p>
      <p>{t('disc.media.offer.explain', offer.count)}</p>
      <ul>
        {offer.options.map(option => (
          <li key={option.connection_id}>
            <span>
              {option.connection_name} · <code>{option.model}</code>
              <small>
                {option.estimated_usd === undefined
                  ? t('disc.media.offer.noPrice')
                  : t('disc.media.offer.price', formatCost(option.estimated_usd))}
              </small>
            </span>
            <Button size="sm" disabled={busy} onClick={() => void answer(option.connection_id)}>
              {t('disc.media.offer.accept', option.connection_name)}
            </Button>
          </li>
        ))}
      </ul>
      <Button size="sm" variant="ghost" disabled={busy} onClick={() => void answer()}>
        {t('disc.media.offer.decline')}
      </Button>
      {error && <p role="alert">{error}</p>}
    </section>
  );
}
