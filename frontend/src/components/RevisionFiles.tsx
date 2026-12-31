// KT-2521 — the files of an Artifact that differ between an older revision and the present one.
import type { LivePageFile } from '../types/generated';
import { filesDiffer } from '../lib/live-page-files';
import { useT } from '../lib/I18nContext';

export function RevisionFiles({ older, now, revision }: { older: LivePageFile[] | undefined; now: LivePageFile[] | undefined; revision: number }) {
  const { t } = useT();
  const files = filesDiffer(older, now);
  if (!files.length) return null;
  return (
    <section className="live-pages-revision-files" aria-label={t('pages.files.title')}>
      <strong>{t('pages.files.title')}</strong>
      <ul>
        {files.map(({ path, state }) => <li key={path}><code>{path}</code> <span>{t(`pages.files.${state}`, revision)}</span></li>)}
      </ul>
    </section>
  );
}
