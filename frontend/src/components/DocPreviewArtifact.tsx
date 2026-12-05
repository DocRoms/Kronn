import { ExternalLink, FilePlus2, Loader2 } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { standaloneLivePageUrl } from '../lib/live-page-navigation';
import type { DocArtifact } from '../hooks/useDocArtifact';
import { Button } from './ui/Button';
import './DocPreviewArtifact.css';

/** The body of a previewed document's Artifact: the title form, the error,
 *  then the link to the page made. The card's footer starts it. */
export function DocPreviewArtifact({ artifact }: { artifact: DocArtifact }) {
  const { t } = useT();
  const { page, editing, title, setTitle, busy, error, create, cancel } = artifact;
  if (page) return <a className="doc-preview-download" href={standaloneLivePageUrl(page.id)} target="_blank" rel="noopener noreferrer">
    <ExternalLink size={12} />{t('disc.docArtifactOpen', page.title)}
  </a>;
  if (!editing && !error) return null;
  return <div className="doc-preview-artifact">
    {editing && <form onSubmit={event => { event.preventDefault(); void create(); }}>
      <label>{t('disc.docArtifactTitle')}<input autoFocus maxLength={200} value={title} disabled={busy} onChange={event => setTitle(event.target.value)} /></label>
      <Button size="sm" variant="ghost" disabled={busy} onClick={cancel}>{t('common.cancel')}</Button>
      <Button type="submit" size="sm" disabled={busy || !title.trim()} icon={busy ? <Loader2 className="spin" /> : <FilePlus2 />}>
        {t('disc.docArtifactConfirm')}
      </Button>
    </form>}
    {error && <p className="doc-preview-error" role="alert">{error}</p>}
  </div>;
}
