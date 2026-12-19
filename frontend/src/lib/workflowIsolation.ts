import { workflows as workflowsApi } from './api';

/** KT-2339 — « Require isolation » set on a schedule Kronn paused for its lack, then the
 *  schedule enabled through the review's own path: the server checks both. */
export async function requireIsolationAndEnable(id: string): Promise<void> {
  const workflow = await workflowsApi.get(id);
  await workflowsApi.update(id, {
    workspace_config: { ...(workflow.workspace_config ?? { hooks: {} }), require_isolation: true },
  });
  await workflowsApi.reenable([id]);
}
