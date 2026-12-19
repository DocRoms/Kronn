import type { TaskWorkerCatalogueEntry, MessageTarget } from '../../types/generated';

export function workerRow(worker: MessageTarget, available = true): TaskWorkerCatalogueEntry {
  return {
    worker, label: worker.agent_type, configured: true, reachable: true, available,
    declared_model: null, tiers: [], media: [], warnings: [],
    reasons: available ? [] : [{ code: 'worker_capability', detail: 'Needs a joined CLI' }],
  };
}

export const codex = workerRow({ kind: 'agent', agent_type: 'Codex' });
export const ollama = workerRow({ kind: 'discussion_agent', agent_type: 'Ollama', cli_session_id: null });
export const openCode = workerRow({ kind: 'agent', agent_type: 'OpenCode' }, false);
