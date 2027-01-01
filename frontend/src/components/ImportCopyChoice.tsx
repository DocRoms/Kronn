// KT-2202 — the workflow or the Artifact of an import is already here, known by the identity its export carries:
// update it or add another copy, and confirm before replacing what this Kronn changed.
import { useT } from '../lib/I18nContext';
import type { ImportCopy } from '../types/generated';
import './ConnectionImportRows.css';

export function ImportCopyChoice({ copy, chosen, update, onUpdate, confirm, confirmed, onConfirm, disabled }: {
  copy: ImportCopy;
  /** `false` when what to do was already chosen, from the repository panel. */
  chosen: boolean;
  update: boolean;
  onUpdate: (update: boolean) => void;
  confirm: boolean;
  confirmed: boolean;
  onConfirm: (confirmed: boolean) => void;
  disabled: boolean;
}) {
  const { t } = useT();
  const from = copy.other_origin;
  return <section className="conn-import-followups import-copy" data-testid="import-existing-copy" data-status={copy.status}>
    <strong>{t('imp.copy.title', copy.name)}</strong>
    <p className="conn-import-hint">{t(`imp.copy.${copy.status}`)}</p>
    {from !== undefined && from !== null && <p className="conn-import-hint">
      {from ? t('imp.copy.fromPath', from) : t('imp.copy.fromFile')}</p>}
    {copy.other_identity && <p className="conn-import-hint">{t('imp.copy.otherIdentity')}</p>}
    {update && copy.changed_children.length > 0 && <p className="conn-import-hint">
      {t('imp.copy.changedBeside', copy.changed_children.join(', '))}</p>}
    {update && copy.dropped.length > 0 && <p className="conn-import-hint" data-testid="import-copy-dropped">
      {t('imp.copy.dropped', copy.dropped.map(item => item.name).join(', '))}</p>}
    {chosen && <fieldset disabled={disabled} aria-label={t('imp.copy.title', copy.name)}>
      <label><input type="radio" name="import-copy" checked={update} onChange={() => onUpdate(true)} />{t('imp.copy.update')}</label>
      <label><input type="radio" name="import-copy" checked={!update} onChange={() => onUpdate(false)} />{t('imp.copy.add')}</label>
    </fieldset>}
    {confirm && <label>
      <input type="checkbox" checked={confirmed} disabled={disabled} onChange={event => onConfirm(event.target.checked)} />
      {t('imp.copy.confirm')}
    </label>}
  </section>;
}
