import { lazy, Suspense, useState, useEffect, useCallback, useMemo, useRef, type ReactNode, type CSSProperties, type ComponentPropsWithoutRef } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import rehypeRaw from 'rehype-raw';
import rehypeSanitize, { defaultSchema } from 'rehype-sanitize';
import { projects as projectsApi, getApiBase } from '../lib/api';
import { changedScopes } from '../lib/driftText';
import type { AiFileNode, DriftSection } from '../types/generated';
import { refusalWithFallback } from '../lib/userError';
import { useT } from '../lib/I18nContext';
import { rehypeRewriteDocImages } from '../lib/docImageRewrite';
import { MermaidDiagram } from './MermaidDiagram';
import { DocHeading, DocLink } from './DocLink';
import { buildDocIndex, DocLinkContext, findDocHeading, type DocLinkTarget } from '../lib/docLinks';
import { onActivationKey } from '../lib/keyboardActivation';
import { useDialogFocus } from '../hooks/useDialogFocus';
import './AiDocViewer.css';
import {
  ChevronRight, ChevronDown, ChevronUp,
  FileText, Folder, Loader2, Search, MessageSquare, X, AlertTriangle, ArrowLeft,
} from 'lucide-react';

const SourceCodeViewer = lazy(() => import('./SourceCodeViewer').then(m => ({ default: m.SourceCodeViewer })));
const DOC_HISTORY_LIMIT = 20;

type LinkNotice = { kind: 'missing' | 'outside'; target: string };

interface AiDocViewerProps {
  projectId: string;
  onDiscussFile?: (filePath: string) => void;
  /** Optional folder prefix to auto-expand on mount, e.g. `docs/tech-debt`.
   *  Used when the user clicks the TD badge on the ProjectCard — the
   *  viewer opens with the tech-debt folder unfolded so the user lands
   *  one click away from the items. Path may include or omit the
   *  trailing slash. */
  initialExpandFolder?: string;
  /** Optional banner rendered above the toolbar. Used to surface state-
   *  aware guidance ("run the audit", "validate to finalize", etc.).
   *  Free-form so the caller controls icon + tone. */
  banner?: React.ReactNode;
  /** Drift facts for the selected doc; the explanation opens the shared verifier. */
  staleSections?: DriftSection[];
  onOpenDocState?: () => void;
}

export function AiDocViewer(props: AiDocViewerProps) {
  return <AiDocViewerProject key={`${props.projectId}:${props.initialExpandFolder ?? ''}`} {...props} />;
}

interface DocContentResult {
  projectId: string;
  path: string;
  content: string | null;
  failure?: { cause: unknown };
}

interface DocSearchResult {
  projectId: string;
  query: string;
  matches: Map<string, number>;
  failure?: { cause: unknown };
}

const EMPTY_DOC_SEARCH_RESULTS = new Map<string, number>();

function AiDocViewerProject({ projectId, onDiscussFile, initialExpandFolder, banner, staleSections, onOpenDocState }: AiDocViewerProps) {
  const { t, tp } = useT();
  const [tree, setTree] = useState<AiFileNode[]>([]);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [contentResult, setContentResult] = useState<DocContentResult | null>(null);
  const [treeLoading, setTreeLoading] = useState(true);
  const [treeError, setTreeError] = useState<{ cause: unknown } | null>(null);
  // Seed the expanded-dirs set so the legacy `ai/` root opens by default
  // (back-compat with pre-0.7.1 projects). When `initialExpandFolder` is
  // passed, we add every prefix path of that folder (`docs`, `docs/tech-debt`,
  // etc.) so the path is visibly unfolded in the tree even if the user
  // hasn't clicked any folder yet.
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(() => {
    // Seed the docs root(s) so the folder opens expanded by default —
    // post-0.8.6 the backend wraps the tree in an explicit `docs/` (or
    // `doc/`/`ai/`) node, and we want its top-level contents visible at
    // a glance rather than behind a closed folder.
    const seed = new Set<string>(['ai', 'doc', 'docs']);
    if (initialExpandFolder) {
      const parts = initialExpandFolder.replace(/\/$/, '').split('/');
      for (let i = 1; i <= parts.length; i++) {
        seed.add(parts.slice(0, i).join('/'));
      }
    }
    return seed;
  });

  // Search state
  const [searchQuery, setSearchQuery] = useState('');
  const [searchResult, setSearchResult] = useState<DocSearchResult | null>(null);
  const [currentMatchIdx, setCurrentMatchIdx] = useState(0);
  const contentRef = useRef<HTMLDivElement>(null);
  const [renderKey, setRenderKey] = useState(0);
  const searchDebounceRef = useRef<ReturnType<typeof setTimeout>>(undefined);
  const treeLoadRef = useRef(0);
  const [history, setHistory] = useState<string[]>([]);
  const [linkNotice, setLinkNotice] = useState<LinkNotice | null>(null);
  const [codeTarget, setCodeTarget] = useState<{ path: string; line: number | null } | null>(null);
  const [pendingAnchor, setPendingAnchor] = useState<string | null>(null);
  const docIndex = useMemo(() => buildDocIndex(tree), [tree]);

  // ─── Load tree ──────────────────────────────────────────────────────────
  const readTree = useCallback(() => projectsApi.listAiFiles(projectId), [projectId]);

  const applyTree = useCallback((files: AiFileNode[], generation: number) => {
    if (treeLoadRef.current !== generation) return;
    setTree(files);
    setTreeLoading(false);
    if (initialExpandFolder) {
      const firstInFolder = findFirstFileUnder(files, initialExpandFolder);
      if (firstInFolder) {
        setSelectedPath(firstInFolder.path);
        return;
      }
    }
    // The backend wraps the docs in one folder node, wherever the project's
    // configuration puts it (`.ai`, `packages/x/docs`, KT-263).
    const root = files.find(node => node.is_dir);
    if (root) setExpandedDirs(prev => (prev.has(root.path) ? prev : new Set(prev).add(root.path)));
    const entry = findFile(files, 'docs/AGENTS.md')
      ?? findFile(files, 'doc/AGENTS.md')
      ?? findFile(files, 'ai/index.md')
      ?? (root ? findFile(files, `${root.path}/AGENTS.md`) ?? findFile(files, `${root.path}/index.md`) : null);
    if (entry) setSelectedPath(entry.path);
  }, [initialExpandFolder]);

  const rejectTree = useCallback((generation: number, cause: unknown) => {
    if (treeLoadRef.current !== generation) return;
    setTreeError({ cause });
    setTreeLoading(false);
  }, []);

  const fetchTree = useCallback(() => {
    const generation = treeLoadRef.current + 1;
    treeLoadRef.current = generation;
    void readTree()
      .then(files => applyTree(files, generation))
      .catch(error => rejectTree(generation, error));
  }, [applyTree, readTree, rejectTree]);

  const loadTree = useCallback(() => {
    setTreeLoading(true);
    setTreeError(null);
    void fetchTree();
  }, [fetchTree]);

  useEffect(() => {
    const generation = treeLoadRef.current + 1;
    treeLoadRef.current = generation;
    void readTree()
      .then(files => applyTree(files, generation))
      .catch(error => rejectTree(generation, error));
    return () => { treeLoadRef.current += 1; };
  }, [applyTree, readTree, rejectTree]);

  // ─── Load file content ─────────────────────────────────────────────────
  useEffect(() => {
    if (!selectedPath) return;
    let alive = true;
    const path = selectedPath;
    projectsApi.readAiFile(projectId, selectedPath).then(res => {
      if (!alive) return;
      setContentResult({ projectId, path, content: res.content });
      setRenderKey(k => k + 1);
    }).catch(cause => {
      if (alive) setContentResult({ projectId, path, content: null, failure: { cause } });
    });
    return () => { alive = false; };
  }, [projectId, selectedPath]);

  // ─── Backend search (debounced) ─────────────────────────────────────────
  useEffect(() => {
    if (searchDebounceRef.current) clearTimeout(searchDebounceRef.current);
    const q = searchQuery.trim();
    if (!q) return;
    let active = true;
    searchDebounceRef.current = setTimeout(() => {
      projectsApi.searchAiFiles(projectId, q).then(results => {
        if (!active) return;
        const map = new Map<string, number>();
        results.forEach(r => map.set(r.path, r.match_count));
        setSearchResult({ projectId, query: q, matches: map });
      }).catch(cause => {
        if (active) setSearchResult({ projectId, query: q, matches: new Map(), failure: { cause } });
      });
    }, 250);
    return () => {
      active = false;
      if (searchDebounceRef.current) clearTimeout(searchDebounceRef.current);
    };
  }, [projectId, searchQuery]);

  const contentIsCurrent = contentResult?.projectId === projectId
    && contentResult.path === selectedPath;
  const content = contentIsCurrent ? contentResult.content : null;
  const loading = selectedPath !== null && !contentIsCurrent;
  const trimmedSearchQuery = searchQuery.trim();
  const searchIsCurrent = searchResult?.projectId === projectId
    && searchResult.query === trimmedSearchQuery;
  const searchResults = trimmedSearchQuery && searchIsCurrent
    ? searchResult.matches
    : EMPTY_DOC_SEARCH_RESULTS;
  const searchLoading = Boolean(trimmedSearchQuery) && !searchIsCurrent;
  const searchFailure = searchIsCurrent && searchResult.failure;

  // Scroll once the target doc is rendered; a same-doc anchor applies immediately.
  useEffect(() => {
    if (!pendingAnchor || loading || content === null) return;
    const container = contentRef.current;
    if (!container) return;
    const heading = findDocHeading(container, pendingAnchor);
    heading?.scrollIntoView?.({ behavior: 'smooth', block: 'start' });
    setPendingAnchor(null);
  }, [pendingAnchor, loading, content, renderKey]);

  // ─── DOM highlighting (runs after markdown renders) ─────────────────────
  useEffect(() => {
    const container = contentRef.current;
    if (!container) return;
    removeHighlights(container);
    const q = searchQuery.trim();
    if (!q || !content) return;

    const count = applyHighlights(container, q, currentMatchIdx);

    if (count > 0) {
      const safeIdx = currentMatchIdx % count;
      const active = container.querySelector(`mark[data-hl="${safeIdx}"]`);
      active?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchQuery, currentMatchIdx, renderKey]);

  const openDoc = useCallback((path: string, anchor: string | null) => {
    setLinkNotice(null);
    setPendingAnchor(anchor);
    if (path === selectedPath) return;
    if (selectedPath) setHistory(prev => [...prev, selectedPath].slice(-DOC_HISTORY_LIMIT));
    setSelectedPath(path);
    setCurrentMatchIdx(0);
  }, [selectedPath]);

  const selectPath = useCallback((path: string) => openDoc(path, null), [openDoc]);

  const goBack = useCallback(() => {
    const previous = history[history.length - 1];
    if (!previous) return;
    setHistory(history.slice(0, -1));
    setLinkNotice(null);
    setPendingAnchor(null);
    setSelectedPath(previous);
    setCurrentMatchIdx(0);
  }, [history]);

  const navigateLink = useCallback((target: DocLinkTarget) => {
    switch (target.kind) {
      case 'doc': openDoc(target.path, target.anchor); break;
      case 'anchor': setLinkNotice(null); setPendingAnchor(target.anchor); break;
      case 'code': setLinkNotice(null); setCodeTarget({ path: target.path, line: target.line }); break;
      case 'missing': setLinkNotice({ kind: 'missing', target: target.path }); break;
      case 'outside': setLinkNotice({ kind: 'outside', target: target.href }); break;
      default: break;
    }
  }, [openDoc]);

  const docLinkContext = useMemo(
    () => ({ currentPath: selectedPath ?? '', index: docIndex, onNavigate: navigateLink }),
    [selectedPath, docIndex, navigateLink],
  );

  // ─── Ordered list of files with matches (for cross-file nav) ────────────
  const filesWithMatches = useMemo(() => {
    if (searchResults.size === 0) return [];
    const flat: string[] = [];
    flattenFilePaths(tree, flat);
    return flat.filter(p => searchResults.has(p));
  }, [tree, searchResults]);

  // ─── Global match position for display ──────────────────────────────────
  const globalPosition = useMemo(() => {
    if (!selectedPath || filesWithMatches.length === 0) return { current: 0, total: 0 };
    let before = 0;
    for (const fp of filesWithMatches) {
      if (fp === selectedPath) break;
      before += searchResults.get(fp) ?? 0;
    }
    const total = Array.from(searchResults.values()).reduce((a, b) => a + b, 0);
    return { current: before + currentMatchIdx + 1, total };
  }, [selectedPath, filesWithMatches, searchResults, currentMatchIdx]);

  // ─── Navigation ─────────────────────────────────────────────────────────
  const goPrev = useCallback(() => {
    if (globalPosition.total === 0) return;
    if (currentMatchIdx > 0) {
      setCurrentMatchIdx(i => i - 1);
    } else {
      // Jump to previous file
      const idx = filesWithMatches.indexOf(selectedPath ?? '');
      const prevIdx = idx <= 0 ? filesWithMatches.length - 1 : idx - 1;
      const prevFile = filesWithMatches[prevIdx];
      const prevCount = searchResults.get(prevFile) ?? 1;
      setSelectedPath(prevFile);
      setCurrentMatchIdx(prevCount - 1);
    }
  }, [currentMatchIdx, filesWithMatches, selectedPath, searchResults, globalPosition.total]);

  const goNext = useCallback(() => {
    if (globalPosition.total === 0) return;
    const countInCurrent = searchResults.get(selectedPath ?? '') ?? 0;
    if (currentMatchIdx < countInCurrent - 1) {
      setCurrentMatchIdx(i => i + 1);
    } else {
      // Jump to next file
      const idx = filesWithMatches.indexOf(selectedPath ?? '');
      const nextIdx = idx >= filesWithMatches.length - 1 ? 0 : idx + 1;
      setSelectedPath(filesWithMatches[nextIdx]);
      setCurrentMatchIdx(0);
    }
  }, [currentMatchIdx, filesWithMatches, selectedPath, searchResults, globalPosition.total]);

  const handleSearchKeyDown = useCallback((e: React.KeyboardEvent) => {
    if (e.key === 'Enter') { e.preventDefault(); if (e.shiftKey) goPrev(); else goNext(); }
    if (e.key === 'Escape') {
      setSearchQuery('');
      setCurrentMatchIdx(0);
    }
  }, [goNext, goPrev]);

  const toggleDir = useCallback((path: string) => {
    setExpandedDirs(prev => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path); else next.add(path);
      return next;
    });
  }, []);

  // ─── Auto-expand dirs containing matches ────────────────────────────────
  const effectiveExpandedDirs = useMemo(() => {
    if (searchResults.size === 0) return expandedDirs;
    const dirs = new Set(expandedDirs);
    for (const path of searchResults.keys()) {
      // Expand all parent dirs of matching files
      const parts = path.split('/');
      for (let i = 1; i < parts.length; i++) {
        dirs.add(parts.slice(0, i).join('/'));
      }
    }
    return dirs;
  }, [expandedDirs, searchResults]);

  // ─── Render ─────────────────────────────────────────────────────────────

  if (treeLoading) {
    return (
      <>
        {banner}
        <div className="aidoc-loading">
          <Loader2 size={14} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.docAi.loading')}
        </div>
      </>
    );
  }

  if (treeError) {
    // A FAILED fetch — distinct from "no docs". Offer a retry instead of
    // silently implying the project is undocumented.
    return (
      <>
        {banner}
        <div className="aidoc-empty aidoc-error">
          <span role="alert">{refusalWithFallback(treeError.cause, t, t('projects.docAi.loadError'))}</span>
          <button type="button" className="aidoc-retry" onClick={loadTree}>
            {t('projects.docAi.retry')}
          </button>
        </div>
      </>
    );
  }

  if (tree.length === 0) {
    // Empty tree: typically a `NoTemplate` project. The state banner
    // above the empty state is what tells the user how to bootstrap;
    // we don't want to suppress it when there's "no doc yet".
    return (
      <>
        {banner}
        <div className="aidoc-empty">
          {t('projects.docAi.empty')}
        </div>
      </>
    );
  }

  const isSearching = searchQuery.trim().length > 0;
  const selectedStaleSections = selectedPath
    ? (staleSections ?? []).filter(section => section.ai_file === selectedPath)
    : [];

  return (
    <>
      {banner && <div className="aidoc-banner-wrap">{banner}</div>}
      <div className="aidoc-root">
        {/* File tree */}
      <div className="aidoc-tree-panel">
        {/* Search bar */}
        <div className="aidoc-search-wrap">
          <div className="aidoc-search-box">
            <Search size={11} className="aidoc-search-icon" />
            <input
              aria-label={t('projects.docAi.search')}
              type="text"
              value={searchQuery}
              onChange={e => {
                setSearchQuery(e.target.value);
                setCurrentMatchIdx(0);
              }}
              onKeyDown={handleSearchKeyDown}
              placeholder={t('projects.docAi.search')}
              className="aidoc-search-input"
            />
            {searchQuery && (
              <button
                aria-label={t('ui.searchField.clear')}
                onClick={() => {
                  setSearchQuery('');
                  setCurrentMatchIdx(0);
                }}
                className="aidoc-search-clear"
              >
                <X size={10} />
              </button>
            )}
          </div>
          {/* Search results bar: count + navigation */}
          {isSearching && (
            <div className="aidoc-search-results">
              {searchLoading ? (
                <Loader2 size={10} style={{ animation: 'spin 1s linear infinite' }} className="text-dim" />
              ) : searchFailure ? (
                <span role="alert">{refusalWithFallback(searchFailure.cause, t, t('projects.docAi.loadError'))}</span>
              ) : globalPosition.total > 0 ? (
                <>
                  <span className="aidoc-search-position">
                    {globalPosition.current} / {globalPosition.total}
                  </span>
                  <span className="aidoc-search-files-count">
                    ({tp('projects.docAi.files', filesWithMatches.length)})
                  </span>
                </>
              ) : (
                <span className="aidoc-search-no-results">{t('projects.docAi.noResults')}</span>
              )}
              {globalPosition.total > 1 && (
                <div className="aidoc-search-nav">
                  <button aria-label={t('ui.searchField.previous')} onClick={goPrev} className="aidoc-nav-btn" title={t('ui.key.shiftEnter')}>
                    <ChevronUp size={10} />
                  </button>
                  <button aria-label={t('ui.searchField.next')} onClick={goNext} className="aidoc-nav-btn" title={t('ui.key.enter')}>
                    <ChevronDown size={10} />
                  </button>
                </div>
              )}
            </div>
          )}
        </div>
        {/* Tree — always show ALL files, with match badges */}
        <div className="aidoc-tree-list">
          {tree.map(node => (
            <TreeNode
              key={node.path} node={node} selectedPath={selectedPath}
              expandedDirs={effectiveExpandedDirs}
              onSelect={selectPath} onToggleDir={toggleDir} depth={0}
              searchResults={searchResults} isSearching={isSearching && !searchFailure}
            />
          ))}
        </div>
      </div>
      {/* Content */}
      <div className="aidoc-content-panel">
        {/* Toolbar */}
        {selectedPath && content !== null && !loading && (
          <div className="aidoc-toolbar">
            <span className="aidoc-toolbar-lead">
              {history.length > 0 && (
                <button type="button" onClick={goBack} className="aidoc-back-btn" title={t('projects.docAi.back')} aria-label={t('projects.docAi.back')}>
                  <ArrowLeft size={11} />
                </button>
              )}
              <span className="aidoc-toolbar-path">
                {selectedPath}
              </span>
            </span>
            {onDiscussFile && (() => {
              // Tech-debt files (`docs/tech-debt/TD-*.md`) get a stronger
              // CTA reframed as "fix this issue" — same underlying action
              // (launch a discussion bound to the file) but the verb is
              // resolution-oriented. The detection is intentionally
              // permissive: any path that contains `/tech-debt/` and
              // points to a `TD-*` file qualifies. Stays in sync with
              // backend `count_tech_debt` (same filename pattern).
              const isTechDebt =
                /\/tech-debt\//.test(selectedPath) &&
                /\/TD-[^/]+\.md$/.test(selectedPath);
              return (
                <button
                  onClick={() => onDiscussFile(selectedPath)}
                  className={`aidoc-discuss-btn${isTechDebt ? ' aidoc-discuss-btn-fix' : ''}`}
                >
                  {isTechDebt ? (
                    <>
                      <AlertTriangle size={10} /> {t('projects.docAi.fixThis')}
                    </>
                  ) : (
                    <>
                      <MessageSquare size={10} /> {t('projects.docAi.discuss')}
                    </>
                  )}
                </button>
              );
            })()}
          </div>
        )}
        {selectedStaleSections.length > 0 && (
          <div className="aidoc-stale-banner" role="status" data-testid="aidoc-stale-banner">
            <AlertTriangle size={13} aria-hidden="true" />
            <div>
              <strong>{t('docState.staleDoc.title')}</strong>
              <span>{t('docState.stale.explanation')}</span>
              <span>{t('docState.staleDoc.sources', [...new Set(selectedStaleSections.flatMap(section => [...changedScopes(section, t), ...section.changed_sources]))].join(', '))}</span>
            </div>
            {onOpenDocState && (
              <button type="button" data-testid="aidoc-open-doc-state" onClick={onOpenDocState}>{t('audit.revalidate.button')}</button>
            )}
          </div>
        )}
        {linkNotice && (
          <div className="aidoc-link-notice" role="alert">
            <AlertTriangle size={11} className="flex-shrink-0" />
            <span>{linkNotice.kind === 'missing'
              ? t('projects.docAi.linkMissing', linkNotice.target)
              : t('projects.docAi.linkOutside', linkNotice.target)}</span>
            <button type="button" onClick={() => setLinkNotice(null)} className="aidoc-link-notice-close" aria-label={t('projects.docAi.dismiss')}>
              <X size={10} />
            </button>
          </div>
        )}
        {/* Content area */}
        <div ref={contentRef} key={renderKey} className="aidoc-content-area">
          {loading ? (
            <div className="aidoc-loading">
              <Loader2 size={14} style={{ animation: 'spin 1s linear infinite' }} /> {t('projects.docAi.loading')}
            </div>
          ) : contentIsCurrent && contentResult.failure ? (
            <div className="aidoc-empty aidoc-error" role="alert">
              {refusalWithFallback(contentResult.failure.cause, t, t('projects.docAi.loadError'))}
            </div>
          ) : content !== null ? (
            <DocLinkContext.Provider value={docLinkContext}>
              <DocMarkdown
                content={content}
                projectId={projectId}
                baseDir={selectedPath && selectedPath.includes('/') ? selectedPath.slice(0, selectedPath.lastIndexOf('/')) : ''}
              />
            </DocLinkContext.Provider>
          ) : (
            <div className="aidoc-select-file">
              {t('projects.docAi.selectFile')}
            </div>
          )}
        </div>
      </div>
      </div>
      {codeTarget && (
        <CodeOverlay projectId={projectId} target={codeTarget} onClose={() => setCodeTarget(null)} />
      )}
    </>
  );
}

function CodeOverlay({ projectId, target, onClose }: {
  projectId: string;
  target: { path: string; line: number | null };
  onClose: () => void;
}) {
  const { t } = useT();
  const dialogRef = useDialogFocus<HTMLDivElement>({ onEscape: onClose });
  return (
    <div className="aidoc-code-overlay" role="dialog" aria-modal="true" aria-label={target.path} ref={dialogRef}>
      <div className="aidoc-code-panel">
        <div className="aidoc-code-head">
          <code>{target.path}{target.line ? `:${target.line}` : ''}</code>
          <button type="button" className="aidoc-code-close" onClick={onClose} aria-label={t('projects.docAi.closeCode')}>
            <X size={14} />
          </button>
        </div>
        <div className="aidoc-code-body">
          <Suspense fallback={null}>
            <SourceCodeViewer projectId={projectId} initialPath={target.path} initialLine={target.line} />
          </Suspense>
        </div>
      </div>
    </div>
  );
}

// ─── DOM highlight ───────────────────────────────────────────────────────────

const HL_ATTR = 'data-hl';

function removeHighlights(container: HTMLElement) {
  const marks = container.querySelectorAll(`mark[${HL_ATTR}]`);
  marks.forEach(mark => {
    const parent = mark.parentNode;
    if (!parent) return;
    parent.replaceChild(document.createTextNode(mark.textContent || ''), mark);
    parent.normalize();
  });
}

function applyHighlights(container: HTMLElement, query: string, activeIdx: number): number {
  const lowerQuery = query.toLowerCase();
  const textNodes: Text[] = [];
  const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT, null);
  while (walker.nextNode()) textNodes.push(walker.currentNode as Text);

  interface Match { node: Text; start: number; }
  const matches: Match[] = [];
  for (const node of textNodes) {
    const text = node.textContent || '';
    const lower = text.toLowerCase();
    let idx = lower.indexOf(lowerQuery);
    while (idx !== -1) {
      matches.push({ node, start: idx });
      idx = lower.indexOf(lowerQuery, idx + 1);
    }
  }

  if (matches.length === 0) return 0;
  const safeActive = activeIdx % matches.length;

  // Group by node, process each node's matches from end to start
  const byNode = new Map<Text, { start: number; globalIdx: number }[]>();
  matches.forEach((m, i) => {
    let arr = byNode.get(m.node);
    if (!arr) {
      arr = [];
      byNode.set(m.node, arr);
    }
    arr.push({ start: m.start, globalIdx: i });
  });

  for (const [node, nodeMatches] of byNode.entries()) {
    const sorted = [...nodeMatches].sort((a, b) => b.start - a.start);
    const currentNode: Text = node;

    for (const { start, globalIdx } of sorted) {
      const isActive = globalIdx === safeActive;
      const text = currentNode.textContent || '';
      if (start + query.length > text.length) continue;

      currentNode.splitText(start + query.length);
      const matchNode = currentNode.splitText(start);

      const mark = document.createElement('mark');
      mark.setAttribute(HL_ATTR, String(globalIdx));
      mark.style.background = isActive ? 'rgba(var(--kr-accent-rgb), 0.5)' : 'rgba(var(--kr-accent-rgb), 0.18)';
      mark.style.color = 'inherit';
      mark.style.borderRadius = '2px';
      mark.style.padding = '0 1px';
      if (isActive) mark.style.outline = '1.5px solid #c8ff00';

      const parent = matchNode.parentNode;
      if (!parent) continue;
      parent.replaceChild(mark, matchNode);
      mark.appendChild(matchNode);
    }
  }

  return matches.length;
}

// ─── Tree ────────────────────────────────────────────────────────────────────

function TreeNode({ node, selectedPath, expandedDirs, onSelect, onToggleDir, depth, searchResults, isSearching }: {
  node: AiFileNode;
  selectedPath: string | null;
  expandedDirs: Set<string>;
  onSelect: (path: string) => void;
  onToggleDir: (path: string) => void;
  depth: number;
  searchResults: Map<string, number>;
  isSearching: boolean;
}) {
  const isExpanded = expandedDirs.has(node.path);
  const isSelected = selectedPath === node.path;
  const pl = 8 + depth * 14;
  const matchCount = searchResults.get(node.path);
  const hasMatches = matchCount !== undefined && matchCount > 0;
  // Dim files without matches when searching
  const dimmed = isSearching && !node.is_dir && !hasMatches;

  if (node.is_dir) {
    return (
      <>
        <div
          className="aidoc-tree-dir"
          style={{ paddingLeft: pl, padding: `3px 8px 3px ${pl}px` }}
          onClick={() => onToggleDir(node.path)}
          onKeyDown={onActivationKey(() => onToggleDir(node.path))}
          role="button"
          tabIndex={0}
          aria-expanded={isExpanded}
        >
          {isExpanded ? <ChevronDown size={10} /> : <ChevronRight size={10} />}
          <Folder size={11} className="aidoc-tree-dir-icon" />
          <span>{node.name}</span>
        </div>
        {isExpanded && (node.children ?? []).map(child => (
          <TreeNode key={child.path} node={child} selectedPath={selectedPath} expandedDirs={expandedDirs}
            onSelect={onSelect} onToggleDir={onToggleDir} depth={depth + 1}
            searchResults={searchResults} isSearching={isSearching}
          />
        ))}
      </>
    );
  }

  return (
    <div
      className="aidoc-tree-file"
      data-selected={isSelected}
      data-dimmed={dimmed}
      style={{ paddingLeft: pl, padding: `3px 8px 3px ${pl}px` }}
      onClick={() => onSelect(node.path)}
      onKeyDown={onActivationKey(() => onSelect(node.path))}
      role="button"
      tabIndex={0}
      aria-current={isSelected ? 'true' : undefined}
    >
      <FileText size={11} className="flex-shrink-0" />
      <span className="aidoc-tree-file-name">
        {node.name}
      </span>
      {hasMatches && (
        <span className="aidoc-match-badge">
          {matchCount}
        </span>
      )}
    </div>
  );
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

function findFile(nodes: AiFileNode[], path: string): AiFileNode | null {
  for (const node of nodes) {
    if (node.path === path) return node;
    if (node.is_dir && node.children) {
      const found = findFile(node.children, path);
      if (found) return found;
    }
  }
  return null;
}

/** Find the first leaf file whose path starts with the given folder
 *  prefix. Used by the TD-badge deep-link: clicking "<N> TD" opens the
 *  viewer pre-selecting the first file in `docs/tech-debt/`. */
function findFirstFileUnder(nodes: AiFileNode[], folder: string): AiFileNode | null {
  const prefix = folder.replace(/\/$/, '') + '/';
  for (const node of nodes) {
    if (!node.is_dir && (node.path === folder || node.path.startsWith(prefix))) {
      return node;
    }
    if (node.is_dir && node.children) {
      const found = findFirstFileUnder(node.children, folder);
      if (found) return found;
    }
  }
  return null;
}

/** Flatten file paths in tree order (for ordered cross-file navigation) */
function flattenFilePaths(nodes: AiFileNode[], out: string[]) {
  for (const node of nodes) {
    if (node.is_dir) {
      if (node.children) flattenFilePaths(node.children, out);
    } else {
      out.push(node.path);
    }
  }
}

// ─── Markdown ────────────────────────────────────────────────────────────────

// HOISTED at module level (NOT inline inside the component) so the
// reference is stable across renders. Critical for performance + state
// retention: when a parent re-renders (e.g. Dashboard's 3s
// `auditStatusAll` polling), passing a fresh `components` object would
// make ReactMarkdown unmount + remount every child, which resets the
// MermaidDiagram's `fullscreen` state and makes the overlay disappear
// every 3 seconds. 0.8.3 user bug report.
const DOC_MD_COMPONENTS = {
  // Honor `align` (READMEs center images/badges via `<p align="center">`).
  // The custom component previously dropped every attribute, so embedded
  // HTML lost its centering. Map the deprecated `align` attr → text-align.
  p: ({ children, align }: { children?: ReactNode; align?: string }) =>
    <p style={align ? { textAlign: align as CSSProperties['textAlign'] } : undefined}>{children}</p>,
  h1: ({ children }: { children?: ReactNode }) => <DocHeading level={1}>{children}</DocHeading>,
  h2: ({ children }: { children?: ReactNode }) => <DocHeading level={2}>{children}</DocHeading>,
  h3: ({ children }: { children?: ReactNode }) => <DocHeading level={3}>{children}</DocHeading>,
  h4: ({ children }: { children?: ReactNode }) => <DocHeading level={4}>{children}</DocHeading>,
  h5: ({ children }: { children?: ReactNode }) => <DocHeading level={5}>{children}</DocHeading>,
  h6: ({ children }: { children?: ReactNode }) => <DocHeading level={6}>{children}</DocHeading>,
  ul: ({ children }: { children?: ReactNode }) => <ul>{children}</ul>,
  ol: ({ children }: { children?: ReactNode }) => <ol>{children}</ol>,
  li: ({ children }: { children?: ReactNode }) => <li>{children}</li>,
  code: ({ className, children }: ComponentPropsWithoutRef<'code'>) => {
    const isBlock = className?.includes('language-');
    return isBlock
      ? <code className="aidoc-md-pre-code">{children}</code>
      : <code>{children}</code>;
  },
  pre: ({ children }: { children?: ReactNode }) => {
    // Intercept ```mermaid blocks and render them visually instead of
    // dumping the source. Audit Step 6 ships diagrams in
    // docs/architecture/overview.md and docs/architecture/sequences/*.md.
    const childEl = Array.isArray(children) ? children[0] : children;
    const codeEl = childEl as { props?: { className?: string; children?: ReactNode } } | undefined;
    const className = codeEl?.props?.className ?? '';
    if (className.includes('language-mermaid')) {
      const raw = codeEl?.props?.children;
      const source = Array.isArray(raw) ? raw.join('') : String(raw ?? '');
      return <MermaidDiagram source={source.trim()} />;
    }
    return <pre>{children}</pre>;
  },
  table: ({ children }: { children?: ReactNode }) => <table>{children}</table>,
  th: ({ children }: { children?: ReactNode }) => <th>{children}</th>,
  td: ({ children }: { children?: ReactNode }) => <td>{children}</td>,
  blockquote: ({ children }: { children?: ReactNode }) => <blockquote>{children}</blockquote>,
  hr: () => <hr />,
  a: ({ href, children }: ComponentPropsWithoutRef<'a'>) => (
    <DocLink {...(href === undefined ? {} : { href })}>{children}</DocLink>
  ),
  strong: ({ children }: { children?: ReactNode }) => <strong>{children}</strong>,
};

const DOC_MD_REMARK_PLUGINS = [remarkGfm];

// Allow the safe HTML that READMEs lean on (centered images, badges,
// <details>/<summary>, width/align on <img>) while stripping scripts and
// event handlers. Doc content can come from ANY project the user added,
// including team-shared repos in self-hosted mode, so we sanitize rather
// than render raw HTML blindly.
const DOC_MD_SANITIZE_SCHEMA = {
  ...defaultSchema,
  tagNames: [...(defaultSchema.tagNames ?? []), 'details', 'summary'],
  attributes: {
    ...defaultSchema.attributes,
    '*': [...(defaultSchema.attributes?.['*'] ?? []), 'align'],
    img: [...(defaultSchema.attributes?.['img'] ?? []), 'width', 'height', 'align'],
    details: [...(defaultSchema.attributes?.['details'] ?? []), 'open'],
  },
};

const DocMarkdown = ({ content, projectId, baseDir }: { content: string; projectId: string; baseDir: string }) => {
  // rehype-raw parses embedded HTML → rehype-sanitize scrubs the whole tree →
  // rehypeRewriteDocImages repoints relative <img> at the doc-asset route.
  // Order matters (raw → sanitize → rewrite). Memoized on the inputs that
  // actually change it (project + current doc dir) so unrelated re-renders
  // keep the same reference and don't thrash ReactMarkdown / MermaidDiagram.
  const rehypePlugins = useMemo(
    () => [
      rehypeRaw,
      [rehypeSanitize, DOC_MD_SANITIZE_SCHEMA],
      [rehypeRewriteDocImages, { projectId, baseDir, apiBase: getApiBase() }],
    ] as Parameters<typeof ReactMarkdown>[0]['rehypePlugins'],
    [projectId, baseDir],
  );
  return (
    <div className="aidoc-md">
      <ReactMarkdown remarkPlugins={DOC_MD_REMARK_PLUGINS} rehypePlugins={rehypePlugins} components={DOC_MD_COMPONENTS}>
        {content}
      </ReactMarkdown>
    </div>
  );
};
