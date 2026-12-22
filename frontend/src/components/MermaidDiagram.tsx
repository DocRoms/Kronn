/**
 * 0.8.3 (#289) — Mermaid renderer.
 *
 * Renders a `mermaid` fenced block visually. Used by:
 *   - AiDocViewer (sequence diagrams in docs/architecture/sequences/*.md)
 *   - MessageBubble (agent output that happens to include a mermaid block)
 *
 * Failure modes are explicit: invalid syntax → fall back to the raw
 * source inside a `<pre>` with a small notice. Empty source → render
 * nothing (caller can decide what to show).
 *
 * The `mermaid` library is loaded dynamically (lazy import) so the
 * initial bundle stays light — only mounted when the user actually
 * opens a doc that contains a diagram.
 */
import { useEffect, useRef, useState, useId, memo, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { ChevronDown, ChevronRight, AlertTriangle, Maximize2, Minus, Plus, Printer, X } from 'lucide-react';
import { useT } from '../lib/I18nContext';
import { sanitizeMermaidSource } from '../lib/mermaidSanitize';
import { DARK_THEMES } from '../styles/darkThemes';
import './MermaidDiagram.css';

interface MermaidDiagramProps {
  /** Raw mermaid source (without the opening ```mermaid / closing ``` fence). */
  source: string;
}

const MIN_ZOOM = 50;
const MAX_ZOOM = 250;
const ZOOM_STEP = 25;

function zoomStyle(zoom: number): CSSProperties {
  return { '--kronn-mermaid-zoom': `${zoom}%` } as CSSProperties;
}

type MermaidTheme = 'neutral' | 'dark';

/** Mermaid's `neutral` draws dark ink on a transparent ground: unreadable on
 *  a dark app theme, so those get Mermaid's own `dark` theme. */
function currentMermaidTheme(): MermaidTheme {
  const dataTheme = document.documentElement.getAttribute('data-theme');
  return DARK_THEMES.has(dataTheme ?? '') ? 'dark' : 'neutral';
}

/** Follows the app theme, so a theme switch redraws the open diagrams. */
function useMermaidTheme(): MermaidTheme {
  const [theme, setTheme] = useState<MermaidTheme>(currentMermaidTheme);
  useEffect(() => {
    const observer = new MutationObserver(() => setTheme(currentMermaidTheme()));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    return () => observer.disconnect();
  }, []);
  return theme;
}

// The module loader already caches successful imports. Keeping a rejected
// promise here would break every subsequent diagram until a full reload.
function getMermaid(theme: MermaidTheme) {
  return import('mermaid').then(({ default: mermaid }) => {
    mermaid.initialize({
      startOnLoad: false,
      theme,
      // Disable user-supplied click bindings — security guard against
      // a malicious mermaid block injecting JS via `click <id> "javascript:…"`.
      securityLevel: 'strict',
      // Mermaid's default parse-error path draws a full-size diagnostic SVG
      // in its temporary body container before rejecting. Depending on the
      // parser failure, that temporary node can outlive the render and leak
      // "Syntax error in text · mermaid version …" at the bottom of the
      // whole application. We own the local fallback below, so ask Mermaid
      // to throw without rendering its global error document.
      suppressErrorRendering: true,
      // Bigger fonts — the default 14px is unreadable on dense graphs.
      themeVariables: { fontSize: '15px' },
    });
    return mermaid;
  });
}

// Wrapped in `memo` so an unrelated parent re-render (e.g. Dashboard's
// 3s `auditStatusAll` polling that re-renders the project list while
// the user is in AiDocViewer) does NOT unmount + remount this
// component — which would reset the `fullscreen` useState back to
// false and make the overlay disappear "by itself" every 3 seconds.
// 0.8.3 user bug report.
function MermaidDiagramImpl({ source }: MermaidDiagramProps) {
  const { t } = useT();
  const containerRef = useRef<HTMLDivElement>(null);
  const fullscreenRef = useRef<HTMLDivElement>(null);
  // Stable element id for the mermaid render call (mermaid uses it to
  // namespace internal CSS rules; collisions on the same page would
  // leak styles between diagrams).
  const id = useId().replace(/:/g, '-');
  const [renderResult, setRenderResult] = useState<{
    source: string;
    error: {
      key: 'mermaid.loadError' | 'mermaid.parseError' | 'mermaid.renderError';
      details: string;
    } | null;
  } | null>(null);
  const [showSource, setShowSource] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [zoom, setZoom] = useState(100);
  // Cached SVG markup. Stored so we can re-inject it into the
  // fullscreen overlay's DOM node when the user toggles fullscreen
  // (the inline container's innerHTML is the source of truth).
  const svgMarkupRef = useRef<string>('');
  const theme = useMermaidTheme();

  useEffect(() => {
    let cancelled = false;
    if (!source.trim()) return;

    // Streaming guard: while an agent is still writing the message,
    // the markdown can arrive with an opening ```mermaid fence and no
    // closing fence yet — the upstream `pre` interceptor still hands
    // us the partial body. Mermaid v11 renders such input as an error
    // SVG ("Syntax error in text · mermaid version 11.15.0") that
    // gets injected via innerHTML. Heuristic: a valid diagram source
    // must start with a known Mermaid root keyword. If it doesn't,
    // skip the render altogether — the surrounding block will hide
    // automatically since `error` stays null and the containerRef
    // is empty until the next valid source.
    const head = source.trimStart().split(/[\s\n]/, 1)[0] ?? '';
    const validRoots = [
      'flowchart', 'graph', 'sequenceDiagram', 'classDiagram',
      'stateDiagram', 'stateDiagram-v2', 'erDiagram', 'journey',
      'gantt', 'pie', 'gitGraph', 'C4Context', 'C4Container',
      'C4Component', 'C4Dynamic', 'C4Deployment', 'requirementDiagram',
      'mindmap', 'timeline', 'sankey-beta', 'xychart-beta',
      'block-beta', 'packet-beta',
    ];
    if (!validRoots.some(root => head === root || head.startsWith(root))) {
      // Not a valid Mermaid root — likely a streaming-in-progress
      // chunk or a mis-tagged code block. Leave the container empty
      // (the source toggle still works if the user wants to see why).
      return;
    }

    void (async () => {
      let loaded = false;
      try {
        const mermaid = await getMermaid(theme);
        loaded = true;
        if (cancelled) return;
        // `render` returns `{ svg, bindFunctions? }`. We inline the SVG
        // and don't wire bindFunctions because securityLevel:'strict'
        // disables interactive bindings anyway.
        // Heal reserved-keyword participant aliases (e.g. `Alt`) before the
        // parse — see lib/mermaidSanitize. No-op when there's no collision.
        const { svg } = await mermaid.render(`kronn-mmd-${id}`, sanitizeMermaidSource(source));
        if (cancelled) return;
        // Mermaid v11 stopped reliably throwing on parse errors and
        // returns an *error SVG* instead ("Syntax error in text"
        // followed by `mermaid version X.Y.Z`). Detect it and route
        // through our own fallback so the user gets the same UX as
        // a thrown error (notice + raw source) instead of mermaid's
        // ugly inline error glyph.
        if (svg.includes('aria-roledescription="error"') || /Syntax error in (text|graph)/i.test(svg)) {
          setRenderResult({
            source,
            error: { key: 'mermaid.parseError', details: 'Mermaid returned a syntax error SVG.' },
          });
          return;
        }
        svgMarkupRef.current = svg;
        if (containerRef.current) {
          containerRef.current.innerHTML = svg;
        }
        // An open fullscreen view follows a streamed source or a theme switch.
        if (fullscreenRef.current) {
          fullscreenRef.current.innerHTML = svg;
        }
        setRenderResult({ source, error: null });
      } catch (e) {
        if (cancelled) return;
        const details = e instanceof Error ? e.message : String(e);
        // Mermaid also imports individual diagram engines during render.
        const loadFailed = !loaded || /dynamically imported module|importing a module script failed|loading chunk|error loading dynamically/i.test(details);
        // Mermaid 13 throws a MermaidError coded SYNTAX whose message only
        // says "Error at line N, column M: …".
        const syntax = (e as { code?: unknown } | null)?.code === 'SYNTAX'
          || /parse error|syntax error|lexical error/i.test(details);
        const key = loadFailed ? 'mermaid.loadError' : syntax ? 'mermaid.parseError' : 'mermaid.renderError';
        setRenderResult({ source, error: { key, details } });
      }
    })();

    return () => { cancelled = true; };
  }, [source, id, theme]);

  const error = renderResult?.source === source ? renderResult.error : null;

  // Inject the cached SVG into the fullscreen overlay when it opens.
  // useEffect rather than `dangerouslySetInnerHTML` so we can also
  // close on Escape without re-rendering the underlying SVG (which
  // would force a full mermaid.render() round-trip).
  useEffect(() => {
    if (fullscreen && fullscreenRef.current && svgMarkupRef.current) {
      fullscreenRef.current.innerHTML = svgMarkupRef.current;
    }
  }, [fullscreen]);

  // Escape closes fullscreen.
  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setFullscreen(false);
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [fullscreen]);

  /**
   * Print the diagram by opening a tiny popup window with just the
   * SVG (no chrome, no nav), kicking the browser's print dialog, and
   * closing the popup after the user hits OK/Cancel.
   *
   * Why a popup over `window.print()` on the main doc + `@media print`:
   * the main doc has 100+ unrelated DOM nodes that would all need
   * print-suppression rules. A popup with literally one SVG inside
   * is simpler, more reliable across browsers, and trivially scales
   * the diagram to fit the page (CSS in the popup is fully isolated).
   */
  const handlePrint = async () => {
    if (!svgMarkupRef.current) return;
    // Opened before any await: a popup needs the click.
    const win = window.open('', '_blank', 'width=900,height=700');
    if (!win) return; // popup blocker — nothing we can do; user must allow popups
    let svg = svgMarkupRef.current;
    if (theme === 'dark') {
      // Paper is white: a diagram drawn for a dark theme is redrawn in dark ink.
      // The directive sets this drawing only, never the diagrams on screen.
      try {
        const mermaid = await getMermaid(theme);
        const ink = `%%{init: {"theme": "neutral"}}%%\n${sanitizeMermaidSource(source)}`;
        svg = (await mermaid.render(`kronn-mmd-${id}-print`, ink)).svg;
      } catch {
        win.close();
        return;
      }
      if (win.closed) return;
    }
    win.document.write(`<!DOCTYPE html>
<html lang="${document.documentElement.lang || 'fr'}">
<head>
<meta charset="utf-8">
<title>Kronn — Diagramme</title>
<style>
  html, body { margin: 0; padding: 24px; background: white; }
  svg { max-width: 100%; height: auto; display: block; margin: 0 auto; }
  @media print {
    @page { margin: 12mm; }
    body { padding: 0; }
  }
</style>
</head>
<body>${svg}<script>window.addEventListener('load',()=>{setTimeout(()=>{window.print();},100);});</script></body>
</html>`);
    win.document.close();
  };

  const zoomOut = () => setZoom(value => Math.max(MIN_ZOOM, value - ZOOM_STEP));
  const zoomIn = () => setZoom(value => Math.min(MAX_ZOOM, value + ZOOM_STEP));

  const zoomControls = (mode: 'inline' | 'fullscreen') => (
    <div
      className="kronn-mermaid-zoom-controls"
      role="group"
      aria-label={t('mermaid.zoomControls')}
      data-mode={mode}
    >
      <button
        type="button"
        className="kronn-mermaid-zoom-btn"
        onClick={zoomOut}
        disabled={zoom <= MIN_ZOOM}
        aria-label={t('mermaid.zoomOut')}
        title={t('mermaid.zoomOut')}
      >
        <Minus size={13} />
      </button>
      <button
        type="button"
        className="kronn-mermaid-zoom-level"
        onClick={() => setZoom(100)}
        aria-label={`${t('mermaid.resetZoom')} — ${zoom}%`}
        title={t('mermaid.resetZoom')}
      >
        {zoom}%
      </button>
      <button
        type="button"
        className="kronn-mermaid-zoom-btn"
        onClick={zoomIn}
        disabled={zoom >= MAX_ZOOM}
        aria-label={t('mermaid.zoomIn')}
        title={t('mermaid.zoomIn')}
      >
        <Plus size={13} />
      </button>
    </div>
  );

  if (!source.trim()) return null;

  return (
    <div className="kronn-mermaid">
      {error ? (
        <div className="kronn-mermaid-error">
          <p>
            <AlertTriangle size={12} /> {t(error.key)}
            {error.key === 'mermaid.loadError' && (
              <button type="button" className="kronn-mermaid-action-btn" onClick={() => window.location.reload()}>
                {t('mermaid.reloadPage')}
              </button>
            )}
          </p>
          <details>
            <summary>{t('mermaid.errorDetails')}</summary>
            <pre>{error.details}</pre>
          </details>
          <pre className="kronn-mermaid-source-fallback">{source}</pre>
        </div>
      ) : (
        <>
          <div className="kronn-mermaid-viewport" data-testid="mermaid-inline-viewport">
            <div
              ref={containerRef}
              className="kronn-mermaid-svg"
              style={zoomStyle(zoom)}
            />
          </div>
          <div className="kronn-mermaid-actions">
            {zoomControls('inline')}
            <button
              type="button"
              className="kronn-mermaid-action-btn"
              onClick={() => setFullscreen(true)}
              title={t('mermaid.fullscreen')}
              aria-label={t('mermaid.fullscreen')}
            >
              <Maximize2 size={12} /> {t('mermaid.fullscreen')}
            </button>
            <button
              type="button"
              className="kronn-mermaid-action-btn"
              onClick={handlePrint}
              title={t('mermaid.print')}
              aria-label={t('mermaid.print')}
            >
              <Printer size={12} /> {t('mermaid.print')}
            </button>
            <button
              type="button"
              className="kronn-mermaid-source-toggle"
              onClick={() => setShowSource(s => !s)}
              aria-expanded={showSource}
            >
              {showSource ? <ChevronDown size={10} /> : <ChevronRight size={10} />}
              {t(showSource ? 'mermaid.hideSource' : 'mermaid.showSource')}
            </button>
          </div>
          {showSource && (
            <pre className="kronn-mermaid-source">{source}</pre>
          )}
          {fullscreen && createPortal(
            // 0.8.3 — rendered via Portal on document.body so the
            // overlay survives even if a parent in the markdown
            // subtree happens to remount. The Portal node lives
            // outside the AiDocViewer / MessageBubble subtree;
            // React only unmounts it when THIS component unmounts.
            //
            // Outside-click closes the overlay. The inner content
            // stops propagation so clicking the diagram itself stays
            // open (otherwise dragging a small zoomed-out area would
            // dismiss accidentally).
            <div
              className="kronn-mermaid-fullscreen-overlay"
              onClick={() => setFullscreen(false)}
              role="dialog"
              aria-modal="true"
              aria-label={t('mermaid.fullscreen')}
            >
              <div
                className="kronn-mermaid-fullscreen-content"
                onClick={e => e.stopPropagation()}
              >
                <div className="kronn-mermaid-fullscreen-toolbar">
                  {zoomControls('fullscreen')}
                  <button
                    type="button"
                    className="kronn-mermaid-fullscreen-close"
                    onClick={() => setFullscreen(false)}
                    aria-label={t('mermaid.closeFullscreen')}
                  >
                    <X size={20} />
                  </button>
                </div>
                <div
                  className="kronn-mermaid-fullscreen-viewport"
                  data-testid="mermaid-fullscreen-viewport"
                >
                  <div
                    ref={fullscreenRef}
                    className="kronn-mermaid-fullscreen-svg"
                    style={zoomStyle(zoom)}
                  />
                </div>
              </div>
            </div>,
            document.body
          )}
        </>
      )}
    </div>
  );
}

// Memo gate: re-render only when `source` actually changes string.
// Unrelated parent state updates (audit polling, project refetch, etc.)
// will hit the cache and leave the inner state intact.
export const MermaidDiagram = memo(MermaidDiagramImpl, (prev, next) => prev.source === next.source);
