import { useEffect, useRef, useState } from 'react';
import { Box, FileText, ImageOff, Music } from 'lucide-react';
import { assets as assetsApi } from '../../lib/api';
import { MediaPlayer } from '../MediaPlayer';
import { ModelPreview, ModelStill } from '../ModelPreview';
import { STILL_BYTES, VIEW_BYTES } from '../../lib/glb';
import { useT } from '../../lib/I18nContext';
import { assetKind } from '../../lib/mediaKind';
import type { Asset } from '../../types/generated';
import { scrollRoot } from '../../lib/scrollRoot';

/** The file's bytes as an object URL. A plain `src` cannot carry the auth header. */
function useAssetUrl(id: string, wanted: boolean): { url: string | null; failed: boolean } {
  const [state, setState] = useState<{ id: string; url: string | null; failed: boolean }>({ id, url: null, failed: false });
  useEffect(() => {
    if (!wanted) return;
    let url: string | null = null;
    let gone = false;
    assetsApi.content(id)
      .then(blob => {
        if (gone) return;
        url = URL.createObjectURL(blob);
        setState({ id, url, failed: false });
      })
      .catch(() => { if (!gone) setState({ id, url: null, failed: true }); });
    return () => {
      gone = true;
      if (url) URL.revokeObjectURL(url);
    };
  }, [id, wanted]);
  return state.id === id ? state : { url: null, failed: false };
}

const ICONS = { image: ImageOff, video: FileText, audio: Music, model: Box, file: FileText };

/** A tile's picture, read only once the tile comes near the screen. */
export function AssetThumb({ asset }: { asset: Asset }) {
  const kind = assetKind(asset);
  const frame = useRef<HTMLSpanElement>(null);
  const [near, setNear] = useState(typeof IntersectionObserver === 'undefined');
  useEffect(() => {
    if (near || !frame.current) return;
    const watch = new IntersectionObserver(entries => {
      if (entries.some(entry => entry.isIntersecting)) setNear(true);
    }, { root: scrollRoot(frame.current), rootMargin: '300px' });
    watch.observe(frame.current);
    return () => watch.disconnect();
  }, [near]);
  const shown = kind === 'image' || kind === 'video' || (kind === 'model' && asset.size <= STILL_BYTES);
  const { url, failed } = useAssetUrl(asset.id, near && shown);
  const Icon = ICONS[kind];
  return (
    <span className="asset-thumb" ref={frame} data-kind={kind} data-loading={shown && !url && !failed || undefined}>
      {url && kind === 'image' && <img src={url} alt="" />}
      {url && kind === 'video' && <video src={url} muted preload="metadata" />}
      {kind === 'model' && shown && !failed && <ModelStill url={url} />}
      {(!shown || failed) && <Icon size={32} aria-hidden="true" />}
    </span>
  );
}

/** The file itself, in its detail panel. */
export function AssetPreview({ asset, unavailable }: { asset: Asset; unavailable: string }) {
  const { t } = useT();
  const kind = assetKind(asset);
  const shown = kind !== 'file';
  const { url, failed } = useAssetUrl(asset.id, shown && !(kind === 'model' && asset.size > VIEW_BYTES));
  if (failed) return <p className="asset-preview-none" role="status">{unavailable}</p>;
  if (!shown) {
    const Icon = ICONS[kind];
    return <div className="asset-preview"><Icon size={48} aria-hidden="true" /></div>;
  }
  if (kind === 'model') return <div className="asset-preview"><ModelPreview url={url} name={asset.name} problem={asset.size > VIEW_BYTES ? 'tooLarge' : undefined} /></div>;
  return (
    <div className="asset-preview" aria-busy={!url || undefined}>
      {url && kind === 'image' && <img src={url} alt={asset.description || asset.name} />}
      {url && kind === 'video' && <MediaPlayer src={url} filename={asset.name} t={t} />}
      {url && kind === 'audio' && <audio src={url} controls aria-label={asset.name} />}
    </div>
  );
}
