import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { Box, Grid3x3, Moon, Rotate3d, RotateCcw, Sun, X } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { drawStill, GlbError, problemOf, readGlb, STILL_BYTES, trianglesOf, trianglesOfHead, VIEW_BYTES, type GlbProblem } from '../lib/glb';
import type { ModelScene } from '../lib/modelScene';
import { Button } from './ui/Button';
import './ModelPreview.css';

/** The file, its size checked before it is read in memory. */
async function fileOf(url: string): Promise<Blob> {
  const file = await (await fetch(url)).blob();
  if (file.size > VIEW_BYTES) throw new GlbError('tooLarge');
  return file;
}

/** A still picture of the model with its triangles, drawn without the 3D engine. */
export function ModelStill({ url, onProblem }: { url: string | null; onProblem?: (problem: GlbProblem) => void }) {
  const { tp, locale } = useT();
  const canvas = useRef<HTMLCanvasElement>(null);
  const [read, setRead] = useState<{ url: string; triangles: number | null; drawn: boolean } | null>(null);
  const report = useRef(onProblem);
  useEffect(() => { report.current = onProblem; });
  useEffect(() => {
    if (!url) return;
    let gone = false;
    void (async () => {
      let triangles: number | null = null;
      try {
        const file = await fileOf(url);
        if (file.size > STILL_BYTES) {
          triangles = await trianglesOfHead(file);
          if (!gone) setRead({ url, triangles, drawn: false });
          return;
        }
        const glb = readGlb(await file.arrayBuffer());
        triangles = trianglesOf(glb);
        if (!gone) setRead({ url, triangles, drawn: false });
        if (gone || !canvas.current) return;
        // The tile appears first: drawing holds the page for a moment.
        await new Promise(resolve => setTimeout(resolve, 0));
        if (gone || !canvas.current) return;
        await drawStill(glb, canvas.current);
        if (!gone) setRead({ url, triangles, drawn: true });
      } catch (error) {
        // Counted but not drawn: only the picture is missing, the view may still open.
        if (!gone && triangles === null) report.current?.(problemOf(error));
      }
    })();
    return () => { gone = true; };
  }, [url]);
  const now = read?.url === url ? read : null;
  return (
    <span className="model-still">
      <canvas ref={canvas} width={480} height={360} hidden={!now?.drawn} aria-hidden="true" />
      {!now?.drawn && <Box size={32} aria-hidden="true" />}
      {now?.triangles != null && (
        <span className="model-still-facts">{tp('model.triangles', now.triangles, now.triangles.toLocaleString(locale))}</span>
      )}
    </span>
  );
}

/** One view at a time: opening another closes this one. */
let closeOpen: (() => void) | null = null;

const TURN = Math.PI / 18;
const KEYS: Record<string, [number, number, number]> = {
  ArrowLeft: [-TURN, 0, 1], ArrowRight: [TURN, 0, 1], ArrowUp: [0, TURN, 1], ArrowDown: [0, -TURN, 1],
  '+': [0, 0, 0.85], '=': [0, 0, 0.85], '-': [0, 0, 1.18],
};

function ModelView({ url, name, onClose, onProblem }: {
  url: string; name: string; onClose: () => void; onProblem: (problem: GlbProblem) => void;
}) {
  const { t, locale } = useT();
  const host = useRef<HTMLDivElement>(null);
  const [scene, setScene] = useState<ModelScene | null>(null);
  const [dark, setDark] = useState(() => getComputedStyle(document.documentElement).colorScheme.includes('dark'));
  const [edges, setEdges] = useState(false);
  const act = useRef({ onClose, onProblem });
  useEffect(() => { act.current = { onClose, onProblem }; });

  useEffect(() => {
    closeOpen?.();
    const close = () => act.current.onClose();
    closeOpen = close;
    let gone = false;
    let opened: ModelScene | null = null;
    void (async () => {
      try {
        const [{ openModel }, bytes] = await Promise.all([import('../lib/modelScene'), fileOf(url).then(file => file.arrayBuffer())]);
        if (gone || !host.current) return;
        const made = await openModel(host.current, bytes, () => act.current.onProblem('noWebgl'));
        if (gone) {
          made.close();
          return;
        }
        opened = made;
        setScene(made);
        host.current.focus();
      } catch (error) {
        if (!gone) act.current.onProblem(problemOf(error));
      }
    })();
    return () => {
      gone = true;
      opened?.close();
      if (closeOpen === close) closeOpen = null;
    };
  }, [url]);
  useEffect(() => { scene?.setBackground(dark ? 'dark' : 'light'); }, [scene, dark]);
  useEffect(() => { scene?.setEdges(edges); }, [scene, edges]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const step = KEYS[event.key];
    if (!scene || (!step && event.key !== '0')) return;
    // The gallery behind also listens to the arrows.
    event.preventDefault();
    event.stopPropagation();
    if (step) scene.move(...step);
    else scene.reset();
  };
  const length = (value: number) => value.toLocaleString(locale, { maximumSignificantDigits: 3 });
  return (
    <div className="model-view">
      <div
        ref={host} className="model-view-stage" tabIndex={0} role="application"
        aria-label={t('model.viewOf', name)} aria-describedby="model-view-keys" aria-busy={!scene}
        onKeyDown={onKeyDown}
      />
      <div className="model-view-bar">
        <Button size="sm" icon={dark ? <Sun size={14} /> : <Moon size={14} />} onClick={() => setDark(!dark)}>
          {t(dark ? 'model.lightBackground' : 'model.darkBackground')}
        </Button>
        <Button size="sm" icon={<Grid3x3 size={14} />} aria-pressed={edges} disabled={!scene} onClick={() => setEdges(!edges)}>
          {t('model.edges')}
        </Button>
        <Button size="sm" icon={<RotateCcw size={14} />} disabled={!scene} onClick={() => scene?.reset()}>{t('model.reset')}</Button>
        <Button size="sm" icon={<X size={14} />} onClick={onClose}>{t('model.close')}</Button>
        {scene && <span className="model-view-size">{t('model.dimensions', ...scene.size.map(length))}</span>}
      </div>
      <p id="model-view-keys" className="model-view-keys">{t('model.keys')}</p>
    </div>
  );
}

/** A model: its still picture, and the view to turn it once asked for. */
export function ModelPreview({ url, name, failed = false, problem: known }: {
  url: string | null; name: string; failed?: boolean; problem?: GlbProblem | undefined;
}) {
  const { t } = useT();
  const [open, setOpen] = useState(false);
  const [problem, setProblem] = useState<GlbProblem | null>(null);
  const shown = known ?? (failed ? 'broken' : problem);
  const stop = (next: GlbProblem) => {
    setOpen(false);
    setProblem(next);
  };
  return (
    <div className="model-preview">
      {open && url
        ? <ModelView url={url} name={name} onClose={() => setOpen(false)} onProblem={stop} />
        : <ModelStill url={url} onProblem={setProblem} />}
      {shown && (
        <p className="model-preview-problem" role="alert">
          {t(`model.problem.${shown}`)}{' '}
          {url && <a href={url} download={name}>{t('model.download')}</a>}
        </p>
      )}
      {!open && !shown && (
        <Button icon={<Rotate3d size={14} />} disabled={!url} onClick={() => setOpen(true)}>{t('model.open')}</Button>
      )}
    </div>
  );
}
