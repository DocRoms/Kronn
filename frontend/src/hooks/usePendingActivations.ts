// KT-1490 — what a Page action or a discussion card would fail on.
import { useEffect, useState } from 'react';
import { quickExecs as quickExecsApi, workflows as workflowsApi } from '../lib/api';
import type { DiscussionActionKind } from '../types/generated';
import type { PendingActivation, PendingStepLine } from '../components/QuickExecActivation';
import { groupQuickExecBlockers } from '../lib/pendingQuickExecs';

/** What a Page action or a discussion card would fail on: the Quick Exec it
 * runs, or the Quick Execs and Exec lines of the workflow it launches, that
 * still wait for a human. Empty while loading and on any read failure. */
export function usePendingActivations(
  kind: DiscussionActionKind,
  targetId: string,
  targetName: string,
): { items: PendingActivation[]; steps: PendingStepLine[]; reload: () => void } {
  const [items, setItems] = useState<PendingActivation[]>([]);
  const [steps, setSteps] = useState<PendingStepLine[]>([]);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    if (kind !== 'quick_exec' && kind !== 'workflow') return;
    let cancelled = false;
    const load = async () => {
      // The line a notice shows is read here, with what waits, and is the line
      // it sends: an item whose Quick Exec cannot be read is not offered.
      const saved = new Map((await quickExecsApi.list()).map(exec => [exec.id, exec]));
      // KT-2212 — what waits, with the block a human's refusal set on its
      // command, so a notice says why the level does not approve it.
      const pending = (await quickExecsApi.pendingApprovals()) ?? [];
      const blockOf = new Map(pending.map(item => [item.id, item.blocked ?? null]));
      // KT-2212 round 11 — a stale line (its stored command no longer passes
      // the save rules) is listed with why, never offered for activation.
      const staleOf = new Map(pending.map(item => [item.id, item.stale ? item.message : null]));
      const withLine = (id: string, name: string, program: string, stale?: string | null): PendingActivation[] => {
        const exec = saved.get(id);
        return exec
          ? [{
            id, name, program, command: exec.command, args: exec.args, exec,
            blocked: blockOf.get(id) ?? null,
            stale: stale ?? staleOf.get(id) ?? null,
          }]
          : [];
      };
      if (kind === 'quick_exec') {
        const found = pending.filter(item => item.id === targetId);
        return { items: found.flatMap(item => withLine(item.id, targetName, item.program)), steps: [] };
      }
      const readiness = await workflowsApi.readiness(targetId);
      const blockers = (readiness?.blockers ?? []).filter(
        blocker => blocker.kind === 'human_approval' && blocker.reason === 'unmodelled_program',
      );
      const lines: PendingActivation[] = [];
      const stepLines: PendingStepLine[] = [];
      // KT-1695 — a Quick Exec several steps use is one item, with its steps.
      for (const group of groupQuickExecBlockers(blockers)) {
        const [line] = withLine(group.quickExec.id, group.quickExec.name, group.quickExec.program);
        if (line) lines.push({ ...line, steps: group.steps });
      }
      for (const blocker of blockers) {
        if (!blocker.quick_exec && blocker.step) {
          stepLines.push({ workflowId: blocker.workflow_id, step: blocker.step });
        }
      }
      // KT-2212 round 11 — a saved Quick Exec readiness reports as stale.
      const staleBlockers = (readiness?.blockers ?? []).filter(
        blocker => blocker.reason === 'stale_command' && blocker.quick_exec,
      );
      for (const group of groupQuickExecBlockers(staleBlockers)) {
        if (lines.some(line => line.id === group.quickExec.id)) continue;
        const message = staleBlockers.find(blocker => blocker.quick_exec?.id === group.quickExec.id)?.message;
        const [line] = withLine(group.quickExec.id, group.quickExec.name, group.quickExec.program, message);
        if (line) lines.push({ ...line, steps: group.steps });
      }
      return { items: lines, steps: stepLines };
    };
    Promise.resolve()
      .then(load)
      .then(found => {
        if (cancelled) return;
        setItems(found.items);
        setSteps(found.steps);
      })
      .catch(() => {
        if (cancelled) return;
        setItems([]);
        setSteps([]);
      });
    return () => { cancelled = true; };
  }, [kind, targetId, targetName, version]);

  return { items, steps, reload: () => setVersion(value => value + 1) };
}
