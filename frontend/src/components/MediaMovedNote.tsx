// KT-2758 — a result made by another source than the one it was asked on says so.
import { useT } from '../lib/I18nContext';
import { subjectName } from '../lib/strongActions';

/** A connection by its name when this page knows it. */
function sourceName(id: string): string {
  return id === 'local:comfyui' ? 'ComfyUI' : subjectName('connection', id) ?? id;
}

export function MediaMovedNote({ from, model }: { from: string[]; model: string }) {
  const { t } = useT();
  return (
    <p className="disc-media-msg-source">
      {t('disc.media.moved', from.map(sourceName).join(', '), model)}
    </p>
  );
}
