import { useEffect, useRef, useState } from 'react';
import { pages } from '../lib/api';
import { userError } from '../lib/userError';
import type { LivePage } from '../types/generated';

/** Turning a previewed document into an Artifact: the card's footer starts it
 *  (`start`, focus back on `startRef` when cancelled), its body shows the
 *  title form, the error, then the link to the page made. */
export function useDocArtifact(html: string, discussionId: string, sourceMessageId: string) {
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState('');
  const [busy, setBusy] = useState(false);
  const inFlight = useRef(false);
  const startRef = useRef<HTMLButtonElement>(null);
  const refocus = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [created, setCreated] = useState<{ html: string; discussionId: string; sourceMessageId: string; page: LivePage } | null>(null);
  const page = created?.html === html && created.discussionId === discussionId && created.sourceMessageId === sourceMessageId ? created.page : null;

  // A cancel removes the focused button: the focus goes back to the start.
  useEffect(() => {
    if (editing || !refocus.current) return;
    refocus.current = false;
    startRef.current?.focus();
  }, [editing]);

  const create = async () => {
    if (inFlight.current || !title.trim() || page) return;
    inFlight.current = true; setBusy(true); setError(null);
    try {
      const made = await pages.create({ title: title.trim(), html, discussion_id: discussionId, source_message_id: sourceMessageId,
        project_id: null, slug: null, created_by_agent: null, datasets: [] });
      setCreated({ html, discussionId, sourceMessageId, page: made });
      setEditing(false);
      window.dispatchEvent(new Event('kronn:pages-activated'));
    } catch (cause) { setError(userError(cause)); }
    finally { inFlight.current = false; setBusy(false); }
  };

  return {
    page, editing, title, setTitle, busy, error, create, startRef,
    start: (defaultTitle: string) => { setTitle(defaultTitle); setEditing(true); setError(null); },
    cancel: () => { refocus.current = true; setEditing(false); },
  };
}

export type DocArtifact = ReturnType<typeof useDocArtifact>;
