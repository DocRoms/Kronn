// KT-2202 — the README of an export may hold text people wrote: it is kept with the copy and leaves
// again with its next export, so the import says so first.
import { useT } from '../lib/I18nContext';
import { ownReadmeText } from '../lib/exportFiles';

export function ImportReadmeNote({ content, className }: { content: string; className?: string }) {
  const { t } = useT();
  const text = ownReadmeText(content);
  if (!text) return null;
  return <details className={className} data-testid="import-readme-note">
    <summary>{t('imp.readmeText')}</summary>
    <pre>{text}</pre>
  </details>;
}
