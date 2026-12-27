import { useEffect, useState } from 'react';
import { ListTodo } from 'lucide-react';
import type { DefaultTodoStatus } from '../types/generated';
import { pages as pagesApi } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { refusalWithFallback, userError } from '../lib/userError';
import { safeGetItem, safeSetItem } from '../lib/safeStorage';
import { useConfirm } from './ui/useConfirm';
import './DefaultTodoOffer.css';

/** S7 — the shipped board a person chose to keep theirs over: asked again only for a newer one. */
const DEFAULT_TODO_KEPT_KEY = 'kronn:defaultTodoUpdateKept';

export interface DefaultTodoOfferProps {
  /** Changes whenever the Page list does, so a deletion is noticed. */
  refreshKey: unknown;
  onInstalled: (pageId: string) => void;
}

/**
 * KT-1030 — Kronn's own todo board, offered again only when it is absent:
 * after its deletion, or when the user kept a todo page of their own.
 */
export function DefaultTodoOffer({ refreshKey, onInstalled }: DefaultTodoOfferProps) {
  const { t } = useT();
  const [status, setStatus] = useState<DefaultTodoStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { confirm, dialog } = useConfirm();

  useEffect(() => {
    let active = true;
    pagesApi.defaultTodo()
      .then(next => { if (active) setStatus(next); })
      .catch(() => { /* nothing to offer without a status */ });
    return () => { active = false; };
  }, [refreshKey]);

  const [keptVersion, setKeptVersion] = useState<string | null>(() => safeGetItem(DEFAULT_TODO_KEPT_KEY));
  const keepMine = (version: string) => {
    safeSetItem(DEFAULT_TODO_KEPT_KEY, version);
    setKeptVersion(version);
  };

  const install = useAsyncGuard(async () => {
    try {
      const next = await pagesApi.installDefaultTodo();
      setStatus(next);
      setError(null);
      if (next.page_id) onInstalled(next.page_id);
    } catch (cause) {
      setError(refusalWithFallback(cause, undefined, userError(cause)));
    }
  });

  // KT-2344 — a board the person edited keeps their version: Kronn says a newer one exists,
  // until they apply it or keep theirs over this one.
  const version = status?.update_version ?? null;
  if (status?.state === 'installed' && status.update_available && (version === null || version !== keptVersion)) {
    return (
      <div className="default-todo-offer default-todo-offer--update" data-testid="default-todo-update">
        <ListTodo size={12} aria-hidden />
        <span>
          {t('pages.defaultTodo.updateAvailable')}
          <small className="default-todo-offer__note">{t('pages.defaultTodo.applyUpdateHint')}</small>
        </span>
        {version !== null && (
          <button type="button" onClick={() => keepMine(version)}>{t('pages.defaultTodo.keepMine')}</button>
        )}
        <button
          type="button"
          onClick={() => {
            void confirm({
              title: t('pages.defaultTodo.confirmApply'),
              message: t('pages.defaultTodo.applyUpdateHint'),
              confirmLabel: t('pages.defaultTodo.applyUpdate'),
              tone: 'primary',
            }).then(yes => { if (yes) void install(); });
          }}
        >
          {t('pages.defaultTodo.applyUpdate')}
        </button>
        {error && <p className="default-todo-offer__error" role="alert">{error}</p>}
        {dialog}
      </div>
    );
  }
  if (!status || (status.state !== 'removed' && status.state !== 'kept_existing')) return null;
  const kept = status.state === 'kept_existing';
  return (
    <div className="default-todo-offer" data-testid="default-todo-offer">
      <ListTodo size={12} aria-hidden />
      <span>{t(kept ? 'pages.defaultTodo.kept' : 'pages.defaultTodo.removed')}</span>
      <button type="button" onClick={() => { void install(); }}>
        {t(kept ? 'pages.defaultTodo.installAlongside' : 'pages.defaultTodo.reinstall')}
      </button>
      {error && <p className="default-todo-offer__error" role="alert">{error}</p>}
    </div>
  );
}
