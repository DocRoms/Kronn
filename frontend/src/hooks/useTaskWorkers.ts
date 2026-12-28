import { useEffect, useState } from 'react';
import { orchestration } from '../lib/api';
import { userError } from '../lib/userError';
import type { AgentType, TaskWorkerCatalogueEntry } from '../types/generated';

interface Result {
  key: string;
  rows: TaskWorkerCatalogueEntry[];
  error?: string;
}

export function useTaskWorkers(
  discussionId: string | null, projectId: string | null,
  allowed: AgentType[] | undefined, agent: AgentType, session: number | null, model: string,
  operation: 'launch' | 'reassign' = 'reassign',
) {
  const [revision, setRevision] = useState(0);
  const [result, setResult] = useState<Result>();
  const key = discussionId ? `${discussionId}:${projectId}:${revision}` : null;
  useEffect(() => {
    if (!discussionId || !key) {
      setResult(undefined);
      return;
    }
    let active = true;
    orchestration.workerCatalogue(discussionId, projectId)
      .then(({ workers }) => {
        if (active) setResult({ key, rows: workers });
      })
      .catch(cause => {
        if (active) setResult({ key, rows: [], error: userError(cause) });
      });
    return () => { active = false; };
  }, [discussionId, projectId, key]);

  const current = result?.key === key ? result : undefined;
  const rows = (current?.rows ?? []).filter(row => !allowed?.length || allowed.includes(row.worker.agent_type));
  // Only an explicit launch can sweep finished checkouts and remeasure
  // the cap. A read-only catalogue cannot. Never use this as a fallback.
  const canSweep = (row: TaskWorkerCatalogueEntry) => operation === 'launch' && row.worker.kind === 'agent'
    && row.worker.agent_type === 'ClaudeCode' && row.reachable && row.configured
    && row.reasons.length === 1 && row.reasons[0]?.code === 'claude_sandbox_catalogue_unsafe';
  const usable = rows.filter(row => row.available || canSweep(row) || (row.worker.kind !== 'cli' && row.reasons.length > 0
    && row.reasons.every(({ code }) => ['quota_exhausted', 'model_unavailable', 'model_not_configured'].includes(code))));
  const candidates = usable.filter(row => row.worker.agent_type === agent);
  const sessions = candidates.filter(row => row.worker.kind === 'cli');
  const native = candidates.find(row => row.worker.kind !== 'cli');
  const selected = session === null ? native : sessions.find(row => row.worker.cli_session_id === session);
  const needsModel = selected?.reasons.some(({ code }) => code === 'model_unavailable' || code === 'model_not_configured')
    && !model.trim();
  const blocked = rows.find(row => row.worker.agent_type === agent && row.worker.kind !== 'cli');
  return {
    loading: !current, error: current?.error, refresh: () => setRevision(value => value + 1),
    agents: Array.from(new Set(usable.map(row => row.worker.agent_type))),
    fallbacks: rows.filter(row => row.available && row.worker.kind !== 'cli').map(row => row.worker.agent_type),
    sessions, native, needsModel, target: needsModel ? undefined : selected?.worker,
    sweepReason: selected && canSweep(selected) ? selected.reasons[0]?.detail : undefined,
    needsCli: blocked?.worker.kind === 'agent' && blocked.reasons.some(reason => reason.code === 'worker_capability'),
    reason: blocked?.reasons[0]?.detail,
    /** The same reason's code and the agent it names, for the reasons the interface words itself. */
    reasonCode: blocked?.reasons[0]?.code,
    reasonAgent: blocked?.label,
  };
}
