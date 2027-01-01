// KT-2202 — the repository files an import's Exec steps run are not in the export: the import lists
// them, and says which ones the project's folder lacks or holds with another content.
import { useEffect, useMemo, useState } from 'react';
import { workflows as workflowsApi } from '../lib/api';
import { pinnedScriptFiles } from '../lib/exportFiles';
import { useT } from '../lib/I18nContext';
import { isLocalizedRefusal, localizedRefusal } from '../lib/userError';
import type { ExecScriptFileStatus } from '../types/generated';
import './ConnectionImportRows.css';

/** The server checks at most this many files at once. */
const AT_ONCE = 64;

export function ImportScriptFiles({ content, projectId }: { content: string; projectId: string }) {
  const { t } = useT();
  const files = useMemo(() => pinnedScriptFiles(content), [content]);
  const [checked, setChecked] = useState<{ for: typeof files; projectId: string; list: ExecScriptFileStatus[]; error?: unknown } | null>(null);
  useEffect(() => {
    if (!projectId || files.length === 0) return;
    let active = true;
    const parts = Array.from({ length: Math.ceil(files.length / AT_ONCE) }, (_, at) => files.slice(at * AT_ONCE, (at + 1) * AT_ONCE));
    Promise.all(parts.map(part => workflowsApi.execScriptStatus({ project_id: projectId, files: part })))
      .then(lists => { if (active) setChecked({ for: files, projectId, list: lists.flat() }); })
      .catch(error => { if (active) setChecked({ for: files, projectId, list: [], error }); });
    return () => { active = false; };
  }, [files, projectId]);
  if (files.length === 0) return null;
  const now = checked?.for === files && checked.projectId === projectId ? checked : null;
  return <section className="conn-import-followups" data-testid="import-script-files">
    <strong>{t('imp.scripts.title')}</strong>
    <p className="conn-import-hint">{t(projectId ? 'imp.scripts.hint' : 'imp.scripts.noProject')}</p>
    {now?.error !== undefined && <p role="alert">
      {isLocalizedRefusal(now.error) ? localizedRefusal(now.error, t) : t('imp.scripts.unchecked')}</p>}
    <ul>{files.map((file, index) => {
      const state = now?.list[index]?.state;
      return <li key={`${file.path}\n${file.sha256}`} data-state={state} title={now?.list[index]?.error ?? file.sha256}>
        <code>{file.path}</code>{state && <> · {t(`imp.scripts.${state}`)}</>}
      </li>;
    })}</ul>
  </section>;
}
