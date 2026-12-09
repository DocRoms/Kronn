// KT-2212 (owner decision, 5 December 2026) — the commands a human refused
// from an agent, per project: the trust level approves no agent Quick Exec
// line of that project running one of them, even at Trusted, until the human
// lifts the block here (or on a waiting line's card).
import { useCallback, useEffect, useState } from 'react';
import { projects as projectsApi, trust as trustApi } from '../../lib/api';
import { formatResourceDate } from '../../lib/formatResourceDate';
import { useT } from '../../lib/I18nContext';
import type { QuickExecBinaryBlock } from '../../types/generated';
import { QuickExecBlockNote } from '../QuickExecBlockNote';
import '../QuickExecActivation.css';

export function QuickExecBlocksList() {
  const { t, locale } = useT();
  const [blocks, setBlocks] = useState<QuickExecBinaryBlock[] | null>(null);
  const [names, setNames] = useState<Map<string, string>>(new Map());
  const load = useCallback(() => {
    Promise.resolve()
      .then(() => trustApi.quickExecBlocks())
      .then(found => setBlocks(found ?? []))
      .catch(() => setBlocks(null));
    Promise.resolve()
      .then(() => projectsApi.list())
      .then(projects => setNames(new Map((projects ?? []).map(project => [project.id, project.name]))))
      .catch(() => setNames(new Map()));
  }, []);
  useEffect(load, [load]);

  if (blocks === null) return null;
  return (
    <div className="qe-blocks" data-testid="qe-blocks">
      <h4 className="access-journal-title">{t('qeBlock.settings.title')}</h4>
      <p className="set-meta">{t('qeBlock.settings.hint')}</p>
      {blocks.length === 0 ? (
        <p className="set-meta" data-testid="qe-blocks-empty">{t('qeBlock.settings.empty')}</p>
      ) : (
        <ul className="trust-audit" data-testid="qe-blocks-list">
          {blocks.map(block => (
            <li key={`${block.project_id}:${block.binary}`} data-testid={`qe-block-${block.project_id}-${block.binary}`}>
              <span>
                {t(
                  'qeBlock.settings.item',
                  block.binary,
                  names.get(block.project_id) ?? block.project_id,
                  block.quick_exec_name,
                  formatResourceDate(block.refused_at, locale),
                )}
              </span>
              <QuickExecBlockNote block={block} showReason={false} onLifted={load} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
