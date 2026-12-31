import { useState } from 'react';
import { X } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import type { LivePageDocument } from '../hooks/useLivePageDocument';
import { MAX_STYLE_ASSETS, type PageFileProblem } from '../lib/live-page-files';
import { IconButton } from './ui/IconButton';
import './LivePageFileNotice.css';

const megabytes = (bytes: number) => (bytes / 1024 / 1024).toFixed(1);

/** What the Artifact asked for and did not get, over its frame; nothing when all is there. */
export function LivePageFileNotice({ page }: { page: LivePageDocument }) {
  const { t } = useT();
  const [hidden, setHidden] = useState<readonly PageFileProblem[] | null>(null);
  if (page.loading) return <div className="live-page-file-notice" role="status">{t('pages.files.loading')}</div>;
  if (page.problems.length === 0 || hidden === page.problems) return null;
  return (
    <div className="live-page-file-notice" role="status" data-testid="live-page-file-notice">
      <ul>
        {page.problems.map(({ kind, path, size }) => (
          <li key={kind + path}>
            {kind === 'styles_too_large'
              ? t('pages.files.stylesTooLarge', path, megabytes(size ?? 0), megabytes(MAX_STYLE_ASSETS))
              : t(kind === 'missing' ? 'pages.files.missing' : 'pages.files.unreadable', path)}
          </li>
        ))}
      </ul>
      <IconButton icon={<X />} label={t('pages.files.hideNotice')} onClick={() => setHidden(page.problems)} />
    </div>
  );
}
