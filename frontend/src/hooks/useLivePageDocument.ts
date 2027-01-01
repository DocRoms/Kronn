import { useEffect, useLayoutEffect, useMemo, useState } from 'react';
import { servePageState } from '../lib/live-page-state';
import { pages as pagesApi } from '../lib/api';
import { assemblePage, pageFilePath, PageFiles, usesPageFiles, type PageFileProblem } from '../lib/live-page-files';
import { buildSandboxDocument, hostTheme, hostThemeTokens } from '../lib/live-page-sandbox';
import type { LivePageDetail, LivePageRevision } from '../types/generated';

const NO_PROBLEMS: readonly PageFileProblem[] = [];

interface FileRequest { type?: string; version?: number; channel_id?: string; request_id?: unknown; path?: unknown }

/** Answers the frame's requests for files, for the revision it shows and no other. */
function servePageFiles(target: () => Window | null | undefined, channelId: string, revision: LivePageRevision): () => void {
  let serving = true;
  const known = new Set(revision.files?.map(file => file.path));
  const onMessage = (event: MessageEvent<FileRequest>) => {
    const message = event.data;
    const frame = target();
    if (!frame || event.source !== frame || message?.type !== 'kronn:page-file-request' || message.version !== 1
      || message.channel_id !== channelId || typeof message.request_id !== 'string' || typeof message.path !== 'string') return;
    const answer = (content: { blob: Blob } | { code: 'not_found' | 'unreadable' }) => {
      // The window outlives its document: what was read for the last revision stays here.
      if (!serving || target() !== frame) return;
      frame.postMessage({
        type: 'kronn:page-file', version: 1, channel_id: channelId, request_id: message.request_id, ...content,
      }, '*');
    };
    const path = pageFilePath(message.path)?.path;
    if (!path || !(known.has(path) || path.startsWith('kronn-asset:'))) {
      answer({ code: 'not_found' });
      return;
    }
    pagesApi.file(revision.page_id, revision.id, path).then(
      blob => answer({ blob }),
      (cause: unknown) => answer({ code: (cause as { status?: number } | null)?.status === 404 && !known.has(path) ? 'not_found' : 'unreadable' }),
    );
  };
  window.addEventListener('message', onMessage);
  return () => {
    serving = false;
    window.removeEventListener('message', onMessage);
  };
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
  // A reused WindowProxy must never route a late save to another Artifact.
  const projectId = detail?.project_id ?? null;
  const stateChannel = useMemo(
    () => (key ? crypto.getRandomValues(new Uint32Array(4)).join('.') : ''),
    // A move changes the project the host checked even if the revision is unchanged.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [key, projectId],
  );
  useLayoutEffect(
    () => (revision ? servePageState(() => iframeRef.current?.contentWindow, stateChannel, revision.page_id, projectId) : undefined),
    [iframeRef, stateChannel, revision, projectId],
  );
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
    void assemblePage(revision.html, source, revision.media).then(html => {
      if (current) setAssembled({ key, html, problems: source.problems });
    });
    return () => { current = false; };
  }, [files, key, revision]);

  const ready = assembled?.key === key ? assembled : null;
  const media = revision?.media === true;
  const html = files ? ready?.html : revision?.html;
  const document = useMemo(
    () => (html ? buildSandboxDocument(html, channelId, hostTheme(), hostThemeTokens(), media, stateChannel) : ''),
    [channelId, html, media, stateChannel],
  );
  return { document, loading: files && !ready, problems: (files && ready?.problems) || NO_PROBLEMS };
}
