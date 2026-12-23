import { useT } from '../lib/I18nContext';
import { keptFieldsIn, redactedFieldLabel, valuePlace } from '../lib/redactedFields';

/** KT-2580 — said before an import: the file holds values its author kept in
 *  clear. It names their places, never the values. */
export function KeptFieldsNote({ content, className }: { content: string; className: string }) {
  const { t } = useT();
  const kept = keptFieldsIn(content);
  if (kept.length === 0) return null;
  return (
    <div className={className} role="note" data-testid="import-kept-fields">
      <strong>{t('imp.keptTitle')}</strong>
      <p className="text-sm text-muted">{t('imp.keptHint')}</p>
      <ul className="text-sm">
        {kept.map((field, row) => (
          <li key={`${field.resource_id}:${field.field}:${row}`} title={field.field}>
            {redactedFieldLabel(field.field, t)} · {valuePlace(field, t)}
          </li>
        ))}
      </ul>
    </div>
  );
}
