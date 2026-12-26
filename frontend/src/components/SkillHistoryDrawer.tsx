/**
 * KT-1434 — version history of a custom skill: every saved change is a
 * version, two neighbours can be compared line by line, and an old one can be
 * restored, which records it as the newest version. KT-1900 — in the shared
 * Drawer (a skill is no detail with a side panel of its own).
 */
import { useEffect, useState } from 'react';
import { useAsyncGuard } from '../hooks/useAsyncGuard';
import { useConfirm } from './ui/useConfirm';
import { Button } from './ui/Button';
import { Drawer } from './ui/Drawer';
import { useT } from '../lib/I18nContext';
import { localizedRefusal } from '../lib/userError';
import { skills as skillsApi } from '../lib/api';
import type { SkillVersion } from '../types/generated';
import { diffLines } from '../lib/qp-history-diff';
import { History, ChevronRight, ChevronDown, RotateCcw, CheckCircle2 } from 'lucide-react';
import './VersionHistory.css';

interface Props {
  skillId: string;
  skillName: string;
  /** Changes whenever the skill is saved: the history is read again. */
  refreshKey: string;
  /** Called after a restore, so the page reloads the skill. */
  onRestored?: () => void;
}

interface Load {
  key: string;
  history: SkillVersion[];
  error: unknown;
}

const EMPTY: SkillVersion[] = [];

function fmtDate(iso: string, locale: string): string {
  try {
    return new Date(iso).toLocaleString(locale, {
      day: '2-digit', month: 'short', hour: '2-digit', minute: '2-digit',
    });
  } catch {
    return iso;
  }
}

export default function SkillHistoryDrawer({ skillId, skillName, refreshKey, onRestored }: Props) {
  const { t, locale, tp } = useT();
  const [open, setOpen] = useState(false);
  const [load, setLoad] = useState<Load | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<number | null>(null);
  const [diffOpen, setDiffOpen] = useState<number | null>(null);
  const [restoring, setRestoring] = useState<number | null>(null);
  const [count, setCount] = useState<number | null>(null);
  const [restored, setRestored] = useState<string | null>(null);
  const [reloads, setReloads] = useState(0);
  const key = `${skillId}:${refreshKey}:${reloads}`;
  const { confirm, dialog: confirmDialog } = useConfirm();
  const current = open && load?.key === key;
  const history = current ? load.history : EMPTY;
  const loading = open && !current;
  const error = actionError ?? (current && load.error != null ? localizedRefusal(load.error, t) : null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const hist = await skillsApi.history(skillId);
        if (cancelled) return;
        setCount((hist ?? []).length);
        setLoad({ key, history: hist ?? [], error: null });
      } catch (e) {
        if (cancelled) return;
        setCount(0);
        setLoad({ key, history: [], error: e });
      }
    })();
    return () => { cancelled = true; };
  }, [skillId, key]);

  const restore = useAsyncGuard(async (index: number) => {
    // KT-1881 (KT-1456) — a ConfirmDialog in place of window.confirm.
    const confirmed = await confirm({
      title: t('skills.history.restoreConfirmTitle', index),
      message: t('skills.history.restoreConfirm', index),
      confirmLabel: t('skills.history.restoreAria', index),
      tone: 'primary',
    });
    if (!confirmed) return;
    setRestoring(index);
    setActionError(null);
    setRestored(null);
    try {
      const created = await skillsApi.restoreVersion(skillId, index);
      setExpanded(null);
      setDiffOpen(null);
      setRestored(t('skills.history.restored', index, created?.version_index ?? '?'));
      // The drawer reads its own history again; the page reloads the skill.
      setReloads(n => n + 1);
      onRestored?.();
    } catch (e) {
      setActionError(localizedRefusal(e, t));
    } finally {
      setRestoring(null);
    }
  });

  return (
    <>
      <Button
        size="sm"
        icon={<History />}
        data-testid="skill-history-toggle"
        onClick={() => { setActionError(null); setRestored(null); setOpen(true); }}
        title={t('skills.history.openTitle', skillName)}
      >
        {count == null ? '…' : tp('skills.history.openLabel', count)}
      </Button>

      <Drawer
        open={open}
        onClose={() => setOpen(false)}
        title={t('skills.history.drawerTitle', skillName)}
        size="md"
        data-testid="skill-history-drawer"
      >
        {loading && <p>{t('common.loading')}</p>}
        {error && <p className="qph-error" role="alert">{error}</p>}
        {restored && (
          <p className="qph-restored" role="status" data-testid="skill-history-restored">
            <CheckCircle2 size={12} aria-hidden /> {restored}
          </p>
        )}
        {!loading && !error && history.length === 0 && (
          <p className="qph-empty">{t('skills.history.empty')}</p>
        )}

        {history.length > 0 && (
          <div className="qph-versions">
            {history.map((v, idx) => {
              const isOpen = expanded === v.version_index;
              const prev = history[idx + 1];
              return (
                <div
                  key={v.version_index}
                  className="qph-version-card"
                  data-active={isOpen ? 'true' : 'false'}
                  data-current={v.current ? 'true' : 'false'}
                  data-testid={`skill-history-version-${v.version_index}`}
                >
                  <div className="qph-version-card-header-row">
                    <button
                      type="button"
                      className="qph-version-card-header"
                      onClick={() => setExpanded(isOpen ? null : v.version_index)}
                      aria-expanded={isOpen}
                    >
                      {isOpen ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
                      <span className="qph-version-tag">v{v.version_index}</span>
                      {v.current && (
                        <span className="qph-version-current-pill">{t('skills.history.current')}</span>
                      )}
                      <span className="qph-version-date">{fmtDate(v.created_at, locale)}</span>
                    </button>
                    {!v.current && (
                      <button
                        type="button"
                        className="qph-version-restore"
                        data-testid={`skill-history-restore-${v.version_index}`}
                        onClick={(e) => { e.stopPropagation(); void restore(v.version_index); }}
                        disabled={restoring != null}
                        aria-label={t('skills.history.restoreAria', v.version_index)}
                        title={t('skills.history.restoreAria', v.version_index)}
                      >
                        <RotateCcw size={11} aria-hidden /> {t('skills.history.restore')}
                      </button>
                    )}
                  </div>

                  {isOpen && (
                    <div className="qph-version-body">
                      <p className="qph-version-description">
                        {v.icon} {v.name}{v.description ? ` — ${v.description}` : ''}
                      </p>
                      {prev && (
                        <div className="qph-version-template-actions">
                          <button
                            type="button"
                            className="qph-diff-toggle"
                            data-testid={`skill-history-diff-toggle-${v.version_index}`}
                            onClick={() => setDiffOpen(diffOpen === v.version_index ? null : v.version_index)}
                          >
                            {diffOpen === v.version_index
                              ? t('qp.history.hideDiff')
                              : t('qp.history.showDiff', prev.version_index, v.version_index)}
                          </button>
                        </div>
                      )}
                      {diffOpen === v.version_index && prev ? (
                        <div className="qph-diff" data-testid={`skill-history-diff-${v.version_index}`}>
                          <div className="qph-diff-col qph-diff-col-prev">
                            <header>{t('qp.history.diffPrev', prev.version_index)}</header>
                            {diffLines(prev.content, v.content).map((row, i) => (
                              <div key={i} className={`qph-diff-line qph-diff-line-${row.kind}`}>{row.prev || ' '}</div>
                            ))}
                          </div>
                          <div className="qph-diff-col qph-diff-col-next">
                            <header>{t('qp.history.diffNext', v.version_index)}</header>
                            {diffLines(prev.content, v.content).map((row, i) => (
                              <div key={i} className={`qph-diff-line qph-diff-line-${row.kind}`}>{row.next || ' '}</div>
                            ))}
                          </div>
                        </div>
                      ) : (
                        <pre className="qph-template-preview">{v.content}</pre>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </Drawer>
      {confirmDialog}
    </>
  );
}
