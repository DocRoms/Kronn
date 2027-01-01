import { useT } from '../lib/I18nContext';
import './DoNotAskAgain.css';

export interface DoNotAskAgainProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  /** What one click will do from now on, and until when. */
  hint: string;
  /** The other workflows the click runs, by name. */
  alsoRuns?: readonly string[];
  disabled?: boolean;
  /** Set when Kronn always asks here: said in place of the box. */
  always?: string | null;
}

/** KT-2774 — on a card a page opened: the next click does it without the card. */
export function DoNotAskAgain({ checked, onChange, hint, alsoRuns = [], disabled = false, always = null }: DoNotAskAgainProps) {
  const { t } = useT();
  if (always !== null) return <p className="do-not-ask-again__always">{always}</p>;
  return (
    <label className="do-not-ask-again">
      <input type="checkbox" checked={checked} disabled={disabled} onChange={event => onChange(event.target.checked)} />
      <span>
        {t('livePage.remember.label')}
        <small>{hint}</small>
        {alsoRuns.length > 0 && <small>{t('pages.trust.alsoRuns', alsoRuns.join(', '))}</small>}
      </span>
    </label>
  );
}
