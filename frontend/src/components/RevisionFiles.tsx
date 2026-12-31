// KT-2521 — the files of an Artifact that differ between an older revision and the present one.
import type { LivePageFile } from '../types/generated';
import { useT } from '../lib/I18nContext';

export function filesDiffer(older: LivePageFile[] = [], now: LivePageFile[] = []) {
  const present = new Map(now.map(file => [file.path, file.sha256]));
  const before = new Map(older.map(file => [file.path, file.sha256]));
  return [...new Set([...before.keys(), ...present.keys()])].sort().flatMap(path => {
    if (before.get(path) === present.get(path)) return [];
    const state = !before.has(path) ? 'added' as const : present.has(path) ? 'changed' as const : 'removed' as const;
    return [{ path, state }];
  });
}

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
