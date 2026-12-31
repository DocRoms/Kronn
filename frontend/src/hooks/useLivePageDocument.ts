import { useEffect, useLayoutEffect, useMemo, useState } from 'react';
import { pages as pagesApi } from '../lib/api';
import { assemblePage, pageFilePath, PageFiles, usesPageFiles, type PageFileProblem } from '../lib/live-page-files';
import { buildSandboxDocument, hostTheme, hostThemeTokens } from '../lib/live-page-sandbox';
import type { LivePageDetail, LivePageRevision } from '../types/generated';

const NO_PROBLEMS: readonly PageFileProblem[] = [];

interface FileRequest { type?: string; version?: number; channel_id?: string; request_id?: unknown; path?: unknown }

/** Answers the frame's requests for files, for the revision it shows and no other. */
function servePageFiles(target: () => Window | null | undefined, channelId: string, revision: LivePageRevision): () => void {
  const known = new Set(revision.files?.map(file => file.path));
  const onMessage = (event: MessageEvent<FileRequest>) => {
    const message = event.data;
    const frame = target();
    if (!frame || event.source !== frame || message?.type !== 'kronn:page-file-request' || message.version !== 1
      || message.channel_id !== channelId || typeof message.request_id !== 'string' || typeof message.path !== 'string') return;
    // The request carries the document's own number: an answer never lands on the next one.
    const answer = (content: { blob: Blob } | { code: 'not_found' | 'unreadable' }) => frame.postMessage({
      type: 'kronn:page-file', version: 1, channel_id: channelId, request_id: message.request_id, ...content,
    }, '*');
    const path = pageFilePath(message.path)?.path;
    if (!path || !(known.has(path) || path.startsWith('kronn-asset:'))) {
      answer({ code: 'not_found' });
      return;
    }
    pagesApi.file(revision.page_id, revision.id, path).then(
      blob => answer({ blob }),
      (cause: unknown) => answer({ code: (cause as { status?: number } | null)?.status === 404 ? 'not_found' : 'unreadable' }),
    );
  };
  window.addEventListener('message', onMessage);
  return () => window.removeEventListener('message', onMessage);
}

export interface LivePageDocument {
  /** Empty while the files of the page are read. */
  document: string;
  loading: boolean;
  problems: readonly PageFileProblem[];
}

/**
 * The document an Artifact's frame runs. It follows the revision, not its HTML: changing
 * one style makes a new document, new data does not.
 */
export function useLivePageDocument(
  iframeRef: { readonly current: HTMLIFrameElement | null },
  channelId: string,
  detail: LivePageDetail | null,
): LivePageDocument {
  const shown = detail?.revision ?? null;
  const key = shown ? `${shown.page_id}\u0000${shown.id}` : '';
  // The object is new at each refresh of the data: the revision of a key never changes.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const revision = useMemo(() => shown, [key]);
  const files = Boolean(revision && usesPageFiles(revision.html, revision.files));
  const [assembled, setAssembled] = useState<{ key: string; html: string; problems: readonly PageFileProblem[] } | null>(null);

  useLayoutEffect(
    () => (revision ? servePageFiles(() => iframeRef.current?.contentWindow, channelId, revision) : undefined),
    [channelId, iframeRef, revision],
  );
  useEffect(() => {
    if (!revision || !files) return undefined;
    let current = true;
    const source = new PageFiles(revision.files ?? [], path => pagesApi.file(revision.page_id, revision.id, path));
    void assemblePage(revision.html, source).then(html => {
      if (current) setAssembled({ key, html, problems: source.problems });
    });
    return () => { current = false; };
  }, [files, key, revision]);

  const ready = assembled?.key === key ? assembled : null;
  const html = files ? ready?.html : revision?.html;
  const document = useMemo(
    () => (html ? buildSandboxDocument(html, channelId, hostTheme(), hostThemeTokens()) : ''),
    [channelId, html],
  );
  return { document, loading: files && !ready, problems: (files && ready?.problems) || NO_PROBLEMS };
}
