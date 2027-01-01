// KT-2313 — what an update's file no longer holds: kept here, each one the person's to delete.
import { useState } from 'react';
import { Trash2 } from 'lucide-react';
import { pages, quickApis, quickExecs, quickPrompts, workflows } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { isStrongDeclined } from '../lib/strongConfirm';
import { userError } from '../lib/userError';
import { Button } from './ui/Button';
import { useConfirm } from './ui/useConfirm';
import type { ArtifactResourceKind, ImportDropped as Dropped } from '../types/generated';
import './ConnectionImportRows.css';

const REMOVE: Record<ArtifactResourceKind, (id: string) => Promise<unknown>> = {
  artifact: id => pages.delete(id),
  workflow: id => workflows.delete(id),
  quick_prompt: id => quickPrompts.delete(id),
  quick_api: id => quickApis.delete(id),
  quick_exec: id => quickExecs.delete(id),
};

export function ImportDropped({ items }: { items: Dropped[] }) {
  const { t } = useT();
  const { confirm, dialog } = useConfirm();
  const [deleted, setDeleted] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (items.length === 0) return null;
  const remove = async (item: Dropped) => {
    const label = t('imp.dropped.delete', item.name);
    if (!(await confirm({ title: `${label} ?`, confirmLabel: label, tone: 'danger' }))) return;
    setBusy(true); setError(null);
    try {
      await REMOVE[item.kind](item.id);
      setDeleted(previous => [...previous, item.id]);
    } catch (cause) { if (!isStrongDeclined(cause)) setError(userError(cause)); }
    finally { setBusy(false); }
  };
  return <section className="conn-import-followups" data-testid="import-dropped">
    <strong>{t('imp.dropped.title')}</strong>
    <ul>{items.map(item => <li key={item.id}>
      {item.name} · {t(`pages.import.kind.${item.kind}`)}{' '}
      {deleted.includes(item.id) ? <small>{t('imp.dropped.deleted')}</small>
        : <Button size="sm" variant="danger" icon={<Trash2 size={12} />} disabled={busy}
          aria-label={t('imp.dropped.delete', item.name)} onClick={() => { void remove(item); }}>{t('common.delete')}</Button>}
    </li>)}</ul>
    {error && <p role="alert">{error}</p>}
    {dialog}
  </section>;
}
