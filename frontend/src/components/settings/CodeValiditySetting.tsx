// KT-2152 — how long a confirmation code stays valid in the tab that typed it.
// Single use by default; changing it always takes a new code.
import { useEffect, useState } from 'react';
import { config as configApi } from '../../lib/api';
import { useT } from '../../lib/I18nContext';
import { closeCodeWindow } from '../../lib/strongCodeWindow';
import { isStrongDeclined } from '../../lib/strongConfirm';
import { localizedRefusal } from '../../lib/userError';
import { Button } from '../ui/Button';

const MAX_SECS = 900;
type Unit = 'minutes' | 'seconds';

export function CodeValiditySetting() {
  const { t, tp, locale } = useT();
  const [saved, setSaved] = useState<number | null>(null);
  const [lasting, setLasting] = useState(false);
  const [amount, setAmount] = useState('2');
  const [unit, setUnit] = useState<Unit>('minutes');
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ failed: boolean; text: string } | null>(null);

  useEffect(() => {
    let current = true;
    void configApi.getServerConfig().then(server => {
      if (!current) return;
      const secs = server.strong_code_valid_secs ?? 0;
      setSaved(secs);
      setLasting(secs > 0);
      if (secs === 0) return;
      const whole = secs % 60 === 0;
      setUnit(whole ? 'minutes' : 'seconds');
      setAmount(String(whole ? secs / 60 : secs));
    }).catch(() => /* the setting stays hidden until it is read */ undefined);
    return () => { current = false; };
  }, []);

  if (saved === null) return null;
  const typed = Number(amount);
  const secs = !lasting ? 0 : typed * (unit === 'minutes' ? 60 : 1);
  const valid = !lasting || (Number.isInteger(typed) && typed > 0 && secs <= MAX_SECS);

  const save = async () => {
    setBusy(true);
    setNote(null);
    try {
      await configApi.setServerConfig({ strong_code_valid_secs: secs });
      closeCodeWindow();
      setSaved(secs);
      setNote({ failed: false, text: t('trust.validity.saved') });
    } catch (error) {
      if (!isStrongDeclined(error)) setNote({ failed: true, text: localizedRefusal(error, t, tp, locale) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <fieldset className="trust-validity" data-testid="code-validity">
      <legend>{t('trust.validity.title')}</legend>
      <label>
        <input type="radio" name="code-validity" checked={!lasting} onChange={() => setLasting(false)} data-testid="code-validity-single" />
        {t('trust.validity.single')}
      </label>
      <label>
        <input type="radio" name="code-validity" checked={lasting} onChange={() => setLasting(true)} data-testid="code-validity-lasting" />
        {t('trust.validity.lasting')}
        <input
          className="set-input trust-validity-amount"
          type="number"
          min={1}
          max={unit === 'minutes' ? MAX_SECS / 60 : MAX_SECS}
          value={amount}
          disabled={!lasting}
          aria-label={t('trust.validity.amount')}
          aria-invalid={!valid}
          onChange={event => setAmount(event.target.value)}
          data-testid="code-validity-amount"
        />
        <select
          className="set-input"
          value={unit}
          disabled={!lasting}
          aria-label={t('trust.validity.unit')}
          onChange={event => setUnit(event.target.value as Unit)}
          data-testid="code-validity-unit"
        >
          <option value="minutes">{t('trust.validity.minutes')}</option>
          <option value="seconds">{t('trust.validity.seconds')}</option>
        </select>
      </label>
      <p className="set-meta">{t('trust.validity.scope')}</p>
      <p className="set-meta">{t('trust.validity.limit')}</p>
      {lasting && <p className="trust-vault-note">{t('trust.validity.risk')}</p>}
      <div className="trust-actions">
        <Button disabled={busy || !valid || secs === saved} onClick={() => void save()} data-testid="code-validity-save">
          {t('trust.validity.save')}
        </Button>
      </div>
      {note && <p className={note.failed ? 'trust-blocked' : 'set-meta'} role={note.failed ? 'alert' : 'status'}>{note.text}</p>}
    </fieldset>
  );
}
