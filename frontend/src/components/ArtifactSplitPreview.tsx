import { useT } from '../lib/I18nContext';
import { formatBytes } from '../lib/weightFormat';
import type { LivePageSplit } from '../types/generated';
import './ArtifactSplitPreview.css';

/** What leaves the HTML and the data of an Artifact for files (KT-2076). */
export function ArtifactSplitPreview({ split, onData }: { split: LivePageSplit; onData: (move: boolean) => void }) {
  const { t, tp, locale } = useT();
  const size = (bytes: number) => formatBytes(bytes, locale);
  const moved = split.datasets.filter(dataset => dataset.files > 0);
  const kept = split.datasets.filter(dataset => dataset.raw_base64_bytes > 0);
  return (
    <div className="artifact-split">
      {split.files.length > 0 && (
        <section>
          <strong>{t('pages.split.html', size(split.html_before), size(split.html_after))}</strong>
          <ul>
            {split.files.map(file => <li key={file.path}><code>{file.path}</code><span>{size(file.size_bytes)}</span></li>)}
          </ul>
        </section>
      )}
      {moved.length > 0 && (
        <section>
          <strong>{t('pages.split.data')}</strong>
          <ul>
            {moved.map(dataset => (
              <li key={dataset.name}>
                <code>{dataset.name}</code>
                <span>{tp('pages.split.dataset', dataset.files, size(dataset.bytes_before), size(dataset.bytes_after))}</span>
              </li>
            ))}
          </ul>
          {split.files.length > 0 && (
            <label>
              <input type="checkbox" onChange={event => onData(event.target.checked)} />
              <span>{t('pages.split.moveData')}</span>
            </label>
          )}
        </section>
      )}
      {split.files.filter(file => file.raw_base64_bytes > 0).map(file => (
        <p key={file.path}>{t('pages.split.raw', file.path, size(file.raw_base64_bytes))}</p>
      ))}
      {kept.map(dataset => (
        <p key={dataset.name}>{t('pages.split.raw', dataset.name, size(dataset.raw_base64_bytes))}</p>
      ))}
    </div>
  );
}
