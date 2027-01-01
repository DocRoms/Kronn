// KT-2202 — the workflow of an import is already here, known by the identity its export carries:
// update it or add another copy, and confirm before replacing what this Kronn changed.
import { useT } from '../lib/I18nContext';
import type { WorkflowImportCopy } from '../types/generated';
import './ConnectionImportRows.css';

export function ImportCopyChoice({ copy, chosen, update, onUpdate, confirm, confirmed, onConfirm, disabled }: {
  copy: WorkflowImportCopy;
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
    {!copy.updatable && <p className="conn-import-hint">{t('imp.copy.notUpdatable')}</p>}
    {chosen && copy.updatable && <fieldset disabled={disabled} aria-label={t('imp.copy.title', copy.name)}>
      <label><input type="radio" name="import-copy" checked={update} onChange={() => onUpdate(true)} />{t('imp.copy.update')}</label>
      <label><input type="radio" name="import-copy" checked={!update} onChange={() => onUpdate(false)} />{t('imp.copy.add')}</label>
    </fieldset>}
    {confirm && <label>
      <input type="checkbox" checked={confirmed} disabled={disabled} onChange={event => onConfirm(event.target.checked)} />
      {t('imp.copy.confirm')}
    </label>}
  </section>;
}
