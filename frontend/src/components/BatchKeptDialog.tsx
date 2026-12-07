import { Dialog } from './ui/Dialog';
import { Button } from './ui/Button';
import { CopyButton } from './ui/CopyButton';
import { useT } from '../lib/I18nContext';
import { keptCopyText, keptReasonWords, type BatchKeptDetails } from '../lib/batchDelete';
import './BatchKeptDialog.css';

export interface BatchKeptDialogProps {
  details: BatchKeptDetails;
  /** A discussion's title, when the page still lists it. */
  titleOf: (id: string) => string | undefined;
  onClose: () => void;
}

/** KT-2270 — everything a batch delete kept, whole (paths, branches, full commit
 *  ids), or the server's text of its refusal; the toast says only the gist. */
export function BatchKeptDialog({ details, titleOf, onClose }: BatchKeptDialogProps) {
  const { t, tp } = useT();
  const refused = details.refusal !== undefined;
  const footer = <>
    <CopyButton
      form="text"
      label={refused ? t('disc.batchRefused.copy') : t('disc.batchKept.copy')}
      text={keptCopyText(details)}
    />
    <Button variant="primary" onClick={onClose}>{t('common.close')}</Button>
  </>;
  return (
    <Dialog
      open
      onClose={onClose}
      title={refused ? t('disc.batchRefused.title') : t('disc.batchKept.title')}
      description={refused ? t('disc.batchRefused.intro')
        : details.items.length > 0 ? t('disc.batchKept.intro') : undefined}
      footer={footer}
      size="md"
      data-testid="batch-kept-dialog"
    >
      {refused && <pre className="batch-kept-refusal" data-testid="batch-refusal-text">{details.refusal}</pre>}
      {details.items.length > 0 && (
        <ul className="batch-kept-list">
          {details.items.map((item, index) => {
            const name = item.kind === 'worktree' ? item.path : item.branch;
            const reason = item.reason;
            const words = keptReasonWords(reason, t, tp, commit => commit);
            return (
              <li key={`${index}-${item.detail}`} className="batch-kept-item" data-testid="batch-kept-item">
                <span className="batch-kept-kind">
                  {item.kind === 'worktree' ? t('disc.batchKept.kind.worktree') : t('disc.batchKept.kind.branch')}
                </span>
                {name && <code className="batch-kept-name">{name}</code>}
                {words !== null && <span className="batch-kept-reason">{words}</span>}
                {reason.code === 'shared_worktree' && (
                  <span className="batch-kept-sub">
                    {t('disc.batchKept.sharedWith', reason.discussions.map(id => titleOf(id) ?? id).join(', '))}
                  </span>
                )}
                {reason.code === 'not_the_discussion_branch' && (
                  <span className="batch-kept-sub">
                    {t('disc.batchKept.expected')} <code className="batch-kept-quote">{reason.expected}</code>
                  </span>
                )}
                {(words === null || !name) && (
                  <span className="batch-kept-sub">
                    {t('disc.batchKept.asReceived')} <q className="batch-kept-quote">{item.detail}</q>
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {details.notes.length > 0 && <>
        <p className="batch-kept-notes-title">{t('disc.batchKept.notesTitle')}</p>
        <ul className="batch-kept-list">
          {details.notes.map((note, index) => (
            <li key={`${index}-${note}`} className="batch-kept-item">
              <span className="batch-kept-sub">
                {t('disc.batchKept.asReceived')} <q className="batch-kept-quote">{note}</q>
              </span>
            </li>
          ))}
        </ul>
      </>}
    </Dialog>
  );
}
