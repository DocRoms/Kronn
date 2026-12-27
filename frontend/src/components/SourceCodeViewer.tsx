import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ChevronDown, ChevronRight, ChevronUp, Code2, FileCode2, Folder, FolderX, GitBranch,
  GitCompareArrows, History,
  Loader2, Search, X,
} from 'lucide-react';
import { projects as projectsApi } from '../lib/api';
import { isLocalizedRefusal, refusalWithFallback, storedLocaleRefusal } from '../lib/userError';
import type {
  GitBlameLine, GitCommitDetail, SourceDirectoryListing, SourceFileNode,
} from '../types/generated';
import { useT } from '../lib/I18nContext';
import { SOURCE_ROW_PX, useSourceWindow } from '../hooks/useSourceWindow';
import { useDialogFocus } from '../hooks/useDialogFocus';
import { highlightLine as highlightSourceLine, languageForPath } from '../lib/diff-syntax';
import { buildHtmlPreviewDocument } from '../lib/html-preview';
import './SourceCodeViewer.css';

interface SourceCodeViewerProps {
  projectId: string;
  /** Optional file selected when another project view deep-links into Code. */
  initialPath?: string | null;
  /** 1-based line of `initialPath` to scroll to and mark (KT-954). */
  initialLine?: number | null;
  /** KT-75 — open the full patch of a commit in the panel's temporary tab.
   *  Absent when the host has no tab to open it in. */
  onOpenCommit?: (sha: string) => void;
  /** The reader opened another file — from the tree, or the next/previous
   *  match — so the address can follow it. The default file the viewer opens
   *  on its own while the address names none is said with `replace`: the
   *  address names it in place, without a step of history. A deep link is
   *  not said: the address already names it. */
  onPathChange?: (path: string, options?: { replace?: boolean }) => void;
}

export function SourceCodeViewer(props: SourceCodeViewerProps) {
  // A new address in the same project keeps the loaded tree and its open folders.
  return <SourceCodeViewerProject key={props.projectId} {...props} />;
}

type DirectoryStatus = 'loading' | 'truncated' | { cause: unknown };

interface ContentResult {
  projectId: string;
  path: string;
  content: string | null;
  failure?: { cause: unknown };
}

interface BlameResult {
  projectId: string;
  path: string;
  lines: GitBlameLine[];
  error: boolean | string;
}

interface CommitResult {
  projectId: string;
  sha: string;
  detail: GitCommitDetail | null;
  error: string | null;
}

interface SearchResult {
  projectId: string;
  query: string;
  exclusionsKey: string;
  matches: Map<string, number>;
  failure?: { cause: unknown };
}

const EMPTY_SEARCH_RESULTS = new Map<string, number>();
const HTML_FILE_PATH = /\.html?$/i;
function SourceCodeViewerProject({ projectId, initialPath, initialLine, onOpenCommit, onPathChange }: SourceCodeViewerProps) {
  const { t, tp, locale } = useT();
  const [tree, setTree] = useState<SourceFileNode[]>([]);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const [contentResult, setContentResult] = useState<ContentResult | null>(null);
  const [contentView, setContentView] = useState<'code' | 'preview'>('code');
  const [treeLoading, setTreeLoading] = useState(true);
  /// KT-605 — what each opened folder is doing, keyed by its path. A folder
  /// that finished simply has its children; only the ones still travelling or
  /// refused need to say anything.
  const [dirStatus, setDirStatus] = useState<
    Record<string, DirectoryStatus>
  >({});
  const [treeError, setTreeError] = useState<{ cause: unknown } | null>(null);
  const [searchQuery, setSearchQuery] = useState('');
  const [searchResult, setSearchResult] = useState<SearchResult | null>(null);
  const [currentMatchIdx, setCurrentMatchIdx] = useState(0);
  const [branch, setBranch] = useState<string | null>(null);
  const [annotate, setAnnotate] = useState(false);
  const [blameResult, setBlameResult] = useState<BlameResult | null>(null);
  // KT-67 — the commit an annotated line points at. `sha` drives the fetch
  // so a click is enough; the detail arrives asynchronously.
  const [commitSha, setCommitSha] = useState<string | null>(null);
  const [commitResult, setCommitResult] = useState<CommitResult | null>(null);
  const [exclusions, setExclusions] = useState<string[]>([]);
  const [exclusionSaving, setExclusionSaving] = useState<string | null>(null);
  const [exclusionError, setExclusionError] = useState<{ cause: unknown } | null>(null);
  const [expandedDirs, setExpandedDirs] = useState<Set<string>>(
    () => new Set(DEFAULT_OPEN_DIRS),
  );
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const treeLoadRef = useRef(0);
  /// The file the address names now — or none: a tree that arrives opens it,
  /// whatever the address named when it was asked for. A later address is
  /// followed below, without loading the tree again.
  const addressPathRef = useRef(initialPath);
  useLayoutEffect(() => { addressPathRef.current = initialPath; }, [initialPath]);
  // The address changed under the viewer (Back, Forward, a link): open its
  // file and the folders leading to it, in the tree already loaded. A file the
  // reader just picked is already shown. Adjusted during render, as React
  // recommends for state that follows a prop.
  const [followedPath, setFollowedPath] = useState(initialPath);
  // The file an address that names none shows: the one the tree offers first.
  const [defaultPath, setDefaultPath] = useState<string | null>(null);
  if (initialPath !== followedPath) {
    setFollowedPath(initialPath);
    // An address that stops naming a file shows the default file again.
    const shownPath = initialPath || defaultPath;
    if (shownPath) {
      setSelectedPath(shownPath);
      if (!HTML_FILE_PATH.test(shownPath)) setContentView('code');
      setCurrentMatchIdx(0);
      const onTheWay = ancestorDirs(shownPath);
      if (onTheWay.length > 0) setExpandedDirs(previous => new Set([...previous, ...onTheWay]));
    } else {
      // No file named and no default known yet (the tree is on its way): the
      // file the address named before is let go, the tree opens the default.
      setSelectedPath(null);
    }
  }
  /// Folders already asked for, and the request that asked. A second expand
  /// must not re-request what is already on screen — that is the cost this
  /// change removes — but it must be able to WAIT for a request in flight.
  ///
  /// Review @codex-cli-4 — returning a resolved promise for a folder still
  /// loading let a deep link fetch `src/nested` while `src` was suspended:
  /// the child answered first, found no parent to attach to, and its contents
  /// were dropped without a trace.
  const loadedDirs = useRef(new Map<string, Promise<void>>());

  const readTreeRoot = useCallback(() => Promise.all([
    projectsApi.listSourceFiles(projectId, true),
    projectsApi.getSourceExclusions(projectId),
  ]), [projectId]);
  /// The repository root is a directory like any other: it can reach the
  /// answer's bound too, and must say so rather than look complete.
  const ROOT_KEY = '';

  const rejectTreeRoot = useCallback((generation: number, cause: unknown) => {
    if (treeLoadRef.current !== generation) return;
    setTreeError({ cause });
    setTreeLoading(false);
  }, []);

  /// KT-605 — one folder, when it is opened, and never twice.
  ///
  /// What this replaces: the panel used to fetch the ENTIRE tree behind the
  /// root listing, bounded at `MAX_SOURCE_FILES`. Past that bound the answer
  /// stopped and had no way to say so, which is how `site/` went missing from
  /// this repository without a word. There is no bound left to hit.
  const loadDirectory = useCallback((path: string) => {
    const inFlight = loadedDirs.current.get(path);
    if (inFlight) return inFlight;
    const generation = treeLoadRef.current;
    setDirStatus(current => ({ ...current, [path]: 'loading' }));
    const request = projectsApi.listSourceFiles(projectId, true, path)
      .then(listing => {
        if (treeLoadRef.current !== generation) return;
        const children = listing.entries;
        setTree(current => withLoadedChildren(current, path, children));
        // KT-605 — which file the panel opens on arrival used to be picked
        // from the whole tree, which no longer exists. The rule is now stated
        // rather than inherited: the first folder to come back with a file
        // offers it, and a choice already made — a deep link, or a click —
        // always wins.
        const preferred = findPreferredSourceFile(children)?.path ?? null;
        setSelectedPath(previous => previous ?? preferred);
        setDefaultPath(previous => previous ?? preferred);
        setDirStatus(current => {
          const next = { ...current };
          // A folder that hit the answer's bound keeps a state, because it is
          // showing less than it holds and has to say so.
          if (listing.truncated) next[path] = 'truncated';
          else delete next[path];
          return next;
        });
      })
      .catch(cause => {
        if (treeLoadRef.current !== generation) return;
        // Forgotten on purpose: a folder that failed must be retryable by
        // closing and reopening it, which is the gesture a reader will try.
        loadedDirs.current.delete(path);
        setDirStatus(current => ({ ...current, [path]: { cause } }));
      });
    loadedDirs.current.set(path, request);
    return request;
  }, [projectId]);

  const applyTreeRoot = useCallback((
    root: SourceDirectoryListing,
    savedExclusions: string[],
    generation: number,
  ) => {
    if (treeLoadRef.current !== generation) return Promise.resolve();
    const rootFiles = root.entries;
    setTree(rootFiles);
    if (root.truncated) setDirStatus(current => ({ ...current, [ROOT_KEY]: 'truncated' }));
    setExclusions(savedExclusions);
    const deepLinkPath = addressPathRef.current;
    const preferred = findPreferredSourceFile(rootFiles)?.path ?? null;
    setSelectedPath(previous => {
      if (previous) return previous;
      // Only what is loaded can be preferred. A deep link names its own file,
      // and the folders on the way to it are fetched below.
      if (deepLinkPath) return deepLinkPath;
      return preferred;
    });
    setDefaultPath(previous => previous ?? preferred);
    setTreeLoading(false);

    // The folders open on arrival, in parallel — they are siblings.
    const open = rootFiles
      .filter(node => node.is_dir && DEFAULT_OPEN_DIRS.has(node.name))
      .map(node => loadDirectory(node.path));
    // And the ones a deep link passes through, in order: a folder cannot
    // receive its children before its own parent has placed it in the tree.
    // Fetched AND opened — a deep link that loads its file into a folded tree
    // leaves the reader looking at a root listing.
    const onTheWay = ancestorDirs(deepLinkPath);
    if (onTheWay.length > 0) {
      setExpandedDirs(previous => new Set([...previous, ...onTheWay]));
    }
    const deepLink = onTheWay.reduce(
      (chain, path) => chain.then(() => loadDirectory(path)),
      Promise.resolve(),
    );
    return Promise.all([...open, deepLink]).then(() => {});
  }, [loadDirectory]);

  // Fetch in order the folders leading to the file in the address, once the
  // tree has loaded (before that, the tree load opens them). A folder already
  // requested is not requested again.
  useEffect(() => {
    if (treeLoading || !followedPath) return;
    void ancestorDirs(followedPath).reduce(
      (chain, path) => chain.then(() => loadDirectory(path)),
      Promise.resolve(),
    );
  }, [followedPath, treeLoading, loadDirectory]);

  // The default file on screen while the address names none: the address
  // names it in place, so that Back to it opens it again. A file the reader
  // picks is said by the gesture that picks it.
  useEffect(() => {
    if (followedPath || !selectedPath || selectedPath !== defaultPath) return;
    onPathChange?.(selectedPath, { replace: true });
  }, [followedPath, selectedPath, defaultPath, onPathChange]);

  const fetchTree = useCallback(() => {
    const generation = treeLoadRef.current + 1;
    treeLoadRef.current = generation;
    return readTreeRoot()
      .then(([rootFiles, savedExclusions]) => (
        applyTreeRoot(rootFiles, savedExclusions, generation)
      ))
      .catch(error => rejectTreeRoot(generation, error));
  }, [applyTreeRoot, readTreeRoot, rejectTreeRoot]);

  useEffect(() => {
    const generation = treeLoadRef.current + 1;
    treeLoadRef.current = generation;
    loadedDirs.current.clear();
    void readTreeRoot()
      .then(([rootFiles, savedExclusions]) => (
        applyTreeRoot(rootFiles, savedExclusions, generation)
      ))
      .catch(error => rejectTreeRoot(generation, error));
    return () => {
      treeLoadRef.current += 1;
    };
  }, [applyTreeRoot, readTreeRoot, rejectTreeRoot]);

  const retryTree = useCallback(() => {
    setTreeLoading(true);
    setTreeError(null);
    loadedDirs.current.clear();
    setDirStatus({});
    void fetchTree();
  }, [fetchTree]);

  const saveExclusions = useCallback(async (nextPaths: string[], changedPath: string) => {
    setExclusionSaving(changedPath);
    setExclusionError(null);
    setTreeLoading(true);
    setTreeError(null);
    const generation = treeLoadRef.current;
    try {
      const saved = await projectsApi.setSourceExclusions(projectId, nextPaths);
      if (treeLoadRef.current !== generation) return;
      // The tree and its loaded folders are still valid until the save succeeds.
      loadedDirs.current.clear();
      setDirStatus({});
      setExclusions(saved);
      await fetchTree();
    } catch (cause) {
      if (treeLoadRef.current !== generation) return;
      setTreeLoading(false);
      setExclusionError({ cause });
    } finally {
      setExclusionSaving(null);
    }
  }, [fetchTree, projectId]);

  useEffect(() => {
    let alive = true;
    projectsApi.gitStatus(projectId)
      .then(status => { if (alive) setBranch(status.branch); })
      .catch(() => { if (alive) setBranch(null); });
    return () => { alive = false; };
  }, [projectId]);

  useEffect(() => {
    if (!selectedPath) return;
    let alive = true;
    const path = selectedPath;
    projectsApi.readSourceFile(projectId, selectedPath)
      .then(file => {
        if (alive) setContentResult({ projectId, path, content: file.content });
      })
      .catch(cause => {
        if (alive) setContentResult({ projectId, path, content: null, failure: { cause } });
      });
    return () => { alive = false; };
  }, [projectId, selectedPath]);

  useEffect(() => {
    if (!annotate || !selectedPath) return;
    let alive = true;
    const path = selectedPath;
    projectsApi.gitBlame(projectId, selectedPath)
      .then(result => {
        if (alive) setBlameResult({ projectId, path, lines: result.lines, error: false });
      })
      .catch(error => {
        if (alive) setBlameResult({
          projectId, path, lines: [],
          error: isLocalizedRefusal(error) ? storedLocaleRefusal(error) : true,
        });
      });
    return () => { alive = false; };
  }, [annotate, projectId, selectedPath]);

  // KT-67 — load the clicked commit. Keyed on the sha so re-clicking the same
  // line is free, and a stale response can't overwrite a newer one.
  useEffect(() => {
    if (!commitSha) return;
    let alive = true;
    const sha = commitSha;
    projectsApi.gitCommitDetail(projectId, commitSha)
      .then(detail => {
        if (alive) setCommitResult({ projectId, sha, detail, error: null });
      })
      .catch(error => {
        if (alive) setCommitResult({ projectId, sha, detail: null, error: isLocalizedRefusal(error) ? storedLocaleRefusal(error) : String(error) });
      });
    return () => { alive = false; };
  }, [commitSha, projectId]);

  // An inline popover: one Escape inside it closes it alone, not the viewer hosting it.
  const commitRef = useDialogFocus<HTMLDivElement>({ active: commitSha !== null, onEscape: () => setCommitSha(null), trap: false });

  useEffect(() => {
    if (searchTimer.current) clearTimeout(searchTimer.current);
    const query = searchQuery.trim();
    if (!query) return;
    const exclusionsKey = exclusions.join('\0');
    let active = true;
    searchTimer.current = setTimeout(() => {
      projectsApi.searchSourceFiles(projectId, query)
        .then(results => {
          if (!active) return;
          const matches = new Map(results.map(result => [result.path, result.match_count]));
          setSearchResult({ projectId, query, exclusionsKey, matches });
          setSelectedPath(current =>
            results[0] && !matches.has(current ?? '') ? results[0].path : current,
          );
          setCurrentMatchIdx(0);
        })
        .catch(cause => {
          if (active) {
            setSearchResult({ projectId, query, exclusionsKey, matches: new Map(), failure: { cause } });
          }
        });
    }, 250);
    return () => {
      active = false;
      if (searchTimer.current) clearTimeout(searchTimer.current);
    };
  }, [exclusions, projectId, searchQuery]);

  const contentIsCurrent = contentResult?.projectId === projectId
    && contentResult.path === selectedPath;
  const content = contentIsCurrent ? contentResult.content : null;
  const contentError = contentIsCurrent && contentResult.failure;
  const contentLoading = selectedPath !== null && !contentIsCurrent;
  // A deep link lands on its line once that file is the one displayed.
  const targetLine = initialLine && selectedPath === initialPath ? initialLine : null;
  const isHtmlFile = Boolean(selectedPath && HTML_FILE_PATH.test(selectedPath));
  const blameIsCurrent = annotate
    && blameResult?.projectId === projectId
    && blameResult.path === selectedPath;
  const blameLoading = annotate && selectedPath !== null && !blameIsCurrent;
  const blameError = blameIsCurrent && blameResult.error;
  const commitIsCurrent = commitResult?.projectId === projectId
    && commitResult.sha === commitSha;
  const commitDetail = commitIsCurrent ? commitResult.detail : null;
  const commitError = commitIsCurrent ? commitResult.error : null;
  const commitLoading = commitSha !== null && !commitIsCurrent;
  const trimmedSearchQuery = searchQuery.trim();
  const exclusionsKey = exclusions.join('\0');
  const searchIsCurrent = searchResult?.projectId === projectId
    && searchResult.query === trimmedSearchQuery
    && searchResult.exclusionsKey === exclusionsKey;
  const searchResults = trimmedSearchQuery && searchIsCurrent
    ? searchResult.matches
    : EMPTY_SEARCH_RESULTS;
  const searchLoading = Boolean(trimmedSearchQuery) && !searchIsCurrent;
  const searchFailure = searchIsCurrent && searchResult.failure;

  const effectiveExpandedDirs = useMemo(() => {
    if (searchResults.size === 0) return expandedDirs;
    const expanded = new Set(expandedDirs);
    for (const path of searchResults.keys()) {
      const parts = path.split('/');
      for (let index = 1; index < parts.length; index += 1) {
        expanded.add(parts.slice(0, index).join('/'));
      }
    }
    return expanded;
  }, [expandedDirs, searchResults]);

  const totalMatches = useMemo(
    () => Array.from(searchResults.values()).reduce((total, count) => total + count, 0),
    [searchResults],
  );
  const filesWithMatches = useMemo(() => {
    const paths: string[] = [];
    flattenSourcePaths(tree, paths);
    return paths.filter(path => searchResults.has(path));
  }, [tree, searchResults]);
  const globalMatchPosition = useMemo(() => {
    if (!selectedPath || totalMatches === 0) return 0;
    let before = 0;
    for (const path of filesWithMatches) {
      if (path === selectedPath) break;
      before += searchResults.get(path) ?? 0;
    }
    return before + currentMatchIdx + 1;
  }, [currentMatchIdx, filesWithMatches, searchResults, selectedPath, totalMatches]);
  const language = selectedPath ? sourceLanguage(selectedPath) : '';
  const syntaxLanguage = selectedPath ? languageForPath(selectedPath) : null;
  const blameByLine = useMemo(() => {
    const lines = blameIsCurrent ? blameResult.lines : [];
    return new Map(lines.map(line => [line.line_number, line]));
  }, [blameIsCurrent, blameResult]);

  const goToPreviousMatch = useCallback(() => {
    if (!selectedPath || totalMatches === 0) return;
    if (currentMatchIdx > 0) {
      setCurrentMatchIdx(index => index - 1);
      return;
    }
    const fileIndex = filesWithMatches.indexOf(selectedPath);
    const previousFile = filesWithMatches[
      fileIndex <= 0 ? filesWithMatches.length - 1 : fileIndex - 1
    ];
    if (!previousFile) return;
    setSelectedPath(previousFile);
    onPathChange?.(previousFile);
    if (!HTML_FILE_PATH.test(previousFile)) setContentView('code');
    setCurrentMatchIdx((searchResults.get(previousFile) ?? 1) - 1);
  }, [currentMatchIdx, filesWithMatches, onPathChange, searchResults, selectedPath, totalMatches]);

  const goToNextMatch = useCallback(() => {
    if (!selectedPath || totalMatches === 0) return;
    const matchesInFile = searchResults.get(selectedPath) ?? 0;
    if (currentMatchIdx < matchesInFile - 1) {
      setCurrentMatchIdx(index => index + 1);
      return;
    }
    const fileIndex = filesWithMatches.indexOf(selectedPath);
    const nextFile = filesWithMatches[
      fileIndex < 0 || fileIndex >= filesWithMatches.length - 1 ? 0 : fileIndex + 1
    ];
    if (!nextFile) return;
    setSelectedPath(nextFile);
    onPathChange?.(nextFile);
    if (!HTML_FILE_PATH.test(nextFile)) setContentView('code');
    setCurrentMatchIdx(0);
  }, [currentMatchIdx, filesWithMatches, onPathChange, searchResults, selectedPath, totalMatches]);

  const source = useSourceWindow(selectedPath, content, targetLine, trimmedSearchQuery, currentMatchIdx);
  const { visible, start, before, active } = source;
  const highlighted = useMemo(() => visible.map(line =>
    highlightSourceLine(line, syntaxLanguage) || '&nbsp;'), [visible, syntaxLanguage]);

  // A scroll paints marks for the newly mounted lines. Only new navigation
  // (second effect) moves the viewport, never an annotation refresh.
  useLayoutEffect(() => {
    const container = contentRef.current;
    if (!container || contentView !== 'code') return;
    removeSourceHighlights(container);
    if (trimmedSearchQuery && content !== null) {
      applySourceHighlights(container, trimmedSearchQuery, active, before);
    }
  }, [trimmedSearchQuery, active, before, highlighted, content, selectedPath, contentView]);

  useLayoutEffect(() => {
    const container = contentRef.current;
    if (!container || contentView !== 'code' || content === null) return;
    if (trimmedSearchQuery && active >= 0) {
      container.querySelector(`mark[data-source-hl="${active}"]`)
        ?.scrollIntoView({ block: 'center', inline: 'nearest' });
    } else if (targetLine) {
      container.querySelector(`[data-line="${targetLine}"]`)
        ?.scrollIntoView({ block: 'center', inline: 'nearest' });
    }
  }, [trimmedSearchQuery, currentMatchIdx, active, targetLine, content, selectedPath, contentView]);

  if (treeLoading) {
    return (
      <div className="source-state">
        <Loader2 size={15} className="spin" /> {t('projects.source.loading')}
      </div>
    );
  }
  if (treeError) {
    return (
      <div className="source-state source-state-error">
        <span role="alert">{refusalWithFallback(treeError.cause, t, t('projects.source.error'))}</span>
        <button type="button" onClick={retryTree}>{t('projects.docAi.retry')}</button>
      </div>
    );
  }
  if (tree.length === 0 && exclusions.length === 0) {
    return <div className="source-state">{t('projects.source.empty')}</div>;
  }

  return (
    <div className="source-viewer">
      <aside className="source-tree-panel">
        <div className="source-search">
          <Search size={12} aria-hidden="true" />
          <input
            value={searchQuery}
            onChange={event => setSearchQuery(event.target.value)}
            onKeyDown={event => {
              if (event.key === 'Enter') {
                event.preventDefault();
                if (event.shiftKey) goToPreviousMatch(); else goToNextMatch();
              } else if (event.key === 'Escape') {
                setSearchQuery('');
              }
            }}
            placeholder={t('projects.source.search')}
            aria-label={t('projects.source.search')}
          />
          {searchLoading ? (
            <Loader2 size={11} className="spin" />
          ) : searchQuery ? (
            <button
              type="button"
              onClick={() => setSearchQuery('')}
              aria-label={t('projects.master.clear')}
            >
              <X size={11} />
            </button>
          ) : null}
        </div>
        {searchQuery.trim() && !searchLoading && (
          <div className="source-search-summary">
            {searchFailure ? (
              <span role="alert">{refusalWithFallback(searchFailure.cause, t, t('projects.source.error'))}</span>
            ) : totalMatches > 0 ? (
              <>
                <span>{globalMatchPosition} / {totalMatches}</span>
                <span>{tp('projects.source.filesCount', searchResults.size)}</span>
                {totalMatches > 1 && (
                  <span className="source-search-nav">
                    <button aria-label={t('ui.searchField.previous')} type="button" onClick={goToPreviousMatch} title={t('ui.key.shiftEnter')}>
                      <ChevronUp size={10} />
                    </button>
                    <button aria-label={t('ui.searchField.next')} type="button" onClick={goToNextMatch} title={t('ui.key.enter')}>
                      <ChevronDown size={10} />
                    </button>
                  </span>
                )}
              </>
            ) : t('projects.docAi.noResults')}
          </div>
        )}
        {(exclusions.length > 0 || exclusionError) && (
          <div className="source-exclusions">
            <span className="source-exclusions-label">
              <FolderX size={10} />
              {t('projects.source.exclusions', exclusions.length)}
            </span>
            {exclusions.map(path => (
              <button
                type="button"
                key={path}
                disabled={exclusionSaving !== null}
                onClick={() => void saveExclusions(
                  exclusions.filter(excluded => excluded !== path),
                  path,
                )}
                title={t('projects.source.restoreFolder', path)}
              >
                <span>{path}</span>
                {exclusionSaving === path ? <Loader2 size={9} className="spin" /> : <X size={9} />}
              </button>
            ))}
            {exclusionError && (
              <span className="source-exclusions-error" role="alert">
                {refusalWithFallback(exclusionError.cause, t, t('projects.source.exclusionError'))}
              </span>
            )}
          </div>
        )}
        <div className="source-tree">
          {tree.map(node => (
            <SourceTreeNode
              key={node.path}
              node={node}
              depth={0}
              dirStatus={dirStatus}
              selectedPath={selectedPath}
              expandedDirs={effectiveExpandedDirs}
              searchResults={searchResults}
              isSearching={trimmedSearchQuery.length > 0 && !searchFailure}
              onSelect={path => {
                if (path !== selectedPath) onPathChange?.(path);
                setSelectedPath(path);
                if (!HTML_FILE_PATH.test(path)) setContentView('code');
                setCurrentMatchIdx(0);
              }}
              onToggle={path => {
                setExpandedDirs(previous => {
                  const next = new Set(previous);
                  if (next.has(path)) next.delete(path); else next.add(path);
                  return next;
                });
                // Opening is what asks for the contents. `loadDirectory`
                // ignores a folder it already has, so closing and reopening
                // costs nothing — except after a failure, which is meant to be
                // retryable exactly that way.
                if (!expandedDirs.has(path)) void loadDirectory(path);
              }}
              onExclude={path => void saveExclusions([...exclusions, path], path)}
              exclusionSaving={exclusionSaving}
            />
          ))}
          {/* The repository root reached the bound too. */}
          {dirStatus[ROOT_KEY] === 'truncated' && (
            <div
              className="source-tree-row source-tree-pending"
              data-truncated="true"
              data-testid="source-tree-truncated-root"
            >
              <AlertTriangle size={11} />
              <span>{t('projects.source.folderTruncated')}</span>
            </div>
          )}
        </div>
      </aside>
      <section className="source-content-panel">
        {selectedPath && (
          <header className="source-toolbar">
            <span className="source-path">{selectedPath}</span>
            {language && <span className="source-language">{language}</span>}
            {isHtmlFile && (
              <span className="source-content-mode" role="group" aria-label={t('projects.source.contentView')}>
                <button type="button" aria-pressed={contentView === 'code'} data-active={contentView === 'code'} onClick={() => setContentView('code')}>
                  {t('projects.source.code')}
                </button>
                <button type="button" aria-pressed={contentView === 'preview'} data-active={contentView === 'preview'} onClick={() => setContentView('preview')}>
                  {t('projects.source.preview')}
                </button>
              </span>
            )}
          </header>
        )}
        <div
          ref={contentRef}
          className="source-code-scroll"
          onScroll={event => {
            if (source.windowed && contentView === 'code') source.onScroll(event.currentTarget.scrollTop);
          }}
        >
          {contentLoading ? (
            <div className="source-state">
              <Loader2 size={15} className="spin" /> {t('projects.source.loadingFile')}
            </div>
          ) : contentError ? (
            <div className="source-state source-state-error" role="alert">
              {refusalWithFallback(contentError.cause, t, t('projects.source.fileError'))}
            </div>
          ) : contentView === 'preview' && content !== null ? (
            <div className="source-html-preview">
              <iframe
                className="source-html-preview-frame"
                data-testid="source-html-preview-frame"
                sandbox=""
                srcDoc={buildHtmlPreviewDocument(content)}
                title={t('projects.source.previewFrameTitle', selectedPath ?? '')}
              />
              <p>{t('projects.source.previewLimitations')}</p>
            </div>
          ) : content !== null ? (
            <pre
              className="source-code"
              style={source.windowed ? {
                lineHeight: `${SOURCE_ROW_PX}px`, paddingTop: 10 + source.top, paddingBottom: 18 + source.bottom,
                overflowAnchor: 'none',
              } : undefined}
            >
              {highlighted.map((html, offset) => {
                const index = start + offset;
                const blame = blameByLine.get(index + 1);
                const blameLabel = blame ? formatBlame(blame, locale) : blameLoading ? '…' : '—';
                const isTarget = targetLine === index + 1;
                return (
                  <span
                    className={isTarget ? 'source-line source-line--target' : 'source-line'}
                    data-line={index + 1}
                    key={index}
                  >
                    {annotate && (
                      // Keep the table cell as the layout owner and the button as
                      // its interactive child. The cell has an explicit width:
                      // a percentage width combined with this 100%-wide button
                      // has no intrinsic minimum and can otherwise collapse to
                      // ~1px, clipping the author and date.
                      <span className="source-blame" title={blame ? undefined : blameLabel}>
                        {blame ? (
                          <button
                            type="button"
                            className="source-blame-btn"
                            title={t('projects.source.blameOpenCommit', blameLabel)}
                            onClick={() => setCommitSha(blame.commit)}
                            data-testid="source-blame-button"
                          >
                            {blameLabel}
                          </button>
                        ) : (
                          blameLabel
                        )}
                      </span>
                    )}
                    <span className="source-line-number" aria-hidden="true">{index + 1}</span>
                    <code
                      className="hljs"
                      dangerouslySetInnerHTML={{ __html: html }}
                    />
                  </span>
                );
              })}
            </pre>
          ) : (
            <div className="source-state">
              <Code2 size={18} /> {t('projects.source.select')}
            </div>
          )}
          {commitSha && (
            <div className="source-commit-detail" data-testid="source-commit-detail" role="dialog" aria-label={t('projects.source.commitTitle')} ref={commitRef}>
              <header>
                <strong>{commitDetail?.short_sha ?? commitSha.slice(0, 8)}</strong>
                <button
                  type="button"
                  onClick={() => setCommitSha(null)}
                  aria-label={t('projects.source.commitClose')}
                >
                  <X size={13} />
                </button>
              </header>
              {commitLoading && (
                <p className="source-commit-state"><Loader2 size={12} className="spin" /> {t('projects.source.commitLoading')}</p>
              )}
              {commitError && (
                <p className="source-commit-error">{t('projects.source.commitFailed', commitError)}</p>
              )}
              {commitDetail && (
                <>
                  <p className="source-commit-subject">{commitDetail.subject}</p>
                  {commitDetail.body && <pre className="source-commit-body">{commitDetail.body}</pre>}
                  <dl className="source-commit-meta">
                    <dt>{t('projects.source.commitAuthor')}</dt>
                    <dd>{commitDetail.author_name} &lt;{commitDetail.author_email}&gt;</dd>
                    <dt>{t('projects.source.commitDate')}</dt>
                    <dd>{formatCommitTime(commitDetail.author_time, locale)}</dd>
                    <dt>{t('projects.source.commitFiles')}</dt>
                    <dd>{commitDetail.files_changed}</dd>
                    {commitDetail.branches.length > 0 && (
                      <>
                        <dt>{t('projects.source.commitBranches')}</dt>
                        <dd>
                          {commitDetail.branches.join(', ')}
                          {/* Say the list was cut rather than implying it is complete. */}
                          {commitDetail.branches_truncated && ` ${t('projects.source.commitBranchesMore')}`}
                        </dd>
                      </>
                    )}
                  </dl>
                  <code className="source-commit-sha">{commitDetail.sha}</code>
                  {onOpenCommit && (
                    // KT-75 — the popover answers "what was this commit about";
                    // this opens the change itself, parent → commit.
                    <button
                      type="button"
                      className="source-commit-open-patch"
                      onClick={() => onOpenCommit(commitDetail.sha)}
                      data-testid="source-commit-open-patch"
                    >
                      <GitCompareArrows size={12} /> {t('projects.source.commitOpenPatch')}
                    </button>
                  )}
                </>
              )}
            </div>
          )}
        </div>
        <footer className="source-footer">
          <span className="source-branch" title={t('projects.source.branch')}>
            <GitBranch size={11} />
            <span>{branch ?? '—'}</span>
          </span>
          <span className="source-annotate-zone">
            {blameError && <span className="source-blame-error">{typeof blameError === 'string' ? blameError : t('projects.source.blameError')}</span>}
            <button
              type="button"
              data-active={annotate}
              disabled={!selectedPath}
              onClick={() => setAnnotate(value => !value)}
              title={t('projects.source.annotateHelp')}
            >
              {blameLoading ? <Loader2 size={11} className="spin" /> : <History size={11} />}
              {t('projects.source.annotate')}
            </button>
          </span>
        </footer>
      </section>
    </div>
  );
}

/// Opened on arrival, when the repository has them. Also the set the panel
/// fetches straight away, so the first thing a reader looks at is already
/// there.
const DEFAULT_OPEN_DIRS = new Set(['src', 'app', 'application', 'frontend', 'backend']);

/// The folders a deep link passes through, outermost first. `a/b/c.rs` needs
/// `a` then `a/b` — and in that order, since a folder cannot receive children
/// before its parent has placed it in the tree.
function ancestorDirs(path: string | null | undefined): string[] {
  if (!path) return [];
  const parts = path.split('/').slice(0, -1);
  return parts.map((_, index) => parts.slice(0, index + 1).join('/'));
}

/// The tree with one folder's children filled in. Rebuilt along the path to
/// that folder and shared everywhere else: React needs new objects only where
/// something changed.
function withLoadedChildren(
  nodes: SourceFileNode[],
  path: string,
  children: SourceFileNode[],
): SourceFileNode[] {
  return nodes.map(node => {
    if (node.path === path) return { ...node, children };
    if (node.is_dir && path.startsWith(`${node.path}/`)) {
      return { ...node, children: withLoadedChildren(node.children ?? [], path, children) };
    }
    return node;
  });
}

function SourceTreeNode({
  node,
  depth,
  dirStatus,
  selectedPath,
  expandedDirs,
  searchResults,
  isSearching,
  onSelect,
  onToggle,
  onExclude,
  exclusionSaving,
}: {
  node: SourceFileNode;
  depth: number;
  /** What each opened folder is doing, by path. Absent means it is done. */
  dirStatus: Record<string, DirectoryStatus>;
  selectedPath: string | null;
  expandedDirs: Set<string>;
  searchResults: Map<string, number>;
  isSearching: boolean;
  onSelect: (path: string) => void;
  onToggle: (path: string) => void;
  onExclude: (path: string) => void;
  exclusionSaving: string | null;
}) {
  const { t } = useT();
  const expanded = expandedDirs.has(node.path);
  const status = dirStatus[node.path];
  const matches = searchResults.get(node.path) ?? 0;
  if (node.is_dir) {
    return (
      <>
        <div className="source-tree-dir-wrap">
          <button
            type="button"
            className="source-tree-row source-tree-dir"
            style={{ paddingLeft: 8 + depth * 14 }}
            onClick={() => onToggle(node.path)}
          >
            {expanded ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
            <Folder size={12} />
            <span>{node.name}</span>
          </button>
          <button
            type="button"
            className="source-tree-exclude"
            disabled={exclusionSaving !== null}
            onClick={() => onExclude(node.path)}
            title={t('projects.source.excludeFolder', node.path)}
            aria-label={t('projects.source.excludeFolder', node.path)}
          >
            {exclusionSaving === node.path
              ? <Loader2 size={10} className="spin" />
              : <FolderX size={10} />}
          </button>
        </div>
        {/* KT-594 — the root listing arrives first, with every folder's children
            still empty. Rendered as-is, an unfinished folder was indistinguishable
            from an empty one: it opened onto nothing, and its contents appeared
            some seconds later without explanation. */}
        {/* KT-605 — the folder's own state, not the tree's. It is fetched when
            it is opened, so this is a real request and not the tail of a
            background pass. */}
        {expanded && status && (node.children ?? []).length === 0 && (
          <div
            className="source-tree-row source-tree-pending"
            data-failed={typeof status === 'object' || undefined}
            data-testid={`source-tree-pending-${node.path}`}
            style={{ paddingLeft: 21 + (depth + 1) * 14 }}
          >
            {typeof status === 'object'
              ? <AlertTriangle size={11} />
              : <Loader2 size={11} className="spin" />}
            <span>
              {typeof status === 'object'
                ? refusalWithFallback(status.cause, t, t('projects.source.folderUnavailable'))
                : t('projects.source.loadingFolder')}
            </span>
          </div>
        )}
        {/* KT-605 — the answer stopped at its bound, so this folder is showing
            less than it holds. A limit is defensible; hiding that it was
            reached is what cost a morning of looking for `site/en.html`. */}
        {expanded && status === 'truncated' && (
          <div
            className="source-tree-row source-tree-pending"
            data-truncated="true"
            data-testid={`source-tree-truncated-${node.path}`}
            style={{ paddingLeft: 21 + (depth + 1) * 14 }}
          >
            <AlertTriangle size={11} />
            <span>{t('projects.source.folderTruncated')}</span>
          </div>
        )}
        {expanded && (node.children ?? []).map(child => (
          <SourceTreeNode
            key={child.path}
            node={child}
            depth={depth + 1}
            dirStatus={dirStatus}
            selectedPath={selectedPath}
            expandedDirs={expandedDirs}
            searchResults={searchResults}
            isSearching={isSearching}
            onSelect={onSelect}
            onToggle={onToggle}
            onExclude={onExclude}
            exclusionSaving={exclusionSaving}
          />
        ))}
      </>
    );
  }
  return (
    <button
      type="button"
      className="source-tree-row source-tree-file"
      style={{ paddingLeft: 21 + depth * 14 }}
      data-selected={selectedPath === node.path}
      data-dimmed={isSearching && matches === 0}
      onClick={() => onSelect(node.path)}
      title={node.path}
    >
      <FileCode2 size={12} />
      <span>{node.name}</span>
      {node.git_ignored && (
        <span className="source-ignored" title={t('source.gitIgnoredTitle')}>
          {t('source.ignored')}
        </span>
      )}
      {matches > 0 && <span className="source-match-count">{matches}</span>}
    </button>
  );
}

function findPreferredSourceFile(nodes: SourceFileNode[]): SourceFileNode | null {
  const preferred = ['src/main.rs', 'src/lib.rs', 'src/index.ts', 'src/index.tsx', 'package.json', 'Cargo.toml'];
  const flat: SourceFileNode[] = [];
  const visit = (items: SourceFileNode[]) => items.forEach(item => {
    if (item.is_dir) visit(item.children ?? []); else flat.push(item);
  });
  visit(nodes);
  return preferred.map(path => flat.find(file => file.path === path)).find(Boolean) ?? flat[0] ?? null;
}

function sourceLanguage(path: string): string {
  const fileName = path.split('/').pop() ?? path;
  if (!fileName.includes('.')) return fileName.toLowerCase();
  return fileName.split('.').pop()?.toLowerCase() ?? '';
}

function flattenSourcePaths(nodes: SourceFileNode[], paths: string[]) {
  nodes.forEach(node => {
    if (node.is_dir) flattenSourcePaths(node.children ?? [], paths);
    else paths.push(node.path);
  });
}

/** Full date+time for a commit detail — the gutter shows a short date, but
 *  "which commit exactly" often hinges on the hour. */
function formatCommitTime(epochSeconds: number, locale: string): string {
  if (epochSeconds <= 0) return '—';
  return new Intl.DateTimeFormat(locale, {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(new Date(epochSeconds * 1000));
}

function formatBlame(line: GitBlameLine, locale: string): string {
  const date = line.author_time > 0
    ? new Intl.DateTimeFormat(locale, { day: '2-digit', month: 'short', year: '2-digit' })
      .format(new Date(line.author_time * 1000))
    : '—';
  return `${line.author} · ${date}`;
}

const SOURCE_HIGHLIGHT_ATTR = 'data-source-hl';

function removeSourceHighlights(container: HTMLElement) {
  container.querySelectorAll(`mark[${SOURCE_HIGHLIGHT_ATTR}]`).forEach(mark => {
    const parent = mark.parentNode;
    if (!parent) return;
    parent.replaceChild(document.createTextNode(mark.textContent ?? ''), mark);
    parent.normalize();
  });
}

function applySourceHighlights(container: HTMLElement, query: string, activeIndex: number, before: number) {
  const lowerQuery = query.toLowerCase();
  let index = before;
  container.querySelectorAll('.source-line code').forEach(code => {
    // Syntax colours can split one occurrence across several text nodes.
    // Count once per occurrence and mark each intersecting piece in place.
    const text = (code.textContent ?? '').toLowerCase();
    let match = text.indexOf(lowerQuery);
    if (match < 0) return;
    const walker = document.createTreeWalker(code, NodeFilter.SHOW_TEXT);
    const pieces: Array<{ node: Text; start: number; end: number; index: number }> = [];
    let base = 0;
    while (match >= 0 && walker.nextNode()) {
      const node = walker.currentNode;
      if (!(node instanceof Text)) continue;
      const end = base + node.length;
      while (match >= 0 && match < end) {
        pieces.push({
          node, start: Math.max(0, match - base), end: Math.min(end, match + query.length) - base, index,
        });
        if (match + query.length > end) break;
        index++;
        match = text.indexOf(lowerQuery, match + lowerQuery.length);
      }
      base = end;
    }
    for (const piece of pieces.reverse()) {
      piece.node.splitText(piece.end);
      const matchNode = piece.node.splitText(piece.start);
      const mark = document.createElement('mark');
      mark.setAttribute(SOURCE_HIGHLIGHT_ATTR, String(piece.index));
      mark.dataset['active'] = String(piece.index === activeIndex);
      matchNode.parentNode?.replaceChild(mark, matchNode);
      mark.appendChild(matchNode);
    }
  });
}
