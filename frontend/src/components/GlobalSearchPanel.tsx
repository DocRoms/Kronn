// KT-65 — search every message, from the sidebar. KT-1894: Enter in the
// list's search field runs it; its results are the list's first section.
//
// Deliberately self-contained: it owns its filters and paging, and hands
// a chosen result back through `onOpenResult`. The parent decides what "open"
// means (select the discussion, scroll to the message), which keeps this
// component testable without the whole discussions page around it.
//
// Nothing is searched client-side: the backend clamps the limit and caps the
// offset, so a long history costs one bounded request per page instead of
// shipping every conversation to the browser.

import { useCallback, useEffect, useRef, useState } from 'react';
import { discussions as discussionsApi } from '../lib/api';
import { ApiRequestError } from '../lib/apiRequestError';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import { formatRelativeTime } from '../lib/relativeTime';
import { Search, X, Loader2 } from 'lucide-react';
import type { DiscSearchScope, MessageSearchHit, Project } from '../types/generated';

const PAGE_SIZE = 20;

/** The excerpt is centred on the match, but the eye still has to find it in a
 *  wall of text — so mark every occurrence instead of leaving the reader to
 *  scan. Split on the term rather than injecting HTML: a query is user input
 *  and must never reach the DOM as markup. */
function highlightTerm(snippet: string, term: string): React.ReactNode[] {
  const needle = term.trim();
  if (!needle) return [snippet];
  const lowerSnippet = snippet.toLowerCase();
  const lowerNeedle = needle.toLowerCase();
  const nodes: React.ReactNode[] = [];
  let cursor = 0;
  let hit = lowerSnippet.indexOf(lowerNeedle);
  while (hit !== -1) {
    if (hit > cursor) nodes.push(snippet.slice(cursor, hit));
    // Keep the ORIGINAL casing of the match, not the query's.
    nodes.push(<mark key={`${hit}-${nodes.length}`}>{snippet.slice(hit, hit + needle.length)}</mark>);
    cursor = hit + needle.length;
    hit = lowerSnippet.indexOf(lowerNeedle, cursor);
  }
  if (cursor < snippet.length) nodes.push(snippet.slice(cursor));
  return nodes;
}

export interface GlobalSearchPanelProps {
  projects: Project[];
  /** Authors offered in the filter — agent types and known human pseudos. */
  authors: string[];
  /** The term searched: the list's field as it was when Enter was pressed. */
  query: string;
  onOpenResult: (hit: MessageSearchHit) => void;
  onClose: () => void;
  t: (key: string, ...args: (string | number)[]) => string;
  lang?: string;
}

export function GlobalSearchPanel({
  projects,
  authors,
  query,
  onOpenResult,
  onClose,
  t,
  lang = 'fr',
}: GlobalSearchPanelProps) {
  const [projectId, setProjectId] = useState('');
  // Where the term may match. Kept in localStorage rather than reset per
  // visit: someone who searches titles once usually searches titles again,
  // and re-picking it every time is the friction the filter was meant to end.
  const [scope, setScope] = useState<DiscSearchScope>(() => {
    try {
      const saved = localStorage.getItem('kronn:searchScope');
      return saved === 'title' || saved === 'content' || saved === 'notes' ? saved : 'all';
    } catch {
      return 'all';
    }
  });
  const [author, setAuthor] = useState('');
  const [since, setSince] = useState('');
  const [until, setUntil] = useState('');
  const [hits, setHits] = useState<MessageSearchHit[]>([]);
  const [offset, setOffset] = useState(0);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | ApiRequestError | null>(null);
  const [exhausted, setExhausted] = useState(false);
  // The search the shown hits answer; the panel is loading until it is the current one.
  const [settledKey, setSettledKey] = useState<string | null>(null);
  // The term the displayed hits came from: the marks follow the results.
  const [submittedQuery, setSubmittedQuery] = useState('');
  // Guards against a slow page landing after a newer search started.
  const runIdRef = useRef(0);
  const trimmed = query.trim();
  const searchKey = JSON.stringify([trimmed, scope, projectId, author, since, until]);
  const loading = (trimmed !== '' && settledKey !== searchKey) || loadingMore;
  const searched = settledKey !== null;

  // Escape closes the matches first: on the document, in capture, and marked
  // as handled, so the mobile list does not close with them. An open Filter
  // popover (window, capture) still takes it before.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      event.preventDefault();
      onClose();
    };
    document.addEventListener('keydown', onKey, true);
    return () => document.removeEventListener('keydown', onKey, true);
  }, [onClose]);

  const fetchPage = useCallback((nextOffset: number) => {
    const runId = ++runIdRef.current;
    return discussionsApi.searchMessages({
      q: trimmed,
      scope,
      ...(projectId ? { projectId } : {}),
      ...(author ? { author } : {}),
      // A date input gives a bare day; the backend compares RFC3339 strings,
      // so widen to cover the whole day rather than dropping matches.
      ...(since ? { since: `${since}T00:00:00Z` } : {}),
      ...(until ? { until: `${until}T23:59:59Z` } : {}),
      limit: PAGE_SIZE,
      offset: nextOffset,
    }).then(
      page => {
        if (runId !== runIdRef.current) return;
        setSubmittedQuery(trimmed);
        setHits(previous => (nextOffset === 0 ? page : [...previous, ...page]));
        setOffset(nextOffset + page.length);
        setExhausted(page.length < PAGE_SIZE);
        setError(null);
      },
      (e: unknown) => {
        if (runId === runIdRef.current) {
          setError(e instanceof ApiRequestError && isLocalizedRefusal(e) ? e : String(e));
        }
      },
    ).finally(() => {
      if (runId !== runIdRef.current) return;
      setSettledKey(searchKey);
      setLoadingMore(false);
    });
  }, [trimmed, scope, projectId, author, since, until, searchKey]);

  // A new term or a changed filter searches again from the first page.
  useEffect(() => {
    if (trimmed) void fetchPage(0);
  }, [fetchPage, trimmed]);

  const loadMore = () => {
    setLoadingMore(true);
    void fetchPage(offset);
  };

  return (
    <section className="disc-global-search" data-testid="global-search-panel" aria-label={t('disc.globalSearch.title')} aria-busy={loading}>
      <header className="disc-global-search-header">
        <h3>{loading ? <Loader2 size={13} className="spin" aria-hidden="true" /> : <Search size={13} aria-hidden="true" />} {t('disc.globalSearch.title')}</h3>
        <button
          type="button"
          className="disc-global-search-close"
          onClick={onClose}
          aria-label={t('disc.globalSearch.close')}
        >
          <X size={14} />
        </button>
      </header>

      <div className="disc-global-search-filters">
        <select
          value={scope}
          onChange={event => {
            const next = event.target.value as DiscSearchScope;
            setScope(next);
            try { localStorage.setItem('kronn:searchScope', next); } catch { /* non-fatal */ }
          }}
          aria-label={t('disc.globalSearch.filterScope')}
          data-testid="global-search-scope"
        >
          <option value="all">{t('disc.globalSearch.scopeAll')}</option>
          <option value="title">{t('disc.globalSearch.scopeTitle')}</option>
          <option value="content">{t('disc.globalSearch.scopeContent')}</option>
          {/* KT-580 — `all` already reaches notes; this is for when the note
              IS what you are after and the transcript around it is noise. */}
          <option value="notes">{t('disc.globalSearch.scopeNotes')}</option>
        </select>
        <select
          value={projectId}
          onChange={event => setProjectId(event.target.value)}
          aria-label={t('disc.globalSearch.filterProject')}
          data-testid="global-search-project"
        >
          <option value="">{t('disc.globalSearch.anyProject')}</option>
          {projects.map(project => (
            <option key={project.id} value={project.id}>{project.name}</option>
          ))}
        </select>
        <select
          value={author}
          onChange={event => setAuthor(event.target.value)}
          aria-label={t('disc.globalSearch.filterAuthor')}
          data-testid="global-search-author"
        >
          <option value="">{t('disc.globalSearch.anyAuthor')}</option>
          {authors.map(name => <option key={name} value={name}>{name}</option>)}
        </select>
        <input
          type="date"
          value={since}
          onChange={event => setSince(event.target.value)}
          aria-label={t('disc.globalSearch.filterSince')}
          data-testid="global-search-since"
        />
        <input
          type="date"
          value={until}
          onChange={event => setUntil(event.target.value)}
          aria-label={t('disc.globalSearch.filterUntil')}
          data-testid="global-search-until"
        />
      </div>

      {error && (
        <p className="disc-global-search-error">
          {typeof error === 'string' ? t('disc.globalSearch.failed', error) : localizedRefusal(error, t)}
        </p>
      )}

      <div className="disc-global-search-results">
        {hits.map(hit => (
          <button
            type="button"
            key={hit.message_id}
            className="disc-global-search-hit"
            onClick={() => onOpenResult(hit)}
            data-tour-id="global-search-result"
            data-disc-id={hit.disc_id}
          >
            <span className="disc-global-search-hit-meta">
              <strong>{hit.disc_title}</strong>
              <span>{hit.agent_type ?? hit.author_pseudo ?? hit.role}</span>
              <span>{formatRelativeTime(hit.timestamp, lang)}</span>
            </span>
            <span className="disc-global-search-hit-snippet">
              {highlightTerm(hit.snippet, submittedQuery)}
            </span>
          </button>
        ))}
        {searched && hits.length === 0 && !loading && !error && (
          <p className="disc-global-search-empty">{t('disc.globalSearch.noResult')}</p>
        )}
        {hits.length > 0 && !exhausted && (
          <button
            type="button"
            className="disc-global-search-more"
            onClick={loadMore}
            disabled={loading}
            data-testid="global-search-more"
          >
            {t('disc.globalSearch.more')}
          </button>
        )}
      </div>
    </section>
  );
}
