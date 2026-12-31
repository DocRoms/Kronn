// KT-2729 — the ComfyUI workflows a person brings: imported from a file or from a past run,
// read, corrected, then confirmed. Nothing runs before that confirmation.
import { useCallback, useEffect, useState } from 'react';
import { Plus, Trash2 } from 'lucide-react';
import { mediaWorkflows } from '../../lib/api';
import { settingsRefusal } from '../../lib/userError';
import type { GraphState, GraphSummary } from '../../types/generated';
import { Button } from '../ui/Button';
import { IconButton } from '../ui/IconButton';
import { StatusBadge } from '../ui/StatusBadge';
import type { StatusTone } from '../ui/statusTones';
import { useConfirm } from '../ui/useConfirm';
import { MediaWorkflowDialog } from './MediaWorkflowDialog';
import './MediaWorkflows.css';

const TONES: Record<GraphState, StatusTone> = { ready: 'success', draft: 'warning', address_changed: 'warning' };

interface Props {
  t: (key: string, ...args: (string | number)[]) => string;
}

export function MediaWorkflows({ t }: Props) {
  const [saved, setSaved] = useState<GraphSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  /** The one open in the dialog; `new` imports one. */
  const [open, setOpen] = useState<string | null>(null);
  const { confirm, dialog } = useConfirm();

  const refresh = useCallback(async () => {
    try {
      setSaved(await mediaWorkflows.list());
      setError(null);
    } catch (cause) {
      setError(settingsRefusal(cause));
    }
  }, []);
  useEffect(() => {
    let gone = false;
    mediaWorkflows.list()
      .then(list => { if (!gone) setSaved(list); })
      .catch(cause => { if (!gone) setError(settingsRefusal(cause)); });
    return () => { gone = true; };
  }, []);

  const remove = async (workflow: GraphSummary) => {
    const sure = await confirm({
      title: t('comfyui.workflows.deleteTitle', workflow.name),
      message: t('comfyui.workflows.deleteHint'),
      confirmLabel: t('comfyui.workflows.delete'),
      tone: 'danger',
    });
    if (!sure) return;
    try {
      await mediaWorkflows.remove(workflow.id);
      await refresh();
    } catch (cause) {
      setError(settingsRefusal(cause));
    }
  };

  return (
    <section className="set-media-workflows" data-testid="media-workflows">
      <div className="set-media-workflows-head">
        <div>
          <div className="font-semibold text-sm">{t('comfyui.workflows.title')}</div>
          <p className="set-hint">{t('comfyui.workflows.hint')}</p>
        </div>
        <Button size="sm" icon={<Plus size={12} />} onClick={() => setOpen('new')}>{t('comfyui.workflows.add')}</Button>
      </div>
      {error && <div className="set-ollama-context-error" role="alert">{error}</div>}
      {saved?.length === 0 && <p className="set-hint">{t('comfyui.workflows.none')}</p>}
      {!!saved?.length && (
        <ul className="set-media-workflows-list">
          {saved.map(workflow => (
            <li key={workflow.id} data-testid={`media-workflow-${workflow.id}`}>
              <div className="set-media-workflows-name">
                <span className="font-semibold text-sm">{workflow.name}</span>
                <StatusBadge
                  tone={workflow.has_draft ? 'warning' : TONES[workflow.state]}
                >
                  {t(workflow.has_draft && workflow.state === 'ready'
                    ? 'comfyui.workflows.state.changed'
                    : `comfyui.workflows.state.${workflow.state}`)}
                </StatusBadge>
                {workflow.description && <p className="set-hint">{workflow.description}</p>}
              </div>
              <Button
                size="sm"
                variant={workflow.has_draft || workflow.state !== 'ready' ? 'primary' : 'neutral'}
                onClick={() => setOpen(workflow.id)}
              >
                {t(workflow.has_draft || workflow.state !== 'ready' ? 'comfyui.workflows.review' : 'comfyui.workflows.open')}
              </Button>
              <IconButton
                icon={<Trash2 size={13} />}
                label={t('comfyui.workflows.deleteOne', workflow.name)}
                onClick={() => void remove(workflow)}
              />
            </li>
          ))}
        </ul>
      )}
      {open && (
        <MediaWorkflowDialog
          t={t}
          id={open === 'new' ? null : open}
          onClose={() => setOpen(null)}
          onSaved={() => { setOpen(null); void refresh(); }}
        />
      )}
      {dialog}
    </section>
  );
}
