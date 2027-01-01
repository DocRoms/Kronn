import { useCallback, useEffect, useRef, useState } from 'react';
import { ImportCopyChoice } from './ImportCopyChoice';
import { dataChoices, dataPending, type DataPicks } from '../lib/importData';
import { ImportDataChoices } from './ImportDataChoices';
import { ImportDropped } from './ImportDropped';
import { ImportReadmeNote } from './ImportReadmeNote';
import { ImportScriptFiles } from './ImportScriptFiles';
import { AlertTriangle, Check, FolderOpen, Globe, Loader2, Upload, X } from 'lucide-react';
import { EXPORT_ACCEPT, givenName, pickedFiles, readExport, type GivenFile } from '../lib/exportFiles';
import { pages, projects as projectsApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { refusalWithFallback, userError } from '../lib/userError';
import { describeRedacted, redactedFieldsIn } from '../lib/redactedFields';
import { KeptFieldsNote } from './KeptFieldsNote';
import { invalidateEmbedAllowedOrigins } from '../hooks/useEmbedAllowedOrigins';
import { Button } from './ui/Button';
import { SkillImportDecisions } from './SkillImportDecisions';
import { ConnectionImportFollowUps, ConnectionImportRows } from './ConnectionImportRows';
import { connectionChoices, connectionsPending, type ConnectionPicks } from '../lib/connectionImport';
import type { ArtifactImportChoice, ArtifactImportEntry, ArtifactImportPreview, ArtifactImportRequest, ArtifactImportResult, BundleCopyUpdate, ConnectionImportNote, LivePage, Project, RepositoryBundleOrigin, SkillImportChoice } from '../types/generated';
import './ArtifactImportDialog.css';
import { isStrongDeclined } from '../lib/strongConfirm';

const MAX_BYTES = 64 * 1024 * 1024;
// Version 2 adds bundled custom skills and workflow refs, 3 the files of the Artifact; the
// older ones still import.
const BUNDLE_VERSIONS = [1, 2, 3];

/** One imported resource, as its choice and its name are keyed. */
const entryKey = (entry: Pick<ArtifactImportEntry, 'kind' | 'source_id'>) => `${entry.kind}:${entry.source_id}`;

/** The user's answer for one site the Artifact embeds; unanswered means refused. */
type EmbedDecision = 'add' | 'refuse';

/** A bundle already read from a repository: the dialog opens on it. */
export interface ArtifactImportBundle {
  content: string;
  filename: string;
  origin: RepositoryBundleOrigin;
  /** Rewrites the copy it was loaded as; `overwrite` once its changes here may be lost. */
  update_copy?: BundleCopyUpdate;
}

export function ArtifactImportDialog({ onClose, onImported, initialProjectId, initialBundle }: {
  onClose: () => void;
  onImported: (page: LivePage) => void;
  initialProjectId?: string;
  initialBundle?: ArtifactImportBundle;
}) {
  const { t, tp } = useT();
  const [content, setContent] = useState(initialBundle?.content ?? '');
  const [filename, setFilename] = useState(initialBundle?.filename ?? '');
  // KT-2202 — the repository bundle the content came from, until another file replaces it.
  const [bundleOrigin, setBundleOrigin] = useState<RepositoryBundleOrigin | null>(initialBundle?.origin ?? null);
  const fileInput = useRef<HTMLInputElement>(null);
  const folderInput = useRef<HTMLInputElement>(null);
  const chooseFile = useRef<HTMLButtonElement>(null);
  const [projectId, setProjectId] = useState(initialProjectId ?? '');
  const [projects, setProjects] = useState<Project[]>([]);
  const [choices, setChoices] = useState<ArtifactImportChoice[]>([]);
  const [skillChoices, setSkillChoices] = useState<SkillImportChoice[]>([]);
  const [connectionPicks, setConnectionPicks] = useState<ConnectionPicks>({});
  const [approvedExecIds, setApprovedExecIds] = useState<string[]>([]);
  const [embedDecisions, setEmbedDecisions] = useState<Record<string, EmbedDecision>>({});
  // KT-2324 — the names typed for created resources a local one already bears.
  const [names, setNames] = useState<Record<string, string>>({});
  // KT-2313 — update the Artifact already here, or add another; unset until one is found.
  const [updates, setUpdates] = useState<boolean | null>(initialBundle?.update_copy ? true : null);
  // KT-1820 — what becomes of the data already here, by dataset.
  const [dataPicks, setDataPicks] = useState<DataPicks>({});
  const [replaces, setReplaces] = useState(initialBundle?.update_copy === 'overwrite');
  // Imported, but some chosen sites could not be allowed: said before closing.
  const [partial, setPartial] = useState<ArtifactImportResult | null>(null);
  // KT-2203 — the Quick Prompts this import stored without a connection.
  const [followUps, setFollowUps] = useState<ConnectionImportNote[]>([]);
  const partialRef = useRef<ArtifactImportResult | null>(null);
  // Once imported, closing the dialog in any way opens the new Artifact.
  const dismiss = useCallback(() => {
    if (partialRef.current) onImported(partialRef.current.artifact);
    else onClose();
  }, [onClose, onImported]);
  const [preview, setPreview] = useState<ArtifactImportPreview | null>(null);
  const [dirty, setDirty] = useState(Boolean(initialBundle));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);
  const dialog = useRef<HTMLElement>(null);

  useEffect(() => {
    let active = true;
    void projectsApi.list().then(items => { if (active) setProjects(items); })
      .catch(cause => { if (active) setError(userError(cause)); });
    return () => { active = false; };
  }, []);

  // KT-2452 — callers pass their callbacks inline: the focus is set once on
  // open, or every parent render would move it back to the first field.
  const dismissRef = useRef(dismiss);
  useEffect(() => { dismissRef.current = dismiss; }, [dismiss]);

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    // The file input is hidden: its visible button is the dialog's first action.
    chooseFile.current?.focus();
    const keydown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !inFlight.current) { event.preventDefault(); dismissRef.current(); }
      if (event.key !== 'Tab') return;
      const items = Array.from(dialog.current?.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled), select:not(:disabled)') ?? []);
      const first = items[0]; const last = items.at(-1);
      if (event.shiftKey && document.activeElement === first) { event.preventDefault(); last?.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
    };
    window.addEventListener('keydown', keydown);
    return () => { window.removeEventListener('keydown', keydown); previous?.focus(); };
  }, []);

  const readFile = async (given: GivenFile[]) => {
    if (given.length === 0 || inFlight.current) return;
    inFlight.current = true; setBusy(true); setError(null); setPreview(null); setContent(''); setChoices([]); setSkillChoices([]);
    setConnectionPicks({}); setApprovedExecIds([]); setEmbedDecisions({}); setBundleOrigin(null); setNames({});
    setUpdates(null); setReplaces(false); setDataPicks({});
    try {
      if (given.reduce((total, { file }) => total + file.size, 0) > MAX_BYTES) throw new Error(t('pages.import.tooLarge'));
      const text = await readExport(given);
      const bundle = JSON.parse(text) as { kind?: unknown; version?: unknown };
      if (bundle?.kind !== 'kronn.artifact' || !BUNDLE_VERSIONS.includes(bundle.version as number)) throw new Error(t('pages.import.invalidFile'));
      setContent(text); setFilename(givenName(given)); setDirty(true);
    } catch (cause) { setError(refusalWithFallback(cause, t, userError(cause))); }
    finally { inFlight.current = false; setBusy(false); }
  };

  // Sites are not part of the reviewed digest: they change no imported
  // resource, and are only added to the allowed list once the import commits.
  const allowEmbedOrigins = (preview?.embed_origins ?? [])
    .filter(item => !item.already_allowed && embedDecisions[item.origin] === 'add')
    .map(item => item.origin);
  const copy = preview?.existing_copy;
  const toConfirm = !!updates && !!copy?.to_confirm;
  const request = (update = updates): ArtifactImportRequest => ({
    content, project_id: projectId || null, choices, approved_quick_exec_ids: approvedExecIds,
    preview_digest: preview?.digest ?? null, allow_embed_origins: allowEmbedOrigins,
    skill_choices: skillChoices,
    // The choices are checked when the import commits, not part of the digest.
    connection_choices: connectionChoices(preview?.connections ?? [], connectionPicks),
    // A bundle is tracked in its own project only: imported elsewhere it is a plain copy.
    ...(bundleOrigin && bundleOrigin.project_id === projectId ? { bundle_origin: bundleOrigin } : {}),
    // KT-2324 — a taken name is replaced by the one offered, or the one typed.
    names: (preview?.entries ?? []).flatMap(entry => entry.suggested_name
      ? [{ kind: entry.kind, source_id: entry.source_id, name: names[entryKey(entry)]?.trim() || entry.suggested_name }]
      : []),
    data_choices: update ? dataChoices(preview?.data ?? [], dataPicks) : [],
    ...(update ? { update_copy: replaces ? 'overwrite' : 'if_unchanged', ...(copy ? { update_seen: copy.seen } : {}) } : {}),
  });
  const takenNames = preview?.entries.filter(entry => entry.suggested_name).length ?? 0;
  const reviewed = !!preview && !dirty;
  const inspect = async () => {
    if (!content || inFlight.current) return;
    inFlight.current = true; setBusy(true); setError(null);
    try {
      let next = await pages.previewImport(request());
      // Already here: it is updated, unless another copy is asked for.
      if (next.existing_copy && updates === null) {
        next = await pages.previewImport(request(true));
        setUpdates(true);
      } else if (!next.existing_copy) setUpdates(null);
      setPreview(next); setDirty(false);
    }
    catch (cause) { setError(refusalWithFallback(cause, undefined, userError(cause))); setDirty(true); }
    finally { inFlight.current = false; setBusy(false); }
  };
  // Back from configuring a plugin the file needs (a new tab): the preview
  // offers the connection just made.
  const inspectRef = useRef(inspect);
  useEffect(() => { inspectRef.current = inspect; });
  // Not once the import is done: a partial commit keeps the dialog open.
  const awaitsConnection = !partial && !!preview?.connections?.some(need => need.candidates.length === 0);
  useEffect(() => {
    if (!awaitsConnection) return;
    const refresh = () => { void inspectRef.current(); };
    window.addEventListener('focus', refresh);
    return () => window.removeEventListener('focus', refresh);
  }, [awaitsConnection]);
  const commit = async () => {
    if (inFlight.current || dirty || !preview?.can_import) return;
    inFlight.current = true; setBusy(true); setError(null);
    try {
      const result = await pages.importArtifact(request());
      // What the server stored and left to configure, from its notes alone.
      const left = result.connection_notes ?? [];
      if (result.allowed_embed_origins.length > 0) void invalidateEmbedAllowedOrigins();
      window.dispatchEvent(new Event('kronn:pages-activated'));
      // Something is left to do: the dialog says what before it opens it.
      if (result.not_allowed_embed_origins.length > 0 || left.length > 0 || (result.warnings ?? []).length > 0
        || (result.disabled ?? []).length > 0 || (result.dropped ?? []).length > 0) {
        setFollowUps(left);
        // Set with the state: an Escape before the next effect must open the Artifact.
        partialRef.current = result;
        setPartial(result);
      } else onImported(result.artifact);
    } catch (cause) { if (!isStrongDeclined(cause)) { setError(refusalWithFallback(cause, undefined, userError(cause))); setDirty(true); } }
    finally { inFlight.current = false; setBusy(false); }
  };

  return <div className="artifact-import-backdrop" onMouseDown={event => {
    if (event.target === event.currentTarget && !inFlight.current) dismiss();
  }}>
    <section ref={dialog} className="artifact-import-dialog" role="dialog" aria-modal="true" aria-labelledby="artifact-import-title">
      <header><h2 id="artifact-import-title">{t('pages.import.title')}</h2>
        <button type="button" onClick={dismiss} disabled={busy} aria-label={t('common.close')}><X size={18} /></button></header>
      <p>{t('pages.import.hint')}</p>
      <div className="artifact-import-file">
        <span>{t('pages.import.file')}</span>
        {/* The native input is hidden: the browser draws its own English « Choose File / No file chosen ». */}
        <input ref={fileInput} type="file" hidden accept={EXPORT_ACCEPT} disabled={busy}
          aria-label={t('pages.import.file')}
          onChange={event => { void readFile(pickedFiles(event.target.files)); event.target.value = ''; }} />
        <input ref={folderInput} type="file" hidden webkitdirectory="" disabled={busy}
          aria-label={t('imp.pickFolder')}
          onChange={event => { void readFile(pickedFiles(event.target.files)); event.target.value = ''; }} />
        <div className="artifact-import-file-row">
          <button ref={chooseFile} type="button" disabled={busy} onClick={() => fileInput.current?.click()}>
            <Upload size={14} /> {t('pages.import.chooseFile')}
          </button>
          <button type="button" disabled={busy} onClick={() => folderInput.current?.click()}>
            <FolderOpen size={14} /> {t('imp.pickFolder')}
          </button>
          <small>{filename || t('pages.import.noFile')}</small>
        </div>
      </div>
      <label>{t('pages.import.project')}<select value={projectId} disabled={busy} onChange={event => {
        setProjectId(event.target.value); setUpdates(null); setReplaces(false); setDataPicks({}); setDirty(true);
      }}><option value="">{t('pages.import.noProject')}</option>
        {projects.map(project => <option key={project.id} value={project.id}>{project.name}</option>)}
      </select></label>
      {preview && <>
        <h3>{preview.title}</h3>
        {copy && <ImportCopyChoice copy={copy} chosen update={!!updates} disabled={busy}
          onUpdate={next => { setUpdates(next); setReplaces(false); setChoices([]); setDirty(true); }}
          confirm={toConfirm} confirmed={replaces} onConfirm={setReplaces} />}
        <ImportDataChoices data={updates ? preview.data : []} empty={preview.empty_data} picks={dataPicks} disabled={busy}
          onPick={setDataPicks} />
        {takenNames > 0 && <p className="artifact-import-warning artifact-import-taken" role="note" data-testid="import-names-taken">
          <AlertTriangle size={14} aria-hidden="true" />{tp('pages.import.namesTaken', takenNames)}</p>}
        {preview.entries.some(entry => entry.reason !== 'root') && <p className="artifact-import-note" data-testid="import-choice-hint">
          {t('pages.import.choiceHint', t('pages.import.automatic'), t('pages.import.createCopy'), t('pages.import.reuseLocal'))}</p>}
        <div className="artifact-import-entries">
          {preview.entries.map(entry => {
            const choice = choices.find(choice => choice.kind === entry.kind && choice.source_id === entry.source_id);
            const key = entryKey(entry);
            return <div className="artifact-import-entry" key={key}>
              <div><strong>{entry.name}</strong><small>{t(`pages.import.kind.${entry.kind}`)} · {t(`pages.import.status.${entry.disposition}`)}</small>
                <small>{t(`pages.import.reason.${entry.reason !== 'root' || entry.disposition === 'create' ? entry.reason
                  : entry.disposition === 'update' ? 'rootUpdate' : 'identical'}`)}</small>
                {entry.suggested_name && <div className="artifact-import-rename" data-testid="import-rename">
                  <small className="artifact-import-taken"><AlertTriangle size={12} aria-hidden="true" />{t(`pages.import.nameTaken.${entry.kind}`)}</small>
                  <label>{t('pages.import.importAs')}
                    <input value={names[key] ?? entry.suggested_name} maxLength={200} disabled={busy}
                      onChange={event => { const next = event.target.value; setNames(previous => ({ ...previous, [key]: next })); }} />
                  </label>
                </div>}
                {entry.quick_exec && <div className="artifact-import-exec">
                  {entry.quick_exec.previous && <><strong>{t('pages.import.commandReplaced')}</strong>
                    <pre>{JSON.stringify(entry.quick_exec.previous, null, 2)}</pre></>}
                  <strong>{t('pages.import.commandAndArgs')}</strong>
                  <pre>{JSON.stringify({ command: entry.quick_exec.command, args: entry.quick_exec.args }, null, 2)}</pre>
                  <label className="artifact-import-approval"><input type="checkbox" disabled={busy}
                    checked={approvedExecIds.includes(entry.source_id)} onChange={event => {
                      const checked = event.target.checked;
                      setApprovedExecIds(previous => checked ? [...previous, entry.source_id] : previous.filter(id => id !== entry.source_id));
                      setDirty(true);
                    }} />{t('pages.import.approveExec', entry.name)}</label>
                </div>}
                {entry.quick_api && <p className="artifact-import-api"><code>
                  {entry.quick_api.method ?? t('pages.import.methodUnspecified')} {entry.quick_api.endpoint}
                </code><small>{entry.quick_api.plugin}</small></p>}
              </div>
              {entry.reason !== 'root' && <select aria-label={t('pages.import.choice', entry.name)} disabled={busy}
                value={choice?.action ?? 'auto'} onChange={event => {
                  const action = event.target.value;
                  setChoices(previous => [...previous.filter(item => item.kind !== entry.kind || item.source_id !== entry.source_id),
                    ...(action === 'auto' ? [] : [{ kind: entry.kind, source_id: entry.source_id,
                      action: action as 'create' | 'reuse', target_id: action === 'reuse' ? entry.existing_id : null }])]);
                  setDirty(true);
                }}>
                <option value="auto">{t('pages.import.automatic')}</option>
                <option value="create">{t('pages.import.createCopy')}</option>
                {entry.existing_id && entry.reason !== 'retargeted' && <option value="reuse">{t('pages.import.reuseLocal')}</option>}
              </select>}
            </div>;
          })}
        </div>
        <SkillImportDecisions decisions={preview.skills} bindings={preview.bindings} choices={skillChoices} disabled={busy} t={t}
          onChoose={next => { setSkillChoices(next); setDirty(true); }} />
        <ImportReadmeNote content={content} className="artifact-import-note" />
        {(preview.pasted_ids_replaced ?? 0) > 0 && <p className="artifact-import-note" data-testid="import-pasted-ids">
          {tp('imp.pastedIds', preview.pasted_ids_replaced)}</p>}
        {preview.entries.some(entry => entry.quick_exec && !entry.quick_exec.approved)
          && <p className="artifact-import-note">{t('pages.import.execApprovalRequired')}</p>}
        {preview.embed_origins.length > 0 && <div className="artifact-import-embeds" data-testid="import-embed-origins">
          <strong><Globe size={14} aria-hidden="true" />{t('pages.import.embeds.title')}</strong>
          <p>{t('pages.import.embeds.hint')}</p>
          <ul>{preview.embed_origins.map(({ origin, already_allowed: allowed }) => {
            const decision = embedDecisions[origin];
            const decide = (next: EmbedDecision) => setEmbedDecisions(previous => ({ ...previous, [origin]: next }));
            return <li key={origin} className="artifact-import-embed" data-origin={origin}>
              <code>{origin}</code>
              {allowed
                ? <small className="artifact-import-embed-allowed"><Check size={12} aria-hidden="true" />{t('pages.import.embeds.alreadyAllowed')}</small>
                : <span className="artifact-import-embed-actions" role="group" aria-label={origin}>
                  <button type="button" aria-pressed={decision === 'add'} disabled={busy}
                    onClick={() => decide('add')}>{t('pages.import.embeds.add')}</button>
                  <button type="button" aria-pressed={decision === 'refuse'} disabled={busy}
                    onClick={() => decide('refuse')}>{t('pages.import.embeds.refuse')}</button>
                </span>}
            </li>;
          })}</ul>
        </div>}
        {preview.issues.length > 0 && <ul role="alert">{preview.issues.map(issue => <li key={issue}>{issue}</li>)}</ul>}
        <KeptFieldsNote content={content} className="artifact-import-warning" />
        {(() => {
          const masked = redactedFieldsIn(content);
          return masked.length > 0 && <div className="artifact-import-warning" role="note" data-testid="import-redacted-fields">
            <strong>{t('imp.redactedTitle')}</strong><p>{t('imp.redactedHint')}</p>
            <ul>{masked.map(field => <li key={`${field.kind}:${field.resource_id}:${field.field}:${field.line ?? ''}`} title={field.field}>{describeRedacted(field, t)}</li>)}</ul></div>;
        })()}
        <ConnectionImportRows needs={preview.connections ?? []} picks={connectionPicks} onPick={setConnectionPicks} disabled={busy} t={t} />
        <ImportScriptFiles content={content} projectId={projectId} />
        {preview.warnings.length > 0 && <div className="artifact-import-warning"><strong>{t('pages.import.configureLater')}</strong>
          <ul>{preview.warnings.map(warning => <li key={`${warning.kind}:${warning.id}`}>{t(`pages.import.warning.${warning.kind}`, warning.id)}</li>)}</ul></div>}
        {preview.page_runtime_left_out && <p className="artifact-import-note" role="note">{t('imp.runtimeLeftOut')}</p>}
        <p className="artifact-import-note">{t('pages.import.boundaries')}</p>
      </>}
      {error && <p className="artifact-import-error" role="alert">{error}</p>}
      {partial && <ConnectionImportFollowUps notes={followUps} t={t} />}
      {partial && partial.disabled.length > 0 && <p className="artifact-import-warning" role="note" data-testid="import-disabled-workflows">
        {t('pages.import.result.disabled', partial.disabled.join(', '))}</p>}
      {partial && <ImportDropped items={partial.dropped} />}
      {partial && (partial.warnings ?? []).length > 0 && <div className="artifact-import-warning" role="note" data-testid="import-result-warnings">
        <strong>{t('pages.import.result.warningsTitle')}</strong>
        <ul>{partial.warnings.map(warning => <li key={`${warning.kind}:${warning.id}`}>{t(`pages.import.warning.${warning.kind}`, warning.id)}</li>)}</ul></div>}
      {partial && partial.not_allowed_embed_origins.length > 0 && <div className="artifact-import-warning" role="alert" data-testid="import-embed-not-allowed">
        <strong>{t('pages.import.embeds.notAllowed')}</strong>
        <ul>{partial.not_allowed_embed_origins.map(origin => <li key={origin}><code>{origin}</code></li>)}</ul>
        {partial.embed_origins_error && <p>{partial.embed_origins_error}</p>}
        <p>{t('pages.import.embeds.notAllowedHint')}</p>
      </div>}
      {partial ? <footer>
        <Button variant="primary" onClick={() => onImported(partial.artifact)}>{t('pages.import.embeds.continue')}</Button>
      </footer> : <footer><Button onClick={onClose} disabled={busy}>{t('common.cancel')}</Button>
        {/* KT-2324 — one solid action: the check until a fresh preview, then the import. */}
        <Button variant={reviewed ? 'neutral' : 'primary'} onClick={() => void inspect()} disabled={busy || !content}
          icon={busy ? <Loader2 size={14} className="spin" /> : undefined}>{t('pages.import.preview')}</Button>
        {preview && <Button variant={reviewed ? 'primary' : 'neutral'} onClick={() => void commit()} disabled={busy || !reviewed || !preview.can_import || (toConfirm && !replaces) || (!!updates && dataPending(preview.data, dataPicks))}
          icon={<Upload size={14} />}>{t(preview.warnings.length || connectionsPending(preview.connections ?? [], connectionPicks)
            ? 'pages.import.confirmWithSetup' : updates ? 'imp.updateCopy' : 'pages.import.confirm')}</Button>}
      </footer>}
    </section>
  </div>;
}
