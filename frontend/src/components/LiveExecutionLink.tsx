import { useEffect, useState } from 'react';
import { Activity } from 'lucide-react';
import { orchestration } from '../lib/api';
import { useT } from '../lib/I18nContext';
import { isTerminalExecution } from '../lib/orch-actions';
import { Button } from './ui/Button';
import type { ExecutionDiscussionLink } from '../types/generated';

/** KT-1683 — a task's live execution, and the way to its card in the plan of the room that runs it. */
export function LiveExecutionLink({ taskId, onOpen }: { taskId: string; onOpen: (parentDiscussionId: string) => void }) {
  const { t } = useT();
  const [link, setLink] = useState<ExecutionDiscussionLink | null>(null);

  useEffect(() => {
    let active = true;
    orchestration.discussionLinks()
      // Last link wins: a relaunch leaves the older ones behind.
      .then(links => { if (active) setLink([...links].reverse().find(item => item.task_id === taskId && !isTerminalExecution(item.status)) ?? null); })
      .catch(() => { /* no link then, the task still opens */ });
    return () => { active = false; };
  }, [taskId]);

  if (!link) return null;
  return (
    <Button
      size="sm"
      className="planning-live-execution"
      icon={<Activity size={12} />}
      data-testid="planning-live-execution"
      onClick={() => onOpen(link.parent_discussion_id)}
    >
      {/* The card it opens shows the status; the raw enum is not a label. */}
      {t('planning.liveExecution')}
    </Button>
  );
}
