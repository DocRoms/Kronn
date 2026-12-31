import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Download, FolderInput, ImagePlus, Images, Trash2, Upload, X } from 'lucide-react';
import { assets as assetsApi } from '../../lib/api';
import { triggerDownload } from '../../lib/downloadBlob';
import { formatRelativeTime } from '../../lib/relativeTime';
import { discussionPath } from '../../lib/routes';
import { userError } from '../../lib/userError';
import { useAssetSearch } from '../../hooks/useAssetSearch';
import { useKronnNavigate } from '../../hooks/useKronnNavigate';
import { useFormatBytes } from '../../hooks/useFormatBytes';
import { useT } from '../../lib/I18nContext';
import type {
  Asset, AssetDetails, AssetPage, AssetSort, AssetSourceKind, AssetTagCount, AssetUsage, AssetUse, MediaRecipe, OlderGenerations,
} from '../../types/generated';
import { AppLink } from '../AppLink';
import { FilterFold } from '../FilterFold';
import { MediaRecipeLine } from '../MediaRecipeLine';
import { Button } from '../ui/Button';
import { Drawer } from '../ui/Drawer';
import { EmptyState } from '../ui/EmptyState';
import { Field } from '../ui/Field';
import { ListHeader } from '../ui/ListHeader';
import { LoadingState } from '../ui/LoadingState';
import { Pagination } from '../ui/Pagination';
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

const AGES = ['1', '7', '30', '365'] as const;
const USES: AssetUse[] = ['discussion', 'exported', 'none'];
const SORTS: AssetSort[] = ['newest', 'oldest', 'name', 'largest', 'smallest'];
const PAGE_SIZES = [24, 48, 96, 192];
const PAGE_SIZE = 48;
/** As many as the server deletes in one request. */
const MAX_SELECTION = 1_000;
const NOTHING: ReadonlySet<string> = new Set();
/** The filters behind the « Filters » button of a phone; the search stays outside. */
const FILTERS = ['space', 'type', 'tag', 'source', 'since_days', 'used'] as const;

/** KT-2079 — the files of the library: every space, or the one of a project. */
export function AssetLibrary({ projectId, projects, toast }: AssetLibraryProps) {
  const { t, tp, locale } = useT();
  const bytes = useFormatBytes();
  const { confirm, dialog } = useConfirm();
  const { params, text: asked, change } = useAssetSearch(projectId);
  const value = (name: string) => params.get(name) ?? '';
  const space = projectId ?? value('space');
  // What a write goes to: with no space picked, General.
  const target = space && space !== GENERAL ? space : null;
  const sort = value('sort') || 'newest';
  const pageSize = PAGE_SIZES.find(size => String(size) === value('size')) ?? PAGE_SIZE;
  const [found, setFound] = useState<{ asked: string; space: string; page: AssetPage } | null>(null);
  const [failedAsk, setFailedAsk] = useState<string | null>(null);
  const [facts, setFacts] = useState<{ space: string; usage: AssetUsage | null; older: OlderGenerations | null; tags: AssetTagCount[] } | null>(null);
  // A selection belongs to one question: a filter, or the browser's own way back, ends it.
  // Files that are no longer listed are never deleted unseen.
  const question = [space, value('q'), ...FILTERS.map(name => value(name))].join('\n');
  const [selection, setSelection] = useState({ question, ids: NOTHING });
  if (selection.question !== question) setSelection({ question, ids: NOTHING });
  const selected = selection.question === question ? selection.ids : NOTHING;
  const setSelected = useCallback((next: (known: ReadonlySet<string>) => ReadonlySet<string>) => (
    setSelection(known => ({ ...known, ids: next(known.ids) }))
  ), []);
  // The selection on screen now, for an answer that comes back later.
  const latest = useRef(selection);
  useLayoutEffect(() => { latest.current = selection; }, [selection]);
  const [busy, setBusy] = useState(false);
  const [openId, setOpenId] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const picker = useRef<HTMLInputElement>(null);
  const top = useRef<HTMLElement>(null);
  const active = FILTERS.filter(name => value(name)).length;
  const filtered = active > 0 || !!value('q');

  // What is typed goes to the address once the typing pauses; a cleared address empties the field.
  const [typed, setTyped] = useState({ text: value('q'), from: value('q') });
  if (typed.from !== value('q')) setTyped({ text: value('q'), from: value('q') });
  const query = typed.text;
  useEffect(() => {
    if (query.trim() === typed.from) return;
    const wait = setTimeout(() => {
      change({ q: query.trim() }, { replace: true });
    }, 250);
    return () => clearTimeout(wait);
  }, [query, typed.from, change]);

  const filter = useMemo(() => {
    const own = new URLSearchParams(asked);
    const get = (name: string) => own.get(name) ?? '';
    return {
      space, q: get('q'), type: get('type'), source: get('source'), tag: get('tag'), since_days: get('since_days'),
      used: get('used'), sort: get('sort'), page: get('page') || '1', limit: String(pageSize),
    };
  }, [asked, space, pageSize]);
  // An answer to an earlier question never replaces the current one.
  useEffect(() => {
    let gone = false;
    assetsApi.list(filter)
      .then(page => {
        if (gone) return;
        setFound({ asked, space, page });
        setFailedAsk(null);
      })
      .catch(() => { if (!gone) setFailedAsk(asked); });
    return () => { gone = true; };
  }, [filter, asked, space, round]);

  useEffect(() => {
    let gone = false;
    const none = () => null;
    void Promise.all([
      space ? assetsApi.usage(target).catch(none) : null,
      assetsApi.older(space || null).catch(none),
      assetsApi.tags(space).catch((): AssetTagCount[] => []),
    ]).then(([used, older, tags]) => {
      if (gone) return;
      setFacts({ space, usage: used, older, tags });
    });
    return () => { gone = true; };
  }, [space, target, round]);

  // What another space answered is neither shown nor acted on in this one.
  const shown = found?.space === space ? found.page : null;
  const files = shown?.assets ?? null;
  const waiting = !!found && found.asked !== asked;
  const failed = failedAsk === asked;
  const { usage, older, tags } = facts?.space === space ? facts : { usage: null, older: null, tags: [] };

  const again = () => setRound(value => value + 1);
  const clear = () => change({ q: '', ...Object.fromEntries(FILTERS.map(name => [name, ''])) });
  const goTo = (page: number) => {
    change({ page: page > 1 ? String(page) : '' });
    top.current?.scrollIntoView?.({ block: 'start' });
  };
  const pick = (id: string, on: boolean) => setSelected(known => {
    const next = new Set(known);
    if (on && next.size < MAX_SELECTION) next.add(id); else next.delete(id);
    return next;
  });
  const onPage = files?.filter(file => selected.has(file.id)).length ?? 0;
  const pickPage = (on: boolean) => setSelected(known => {
    const next = new Set(known);
    for (const file of files ?? []) {
      if (!on) next.delete(file.id);
      else if (next.size < MAX_SELECTION) next.add(file.id);
    }
    return next;
  });
  const spaceName = useCallback((id: string | null) => (
    id === null ? t('assets.general') : projects.find(project => project.id === id)?.name ?? t('assets.unknownProject')
  ), [projects, t]);

  const removeSelected = async () => {
    // One selection from the first request to the last: if it changes on the way, nothing is
    // asked, deleted or selected in its place.
    let own = selection;
    setBusy(true);
    try {
      const known = await assetsApi.selection([...own.ids]);
      if (latest.current !== own) return;
      const { ids } = known;
      // Deleted from another tab since: only what is left is asked about.
      if (ids.length < own.ids.size) {
        own = { question: own.question, ids: new Set(ids) };
        setSelection(own);
        again();
      }
      if (!ids.length) {
        toast(t('assets.many.allGone'), 'info');
        return;
      }
      const elsewhere = [
        known.in_discussions ? tp('assets.many.inDiscussions', known.in_discussions) : '',
        known.exported ? tp('assets.many.exported', known.exported) : '',
        known.other_spaces ? tp('assets.many.otherSpaces', known.other_spaces) : '',
      ].filter(Boolean);
      const yes = await confirm({
        title: tp('assets.many.title', ids.length),
        message: [t('assets.many.body', bytes(known.bytes)), ...elsewhere].join(' '),
        confirmLabel: tp('assets.many.delete', ids.length), tone: 'danger',
      });
      if (!yes || latest.current !== own) return;
      const done = await assetsApi.removeAll(ids);
      setSelection(now => (now === own ? { question: now.question, ids: new Set(done.failed.map(file => file.id)) } : now));
      if (done.deleted.length) toast(tp('assets.many.deleted', done.deleted.length), 'success');
      if (done.failed.length) {
        toast(t('assets.many.failed', done.failed.map(file => `${file.name} (${file.reason})`).join(', ')), 'error');
      }
      again();
    } catch (error) {
      toast(userError(error), 'error');
    } finally {
      setBusy(false);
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

  const add = (
    <Button variant="primary" icon={<Upload size={14} />} disabled={busy} onClick={() => picker.current?.click()}>
      {t('assets.add')}
    </Button>
  );
  const choice = (name: (typeof FILTERS)[number], label: string, all: string, options: { value: string; label: string }[]) => (
    <Select
      aria-label={t(label)}
      data-active={value(name) ? true : undefined}
      value={value(name)}
      onChange={next => change({ [name]: next })}
      options={[{ value: '', label: t(all) }, ...options]}
    />
  );
  const tagOptions = tags.map(found => ({ value: found.tag, label: `#${found.tag} (${found.files})` }));
  // A tag of the address that no file has any more still shows as the filter it is.
  if (value('tag') && !tags.some(found => found.tag === value('tag'))) {
    tagOptions.unshift({ value: value('tag'), label: `#${value('tag')}` });
  }

  return (
    <section ref={top} className="asset-library" aria-label={t('assets.title')} aria-busy={waiting || undefined}>
      <input ref={picker} type="file" multiple hidden onChange={event => void upload(event.target.files)} data-testid="asset-upload" />
      {!projectId && <ListHeader title={t('assets.title')} description={t('assets.pageHint')} actions={add} />}
      <div className="asset-library-bar">
        <SearchField
          label={t('assets.search')}
          placeholder={t('assets.search')}
          value={query}
          onChange={text => setTyped(known => ({ ...known, text }))}
        />
        {projectId && add}
      </div>
      <div className="asset-library-filters">
        <FilterFold label={t('assets.filters')} activeCount={active}>
          {!projectId && choice('space', 'assets.space', 'assets.allSpaces', [
            { value: GENERAL, label: t('assets.general') },
            ...projects.map(project => ({ value: project.id, label: project.name })),
          ])}
          {choice('type', 'assets.type', 'assets.allTypes', TYPES.map(value => ({ value, label: t(`assets.type.${value}`) })))}
          {choice('tag', 'assets.tag', 'assets.allTags', tagOptions)}
          {choice('source', 'assets.source', 'assets.allSources', SOURCES.map(value => ({ value, label: t(`assets.source.${value}`) })))}
          {choice('since_days', 'assets.since', 'assets.anyDate', AGES.map(value => ({ value, label: t(`assets.since.${value}`) })))}
          {choice('used', 'assets.used', 'assets.anyUse', USES.map(value => ({ value, label: t(`assets.used.${value}`) })))}
          {filtered && <Button variant="ghost" icon={<X size={14} />} onClick={clear}>{t('assets.clearFilters')}</Button>}
        </FilterFold>
      </div>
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
      {!!files?.length && shown && (
        <>
          <div className="asset-library-selection" data-active={selected.size > 0 || undefined}>
            <label className="asset-check">
              <input
                type="checkbox"
                disabled={waiting || busy}
                checked={onPage === files.length}
                ref={box => { if (box) box.indeterminate = onPage > 0 && onPage < files.length; }}
                onChange={event => pickPage(event.target.checked)}
              />
              <span>{selected.size ? tp('assets.many.selected', selected.size) : t('assets.many.selectPage')}</span>
            </label>
            {selected.size > 0 && (
              <>
                <Button size="sm" variant="danger" icon={<Trash2 size={14} />} disabled={busy || waiting} onClick={() => void removeSelected()}>
                  {tp('assets.many.delete', selected.size)}
                </Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setSelected(() => NOTHING)}>{t('assets.many.clear')}</Button>
                {selected.size >= MAX_SELECTION && <span role="status">{t('assets.many.limit', MAX_SELECTION)}</span>}
              </>
            )}
            <span className="asset-library-count">{tp('assets.count', shown.total)}</span>
            <Select
              size="sm"
              aria-label={t('assets.sort')}
              value={sort}
              onChange={next => change({ sort: next === 'newest' ? '' : next })}
              options={SORTS.map(value => ({ value, label: t(`assets.sort.${value}`) }))}
            />
          </div>
          <ul className="asset-grid">
            {files.map(asset => (
              <li key={asset.id} data-selected={selected.has(asset.id) || undefined}>
                <button type="button" className="asset-tile" onClick={() => setOpenId(asset.id)}>
                  <AssetThumb asset={asset} />
                  <span className="asset-tile-name" title={asset.name}>{asset.name}</span>
                  <span className="asset-tile-meta">
                    {!space && <span>{spaceName(asset.project_id)}</span>}
                    <span>{bytes(asset.size)}</span>
                    <span>{formatRelativeTime(asset.created_at, locale)}</span>
                  </span>
                </button>
                <label className="asset-check asset-tile-check">
                  <input
                    type="checkbox"
                    aria-label={t('assets.many.select', asset.name)}
                    disabled={waiting || busy || (selected.size >= MAX_SELECTION && !selected.has(asset.id))}
                    checked={selected.has(asset.id)}
                    onChange={event => pick(asset.id, event.target.checked)}
                  />
                </label>
              </li>
            ))}
          </ul>
          <Pagination
            label={t('assets.pages')}
            page={shown.page}
            pageSize={pageSize}
            total={shown.total}
            onPage={goTo}
            pageSizes={PAGE_SIZES}
            onPageSize={size => change({ size: size === PAGE_SIZE ? '' : String(size) })}
          />
        </>
      )}
      {openId && (
        <AssetDetail
          key={openId}
          id={openId}
          projects={projects}
          spaceName={spaceName}
          toast={toast}
          confirm={confirm}
          onTag={tag => { setOpenId(null); change({ tag }); }}
          onChanged={asset => setFound(known => known && {
            ...known, page: { ...known.page, assets: known.page.assets.map(file => (file.id === asset.id ? asset : file)) },
          })}
          onReload={again}
          onRemoved={() => pick(openId, false)}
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

function AssetDetail({ id, projects, spaceName, toast, confirm, onTag, onChanged, onReload, onRemoved, onClose }: {
  id: string;
  projects: AssetLibraryProps['projects'];
  spaceName: (id: string | null) => string;
  toast: AssetLibraryProps['toast'];
  confirm: ReturnType<typeof useConfirm>['confirm'];
  onTag: (tag: string) => void;
  onChanged: (asset: Asset) => void;
  onReload: () => void;
  onRemoved: () => void;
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
      onRemoved();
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
