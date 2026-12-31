import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Download, FolderInput, ImagePlus, Images, Trash2, Upload } from 'lucide-react';
import { assets as assetsApi } from '../../lib/api';
import { triggerDownload } from '../../lib/downloadBlob';
import { formatRelativeTime } from '../../lib/relativeTime';
import { discussionPath } from '../../lib/routes';
import { userError } from '../../lib/userError';
import { useKronnNavigate } from '../../hooks/useKronnNavigate';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { useT } from '../../lib/I18nContext';
import type { Asset, AssetDetails, AssetSourceKind, AssetUsage, MediaRecipe, OlderGenerations } from '../../types/generated';
import { AppLink } from '../AppLink';
import { MediaRecipeLine } from '../MediaRecipeLine';
import { Button } from '../ui/Button';
import { Drawer } from '../ui/Drawer';
import { EmptyState } from '../ui/EmptyState';
import { Field } from '../ui/Field';
import { LoadingState } from '../ui/LoadingState';
import { SearchField } from '../ui/SearchField';
import { Select } from '../ui/Select';
import { useConfirm } from '../ui/useConfirm';
import { AssetPreview, AssetThumb } from './AssetPreview';
import './AssetLibrary.css';

const GENERAL = 'general';
const TYPES = ['image', 'video', 'audio', 'model'] as const;
const SOURCES: AssetSourceKind[] = ['media_job', 'upload', 'agent', 'discussion_file', 'extraction', 'copy'];

export interface AssetLibraryProps {
  /** The one space shown; absent, the reader picks among all of them. */
  projectId?: string;
  projects: { id: string; name: string }[];
  toast: (message: string, type: 'success' | 'error' | 'warning' | 'info') => void;
}

/** KT-2079 — the files of the library: every space, or the one of a project. */
interface Filter { space: string; q: string; type: string; source: string; tag: string }

export function AssetLibrary({ projectId, projects, toast }: AssetLibraryProps) {
  const { t, tp, locale } = useT();
  const bytes = useFormatBytes();
  const { confirm, dialog } = useConfirm();
  const [picked, setPicked] = useState('');
  const space = projectId ?? picked;
  // What a write goes to: with no space picked, General.
  const target = space && space !== GENERAL ? space : null;
  const [query, setQuery] = useState('');
  const [asked, setAsked] = useState('');
  const [type, setType] = useState('');
  const [source, setSource] = useState('');
  const [tag, setTag] = useState('');
  const [page, setPage] = useState<{ filter: Filter; files: Asset[]; cursor: string | undefined } | null>(null);
  const [failedFilter, setFailedFilter] = useState<Filter | null>(null);
  const [facts, setFacts] = useState<{ space: string; usage: AssetUsage | null; older: OlderGenerations | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const [openId, setOpenId] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const picker = useRef<HTMLInputElement>(null);
  const filtered = !!(asked || type || source || tag);

  useEffect(() => {
    const wait = setTimeout(() => setAsked(query.trim()), 250);
    return () => clearTimeout(wait);
  }, [query]);

  const filter = useMemo<Filter>(() => ({ space, q: asked, type, source, tag }), [space, asked, type, source, tag]);
  // An answer to an earlier question never replaces the current one.
  const latest = useRef(filter);
  useEffect(() => {
    latest.current = filter;
    let gone = false;
    assetsApi.list(filter)
      .then(page => {
        if (gone) return;
        setPage({ filter, files: page.assets, cursor: page.next_cursor });
        setFailedFilter(null);
      })
      .catch(() => { if (!gone) setFailedFilter(filter); });
    return () => { gone = true; };
  }, [filter, round]);

  useEffect(() => {
    let gone = false;
    const none = () => null;
    void Promise.all([
      space ? assetsApi.usage(target).catch(none) : null,
      assetsApi.older(space || null).catch(none),
    ]).then(([used, found]) => {
      if (gone) return;
      setFacts({ space, usage: used, older: found });
    });
    return () => { gone = true; };
  }, [space, target, round]);

  // What another space answered is neither shown nor acted on in this one.
  const files = page && page.filter.space === space ? page.files : null;
  const cursor = page?.filter === filter ? page.cursor : undefined;
  const failed = failedFilter === filter;
  const { usage, older } = facts?.space === space ? facts : { usage: null, older: null };

  const again = () => setRound(value => value + 1);
  const clear = () => { setQuery(''); setAsked(''); setType(''); setSource(''); setTag(''); };
  const spaceName = useCallback((id: string | null) => (
    id === null ? t('assets.general') : projects.find(project => project.id === id)?.name ?? t('assets.unknownProject')
  ), [projects, t]);

  const more = async () => {
    try {
      const page = await assetsApi.list({ ...filter, ...(cursor ? { cursor } : {}) });
      if (latest.current !== filter) return;
      setPage(known => (known?.filter === filter
        ? { filter, files: [...known.files, ...page.assets], cursor: page.next_cursor } : known));
    } catch (error) {
      toast(userError(error), 'error');
    }
  };

  const upload = async (list: FileList | null) => {
    if (!list?.length) return;
    setBusy(true);
    let added = 0;
    try {
      for (const file of Array.from(list)) {
        await assetsApi.upload(file, target);
        added += 1;
      }
    } catch (error) {
      toast(userError(error), 'error');
    } finally {
      setBusy(false);
      if (picker.current) picker.current.value = '';
      if (added) {
        toast(tp('assets.added', added), 'success');
        again();
      }
    }
  };

  const bringOlder = async () => {
    if (!older) return;
    const yes = await confirm({
      title: tp('assets.older.confirmTitle', older.files),
      message: t('assets.older.confirmBody', bytes(older.bytes)),
      confirmLabel: tp('assets.older.action', older.files),
    });
    if (!yes) return;
    setBusy(true);
    try {
      const done = await assetsApi.importOlder(space || null);
      toast(done.refused ? t('assets.older.partial', done.added, done.refused) : tp('assets.added', done.added),
        done.refused ? 'warning' : 'success');
    } catch (error) {
      toast(userError(error), 'error');
    } finally {
      setBusy(false);
      again();
    }
  };

  return (
    <section className="asset-library" aria-label={t('assets.title')}>
      <div className="asset-library-bar">
        <SearchField label={t('assets.search')} placeholder={t('assets.search')} value={query} onChange={setQuery} />
        {!projectId && (
          <Select
            aria-label={t('assets.space')}
            value={picked}
            onChange={setPicked}
            options={[
              { value: '', label: t('assets.allSpaces') },
              { value: GENERAL, label: t('assets.general') },
              ...projects.map(project => ({ value: project.id, label: project.name })),
            ]}
          />
        )}
        <Select
          aria-label={t('assets.type')}
          value={type}
          onChange={setType}
          options={[{ value: '', label: t('assets.allTypes') }, ...TYPES.map(value => ({ value, label: t(`assets.type.${value}`) }))]}
        />
        <Select
          aria-label={t('assets.source')}
          value={source}
          onChange={setSource}
          options={[{ value: '', label: t('assets.allSources') }, ...SOURCES.map(value => ({ value, label: t(`assets.source.${value}`) }))]}
        />
        <input ref={picker} type="file" multiple hidden onChange={event => void upload(event.target.files)} data-testid="asset-upload" />
        <Button variant="primary" icon={<Upload size={14} />} disabled={busy} onClick={() => picker.current?.click()}>
          {t('assets.add')}
        </Button>
      </div>
      {tag && (
        <button type="button" className="asset-tag" data-active onClick={() => setTag('')} aria-label={t('assets.clearTag', tag)}>
          #{tag} ×
        </button>
      )}
      {usage && (
        <p className="asset-library-usage">
          {tp('assets.usage', usage.files, bytes(usage.bytes), bytes(usage.limits.scope_mb * 1_000_000))}
        </p>
      )}
      {older && older.files > 0 && (
        <div className="asset-library-older" role="note">
          <span>{tp('assets.older.found', older.files, bytes(older.bytes))}</span>
          <Button size="sm" icon={<ImagePlus size={14} />} disabled={busy} onClick={() => void bringOlder()}>
            {tp('assets.older.action', older.files)}
          </Button>
        </div>
      )}
      {failed && (
        <div className="asset-library-older" role="alert">
          <span>{t('assets.loadFailed')}</span>
          <Button size="sm" onClick={again}>{t('assets.retry')}</Button>
        </div>
      )}
      {!files && !failed && <LoadingState message={t('assets.loading')} />}
      {files?.length === 0 && (filtered
        ? <EmptyState kind="noResult" title={t('assets.noResult')} onClear={clear} />
        : (
          <EmptyState
            kind="firstUse"
            icon={<Images size={28} />}
            title={t('assets.empty')}
            description={t('assets.emptyHint')}
            action={{ label: t('assets.add'), onClick: () => picker.current?.click(), primary: false }}
          />
        ))}
      {!!files?.length && (
        <ul className="asset-grid">
          {files.map(asset => (
            <li key={asset.id}>
              <button type="button" className="asset-tile" onClick={() => setOpenId(asset.id)}>
                <AssetThumb asset={asset} />
                <span className="asset-tile-name" title={asset.name}>{asset.name}</span>
                <span className="asset-tile-meta">
                  {!space && <span>{spaceName(asset.project_id)}</span>}
                  <span>{bytes(asset.size)}</span>
                  <span>{formatRelativeTime(asset.created_at, locale)}</span>
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      {cursor && <Button className="asset-library-more" onClick={() => void more()}>{t('assets.more')}</Button>}
      {openId && (
        <AssetDetail
          key={openId}
          id={openId}
          projects={projects}
          spaceName={spaceName}
          toast={toast}
          confirm={confirm}
          onTag={value => { setOpenId(null); setTag(value); }}
          onChanged={asset => setPage(known => known && { ...known, files: known.files.map(file => (file.id === asset.id ? asset : file)) })}
          onReload={again}
          onClose={() => setOpenId(null)}
        />
      )}
      {dialog}
    </section>
  );
}

function RoomLink({ id, title }: { id: string; title: string }) {
  const nav = useKronnNavigate();
  return <AppLink to={discussionPath(id)} onNavigate={() => nav.toDiscussion(id)}>{title}</AppLink>;
}

function recipeOf(json: string | undefined): MediaRecipe | null {
  if (!json) return null;
  try {
    return JSON.parse(json) as MediaRecipe;
  } catch {
    return null;
  }
}

function AssetDetail({ id, projects, spaceName, toast, confirm, onTag, onChanged, onReload, onClose }: {
  id: string;
  projects: AssetLibraryProps['projects'];
  spaceName: (id: string | null) => string;
  toast: AssetLibraryProps['toast'];
  confirm: ReturnType<typeof useConfirm>['confirm'];
  onTag: (tag: string) => void;
  onChanged: (asset: Asset) => void;
  onReload: () => void;
  onClose: () => void;
}) {
  const { t, tp, locale } = useT();
  const bytes = useFormatBytes();
  const [details, setDetails] = useState<AssetDetails | null>(null);
  const [failed, setFailed] = useState(false);
  const [stalled, setStalled] = useState(false);
  const [draft, setDraft] = useState<{ name: string; description: string; tags: string } | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let gone = false;
    assetsApi.details(id)
      .then(found => { if (!gone) setDetails(found); })
      .catch(() => { if (!gone) setFailed(true); });
    return () => { gone = true; };
  }, [id]);

  // The server compares old attachments a part at a time.
  useEffect(() => {
    if (!details?.checking || stalled) return;
    const timer = setTimeout(() => {
      assetsApi.details(id)
        .then(found => setDetails(known => known && { ...found, asset: known.asset }))
        // What is already shown stays right, only incomplete.
        .catch(() => setStalled(true));
    }, 500);
    return () => clearTimeout(timer);
  }, [details, id, stalled]);

  const asset = details?.asset;
  const saved = asset && { name: asset.name, description: asset.description, tags: asset.tags.join(', ') };
  const shown = draft ?? saved;
  const changed = !!draft && !!saved && (
    draft.name !== saved.name || draft.description !== saved.description || draft.tags !== saved.tags
  );
  const date = (iso: string) => new Date(iso).toLocaleString(locale, { dateStyle: 'medium', timeStyle: 'short' });

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    try {
      await work();
    } catch (error) {
      toast(userError(error), 'error');
    } finally {
      setBusy(false);
    }
  };
  const save = () => run(async () => {
    if (!details || !draft) return;
    const next = await assetsApi.update(id, { name: draft.name, description: draft.description, tags: draft.tags.split(',') });
    setDetails({ ...details, asset: next });
    setDraft(null);
    onChanged(next);
    toast(t('assets.saved'), 'success');
  });
  const close = async () => {
    if (changed && !(await confirm({
      title: t('assets.unsavedTitle'), message: t('assets.unsavedBody'), confirmLabel: t('assets.unsavedLeave'), tone: 'danger',
    }))) return;
    onClose();
  };
  const remove = async () => {
    if (!details || !asset || !(await confirm({
      title: t('assets.deleteTitle', asset.name),
      message: `${t('assets.deleteBody')} ${t('assets.deleteKeeps', details.discussions.length, details.spaces.length, details.exports.length)}${details.checking ? ` ${t('assets.placesUnfinished')}` : ''}`,
      confirmLabel: t('assets.delete'), tone: 'danger',
    }))) return;
    await run(async () => {
      await assetsApi.remove(id);
      toast(t('assets.deleted'), 'success');
      onReload();
      onClose();
    });
  };

  return (
    <Drawer open title={asset?.name ?? t('assets.title')} onClose={() => void close()}>
      {failed && <p role="alert">{t('assets.loadFailed')}</p>}
      {!details && !failed && <LoadingState message={t('assets.loading')} />}
      {asset && shown && saved && (
        <div className="asset-detail">
          <AssetPreview asset={asset} unavailable={t('assets.previewFailed')} />
          <p className="asset-tile-meta">
            <span>{spaceName(asset.project_id)}</span>
            <span>{asset.media_type}</span>
            <span>{bytes(asset.size)}</span>
          </p>
          <div className="asset-detail-actions">
            <Button
              icon={<Download size={14} />}
              disabled={busy}
              onClick={() => void run(async () => triggerDownload(asset.name, await assetsApi.content(id)))}
            >
              {t('assets.download')}
            </Button>
            <Button variant="danger" icon={<Trash2 size={14} />} disabled={busy} onClick={() => void remove()}>
              {t('assets.delete')}
            </Button>
          </div>
          <Field label={t('assets.name')}>
            <input value={shown.name} onChange={event => setDraft({ ...shown, name: event.target.value })} />
          </Field>
          <Field label={t('assets.description')} help={asset.description ? undefined : t('assets.descriptionHelp')}>
            <textarea rows={3} value={shown.description} onChange={event => setDraft({ ...shown, description: event.target.value })} />
          </Field>
          <Field label={t('assets.tags')} help={t('assets.tagsHelp')}>
            <input value={shown.tags} onChange={event => setDraft({ ...shown, tags: event.target.value })} />
          </Field>
          {asset.tags.length > 0 && (
            <div className="asset-tags">
              {asset.tags.map(value => (
                <button type="button" className="asset-tag" key={value} onClick={() => onTag(value)}>#{value}</button>
              ))}
            </div>
          )}
          {changed && (
            <div className="asset-detail-actions">
              <Button variant="primary" disabled={busy || !shown.name.trim()} onClick={() => void save()}>{t('assets.save')}</Button>
              <Button variant="ghost" disabled={busy} onClick={() => setDraft(null)}>{t('assets.cancel')}</Button>
            </div>
          )}
          <h3>{t('assets.origins')}</h3>
          <ul className="asset-origins">
            {details.origins.map((origin, index) => (
              <li key={`${origin.source.kind}-${index}`}>
                <strong>{t(`assets.source.${origin.source.kind}`)}</strong>
                <span>{date(origin.source.made_at ?? origin.source.created_at)}</span>
                {origin.source.made_at && <span>{t('assets.addedOn', date(origin.source.created_at))}</span>}
                {origin.source.discussion_id && (origin.discussion_title
                  ? <RoomLink id={origin.source.discussion_id} title={origin.discussion_title} />
                  : <span>{t('assets.discussionGone')}</span>)}
                {origin.source.cli_session !== undefined && (
                  <span>{t('assets.cliSession', origin.session_agent ?? origin.source.creator, origin.source.cli_session)}</span>
                )}
                {origin.source.prompt && <blockquote>{origin.source.prompt}</blockquote>}
                {recipeOf(origin.source.recipe_json)?.model && <code>{recipeOf(origin.source.recipe_json)?.model}</code>}
                <MediaRecipeLine recipe={recipeOf(origin.source.recipe_json)} t={t} />
              </li>
            ))}
          </ul>
          <h3>{t('assets.present')}</h3>
          <ul className="asset-places">
            {details.discussions.map(place => (
              <li key={place.discussion_id}><RoomLink id={place.discussion_id} title={place.title} /></li>
            ))}
            {details.spaces.map(other => <li key={other ?? GENERAL}>{t('assets.alsoIn', spaceName(other))}</li>)}
            {details.checking && !stalled && <li role="status">{t('assets.checking')}</li>}
            {details.checking && stalled && (
              <li role="alert">
                {t('assets.placesUnfinished')}{' '}
                <Button size="sm" onClick={() => setStalled(false)}>{t('assets.retry')}</Button>
              </li>
            )}
            {!details.checking && !details.discussions.length && !details.spaces.length && <li>{t('assets.presentNone')}</li>}
          </ul>
          {details.exports.length > 0 && (
            <>
              <h3>{t('assets.exports')}</h3>
              <p className="asset-detail-hint">{t('assets.exportsHelp')}</p>
              <ul className="asset-origins">
                {details.exports.map(made => (
                  <li key={`${made.folder}/${made.path}`}>
                    <strong>{made.project_name ?? made.folder}</strong>
                    <code title={`${made.folder}/${made.path}`}>{made.path}</code>
                    <span className="asset-tile-meta">
                      <span>{date(made.exported_at)}</span>
                      {made.width && made.height && <span>{made.width} × {made.height}</span>}
                      <span>{bytes(made.size)}</span>
                      {made.times > 1 && <span>{tp('assets.times', made.times)}</span>}
                    </span>
                    {made.cli_session !== undefined && <span>{t('assets.cliSession', made.creator, made.cli_session)}</span>}
                  </li>
                ))}
              </ul>
            </>
          )}
          <Field label={t('assets.copyTo')}>
            <Select
              value=""
              placeholder={t('assets.copyPick')}
              disabled={busy}
              onChange={value => void run(async () => {
                const copied = await assetsApi.copy(id, value === GENERAL ? null : value);
                toast(t(copied.already_there ? 'assets.copyThere' : 'assets.copied', spaceName(copied.asset.project_id)), 'success');
                onReload();
              })}
              options={[
                ...(asset.project_id === null ? [] : [{ value: GENERAL, label: t('assets.general') }]),
                ...projects.filter(project => project.id !== asset.project_id).map(project => ({ value: project.id, label: project.name })),
              ]}
            />
          </Field>
          <p className="asset-detail-hint"><FolderInput size={14} aria-hidden="true" /> {t('assets.exportHint')}</p>
        </div>
      )}
    </Drawer>
  );
}
